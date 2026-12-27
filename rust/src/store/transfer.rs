//! Portable v1 bundles and the original legacy JSON/TSV word lists.
// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

const FORMAT: &str = "ime-lexicon-user-bundle/1";
const INVALID: &str = "invalid_argument";

fn export(s: &Snapshot, path: &Path) -> Result<Value> {
    // serde_json's default map is sorted. The v1 checksum covers compact,
    // sorted UTF-8 JSON without origin, timestamps or the learning switch.
    let rows: Vec<_> = s.entries.values().collect();
    let mut bundle = json!({"format": FORMAT, "compatibility":{"min_reader":"1.0","max_reader":"1.x"},
                            "entries": rows,"entry_count":rows.len()});
    let checksum = sha(bundle.to_string().as_bytes());
    bundle["checksum"] = json!({"algorithm":"sha256","value":checksum,
        "scope":"format, compatibility, entries and entry_count; excludes checksum, producer, exported_at, source, learning"});
    bundle["producer"] =
        json!({"component":"lexicon","version":env!("CARGO_PKG_VERSION"),"employee_id":"lexicon"});
    bundle["exported_at"] = json!(now());
    bundle["source"] = json!({"schema":SCHEMA, "store_id":s.meta["store_id"], "revision":s.meta["revision"],"base":s.meta["base"]});
    bundle["learning"] = json!({"enabled":s.meta["learning"]["enabled"]});
    let bytes = bundle.to_string();
    if bytes.len() as u64 > MAX_BYTES {
        return Err("limit_exceeded".into());
    }
    atomic(path, bytes.as_bytes(), false)?;
    Ok(
        json!({"ok":true, "path":path, "entries":rows.len(), "sha256":sha(bytes.as_bytes()),
        "bytes":bytes.len(), "checksum":checksum,"learning_enabled":bundle["learning"]["enabled"]}),
    )
}

fn bundle_rows(mut bundle: Value) -> Result<(Vec<Value>, bool)> {
    if bundle.is_array() || bundle.get("format").is_none() || bundle["format"] == "ime-user-words/0"
    {
        let rows = if bundle.is_array() {
            &bundle
        } else {
            &bundle["words"]
        };
        let mut entries = Vec::new();
        for row in rows.as_array().ok_or("invalid_format")? {
            entries.push(
                json!({"text":row.get("text").unwrap_or(&row["word"]),"pinyin":row["pinyin"],
                "count":row.get("count").or_else(|| row.get("freq")).cloned().unwrap_or(json!(1)),
                "kind":if row["kind"]=="custom" {"custom"} else {"learned"}, "source":"legacy-v0",
                "first_seen":row["first_seen"], "last_seen":row["last_seen"]}),
            );
        }
        return Ok((entries, true));
    }
    let compat = &bundle["compatibility"];
    if bundle["format"] != FORMAT
        || !Regex::new(r"^[01](\.\d+)?$")
            .unwrap()
            .is_match(compat["min_reader"].as_str().unwrap_or(""))
        || !Regex::new(r"^(1(\.\w+)?)?$")
            .unwrap()
            .is_match(compat["max_reader"].as_str().unwrap_or(""))
    {
        return Err("incompatible_version".into());
    }
    let fields = bundle.as_object_mut().ok_or("invalid_format")?;
    let digest = fields.remove("checksum").ok_or("invalid_format")?;
    for field in ["producer", "exported_at", "source", "learning"] {
        fields.remove(field);
    }
    if digest["algorithm"] != "sha256" || digest["value"] != sha(bundle.to_string().as_bytes()) {
        return Err("checksum_mismatch".into());
    }
    let Value::Array(rows) = bundle["entries"].take() else {
        return Err("invalid_format".into());
    };
    if bundle["entry_count"] != rows.len() {
        return Err("invalid_format".into());
    }
    Ok((rows, false))
}

fn tsv(bytes: &[u8]) -> Result<Vec<Value>> {
    let mut rows = Vec::new();
    for line in std::str::from_utf8(bytes)
        .map_err(|_| "invalid_format")?
        .lines()
    {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        if !matches!(fields.len(), 2 | 3) {
            return Err("invalid_format".into());
        }
        let count = fields
            .get(2)
            .unwrap_or(&"1")
            .parse::<u64>()
            .map_err(|_| "invalid_record")?;
        rows.push(json!({"text":fields[0],"pinyin":fields[1],"count":count,"kind":"learned","source":"legacy-v0"}));
    }
    Ok(rows)
}

fn merge(current: &mut Value, row: &Value) {
    if row["count"].as_u64() > current["count"].as_u64() {
        current["count"] = row["count"].clone();
    }
    if row["kind"] == "custom" {
        current["kind"] = json!("custom");
    }
    for k in ["first_seen", "last_seen", "source"] {
        let Some(new) = row[k].as_str() else { continue };
        let old = current[k].as_str();
        if !new.is_empty()
            && (old.is_none()
                || k == "source"
                || (k == "first_seen" && Some(new) < old)
                || (k == "last_seen" && Some(new) > old))
        {
            current[k] = json!(new);
        }
    }
}

fn import(dir: &Path, path: &Path, options: &[&str]) -> Result<Value> {
    let mut mode = "merge";
    let mut dry = false;
    let mut args = options.iter().copied();
    while let Some(option) = args.next() {
        match option {
            "--mode" => {
                mode = args
                    .next()
                    .filter(|m| matches!(*m, "merge" | "replace"))
                    .ok_or(INVALID)?
            }
            "--dry-run" => dry = true,
            _ => return Err(INVALID.into()),
        }
    }
    let bytes = read(path, MAX_BYTES)?.ok_or("file_not_found")?;
    let (rows, legacy) = match serde_json::from_slice(&bytes) {
        Ok(payload) => bundle_rows(payload)?,
        Err(_)
            if matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("tsv" | "txt")
            ) =>
        {
            (tsv(&bytes)?, true)
        }
        Err(_) => return Err("invalid_json".into()),
    };
    if rows.len() > MAX_ENTRIES {
        return Err("limit_exceeded".into());
    }
    let mut incoming = Entries::new();
    for row in rows {
        let (k, v) = entry(row)?;
        incoming
            .entry(k)
            .and_modify(|old| merge(old, &v))
            .or_insert(v);
    }
    let n = incoming.len();
    // Validate the complete file before taking the writer lock or creating data.
    let mut store = if dry && !dir.try_exists().map_err(io_error)? {
        None
    } else {
        Some(Snapshot::load(dir, !dry)?)
    };
    let mut entries = store
        .as_mut()
        .map(|s| std::mem::take(&mut s.entries))
        .unwrap_or_default();
    if mode == "replace" && !dry {
        entries.clear();
    }
    let (mut added, mut updated, mut unchanged) = (0, 0, 0);
    for (key, row) in incoming {
        if let Some(old) = entries.get_mut(&key) {
            let before = old.clone();
            merge(old, &row);
            if before == *old && mode == "merge" {
                unchanged += 1;
            } else {
                updated += 1;
            }
        } else {
            entries.insert(key, row);
            added += 1;
        }
    }
    if mode == "merge" && entries.len() > MAX_ENTRIES {
        return Err("limit_exceeded".into());
    }
    if mode == "replace" && !dry {
        added = 0;
        updated = n;
    }
    let mut result = json!({"ok":true, "mode":mode, "entries":n, "migrated_from":legacy.then_some("ime-user-words/0"),
        "added":added, "updated":updated, "unchanged":unchanged});
    if dry {
        result["dry_run"] = json!(true);
    } else if let Some(mut s) = store {
        s.entries = entries;
        s.save(Some(if mode == "merge" {
            "import_merge"
        } else {
            "import_replace"
        }))?;
        result["revision"] = s.meta["revision"].clone();
    }
    Ok(result)
}

fn words(s: &Snapshot, options: &[&str]) -> Result<Value> {
    let (mut kind, mut query, mut offset, mut limit) = ("", "", 0_usize, 100_usize);
    let mut args = options.iter().copied();
    while let Some(k) = args.next() {
        let v = args.next().ok_or(INVALID)?;
        match k {
            "--kind" if matches!(v, "custom" | "learned") => kind = v,
            "--query" => query = v,
            "--limit" => limit = v.parse().map_err(|_| INVALID)?,
            "--offset" => offset = v.parse().map_err(|_| INVALID)?,
            _ => return Err(INVALID.into()),
        }
    }
    let mut rows: Vec<_> = s
        .entries
        .iter()
        .filter(|((text, pinyin), row)| {
            (kind.is_empty() || row["kind"] == kind)
                && (text.contains(query) || pinyin.contains(query))
        })
        .map(|(_, row)| row)
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row["count"].as_u64()));
    let total = rows.len();
    let entries: Vec<_> = rows.into_iter().skip(offset).take(limit).collect();
    Ok(json!({"ok":true,"entries":entries,"total":total,"offset":offset,"limit":limit}))
}

pub fn lexicon_cli(data_dir: &Path, args: &[String]) -> Result<Value> {
    command(data_dir.join("learning"), args)
}

pub(super) fn command(dir: PathBuf, args: &[String]) -> Result<Value> {
    let argv: Vec<_> = args.iter().map(String::as_str).collect();
    if matches!(argv.first(), Some(&"eval" | &"engine-probe")) {
        return eval::run(&dir, &argv);
    }
    if let ["import", file, opts @ ..] = argv.as_slice() {
        return import(&dir, Path::new(file), opts);
    }
    if let ["repair", opts @ ..] = argv.as_slice() {
        let apply = match opts {
            [] => false,
            ["--yes"] => true,
            _ => return Err(INVALID.into()),
        };
        return maintenance::repair(&dir, apply);
    }
    let create = matches!(
        argv.as_slice(),
        ["status" | "init"] | ["phrase", "add", ..] | ["learning", "on" | "off", ..]
    );
    let mut s = Snapshot::load(&dir, create)?;
    match argv.as_slice() {
        ["native", "build", opts @ ..] => native::build(
            &crate::process::home_dir().map_err(|_| "missing_root")?,
            &s,
            opts,
        ),
        ["native", "list", opts @ ..] => {
            let rows = native::list(
                &crate::process::home_dir().map_err(|_| "missing_root")?,
                &dir,
                opts,
            )?;
            Ok(json!({"ok":true,"entries":rows,"count":rows.len()}))
        }
        ["backups", "restore", id, "--rebuild"] => {
            let root = crate::process::home_dir().map_err(|_| "missing_root")?;
            let mut result = maintenance::backups(&mut s, &["backups", "restore", id])?;
            result["native"] = native::build(&root, &s, &[])?;
            Ok(result)
        }
        ["phrase", "remove", "--all"] => {
            let removed: Vec<_> = std::mem::take(&mut s.entries).into_values().collect();
            if !removed.is_empty() {
                s.save(Some("phrase_remove"))?;
            }
            Ok(
                json!({"ok":true,"removed":removed,"count":removed.len(),"revision":s.meta["revision"]}),
            )
        }
        ["status" | "init"] => {
            let m = &s.meta;
            Ok(
                json!({"ok":true,"schema":SCHEMA,"root":dir,"store_id":m["store_id"],"revision":m["revision"],
                "writer":m["writer"],"base":m["base"],"counts":m["counts"],"limits":m["limits"],
                "learning":m["learning"],"native":native::status(&dir)}),
            )
        }
        ["verify"] => native::verify(&s),
        ["learning", action @ ("status" | "on" | "off"), opts @ ..] => {
            maintenance::learning(&mut s, action, opts)
        }
        ["learn", text, pinyin, opts @ ..] => maintenance::learn(&mut s, text, pinyin, opts),
        ["backup" | "backups", ..] => maintenance::backups(&mut s, &argv),
        ["export", "--out", file] => export(&s, Path::new(file)),
        ["phrase", "list"] => words(&s, &["--kind", "custom", "--limit", "1000"]),
        ["words", options @ ..] => words(&s, options),
        ["phrase", "add", text, pinyin, opts @ ..] => {
            let count = match opts {
                [] => 50u64,
                ["--count", n] => n.parse().map_err(|_| INVALID)?,
                _ => return Err(INVALID.into()),
            };
            let stamp = now();
            let (key, row) = entry(
                json!({"text":text,"pinyin":pinyin,"count":count,"kind":"custom",
                "source":"custom","first_seen":stamp,"last_seen":stamp}),
            )?;
            s.entries
                .entry(key.clone())
                .and_modify(|old| merge(old, &row))
                .or_insert(row);
            s.save(Some("phrase_add"))?;
            Ok(json!({"ok":true,"entry":s.entries[&key],"revision":s.meta["revision"]}))
        }
        ["phrase", "remove", text, opts @ ..] if valid_text(text) => {
            let filter = match opts {
                [] => None,
                ["--pinyin", p] => {
                    let ((_, reading), _) =
                        entry(json!({"text":text,"pinyin":p,"count":1,"kind":"custom"}))?;
                    Some(reading)
                }
                _ => return Err(INVALID.into()),
            };
            let mut removed = Vec::new();
            s.entries.retain(|(word, pinyin), row| {
                if word == text && filter.as_ref().is_none_or(|p| p == pinyin) {
                    removed.push(row.clone());
                    return false;
                }
                true
            });
            if !removed.is_empty() {
                s.save(Some("phrase_remove"))?;
            }
            Ok(
                json!({"ok":true,"removed":removed,"count":removed.len(),"revision":s.meta["revision"]}),
            )
        }
        _ => Err(INVALID.into()),
    }
}
