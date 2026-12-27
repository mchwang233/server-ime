//! Maintenance operations run under the same writer lock as interactive learning.
// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

const BACKUP: &str = "ime-lexicon-backup/1";
const ARG: &str = "invalid_argument";
const FILES: [&str; 3] = ["words.jsonl", "meta.json", "manifest.json"];

fn bytes(dir: &Path, name: &str) -> Result<Vec<u8>> {
    read(&dir.join(name), MAX_BYTES)?.ok_or_else(|| CORRUPT.into())
}

fn pair<'a>(
    opts: &'a [&str],
    a: &str,
    b: &str,
    first: &'a str,
    second: &'a str,
) -> Result<(&'a str, &'a str)> {
    let (mut x, mut y) = (first, second);
    let mut args = opts.iter().copied();
    while let Some(k) = args.next() {
        let v = args.next().ok_or(ARG)?;
        if k == a {
            x = v;
        } else if k == b {
            y = v;
        } else {
            return Err(ARG.into());
        }
    }
    Ok((x, y))
}

pub(super) fn learning(s: &mut Snapshot, action: &str, opts: &[&str]) -> Result<Value> {
    if action != "status" {
        let (actor, reason) = pair(opts, "--actor", "--reason", "user", "")?;
        s.set_learning(
            action == "on",
            &actor.chars().take(80).collect::<String>(),
            &reason.chars().take(200).collect::<String>(),
        )?;
    } else if !opts.is_empty() {
        return Err(ARG.into());
    }
    Ok(json!({"ok":true,"learning":s.meta["learning"],"revision":s.meta["revision"]}))
}

pub(super) fn learn(s: &mut Snapshot, text: &str, pinyin: &str, opts: &[&str]) -> Result<Value> {
    let (mut purpose, mut source, mut event) = ("text", "commit", None);
    let (mut private, mut eligible) = (false, true);
    let mut args = opts.iter().copied();
    while let Some(option) = args.next() {
        match option {
            "--purpose" => purpose = args.next().filter(|s| !s.is_empty()).ok_or(ARG)?,
            "--source" => source = args.next().ok_or(ARG)?,
            "--event-id" => {
                event = Some(
                    args.next()
                        .filter(|v| (1..=128).contains(&v.chars().count()))
                        .ok_or(ARG)?,
                )
            }
            "--private" => private = true,
            "--not-eligible" => eligible = false,
            _ => return Err(ARG.into()),
        }
    }
    let enabled = s.meta["learning"]["enabled"].clone();
    let rev = s.meta["revision"].clone();
    let skipped = |reason: &str| {
        Ok(json!({"ok":true,"recorded":false,"reason":reason,
                                      "learning":enabled,"revision":rev}))
    };
    if !eligible {
        return skipped("not_eligible");
    }
    if private {
        return skipped("private_input");
    }
    if !matches!(
        purpose.to_lowercase().as_str(),
        "text" | "free_form" | "normal" | "alpha" | "terminal"
    ) {
        return skipped("purpose_not_allowed");
    }
    if s.meta["learning"]["enabled"] != true {
        return skipped("learning_disabled");
    }
    let mut seen = s.meta["last_event_ids"]
        .as_array()
        .cloned()
        .ok_or(CORRUPT)?;
    if let Some(id) = event {
        if seen.iter().any(|v| v == id) {
            return skipped("duplicate_event");
        }
        seen.push(json!(id));
        seen.drain(..seen.len().saturating_sub(256));
    }
    let key = match s.record(text, pinyin, source, &now()) {
        Ok(key) => key,
        Err(e) if e == "limit_exceeded" => return skipped("limit_exceeded"),
        Err(_) => return skipped("invalid_record"),
    };
    s.meta["last_event_ids"] = Value::Array(seen);
    s.save(Some("learn"))?;
    Ok(
        json!({"ok":true,"recorded":true,"reason":"learned","entry":s.entries[&key],"revision":s.meta["revision"]}),
    )
}

// Repair only derived counters and digests. Never rewrite the original rows or
// accept malformed, duplicate or unsupported records, even with --yes.
pub(super) fn repair(dir: &Path, apply: bool) -> Result<Value> {
    let mut s = Snapshot::load_inner(dir, false, true)?;
    let words = bytes(dir, "words.jsonl")?;
    let actual = counts(&s.entries);
    let info = json!({"sha256":sha(&words),"bytes":words.len()});
    let changed = actual != s.meta["counts"] || info != s.meta["files"]["words.jsonl"];
    if !apply {
        return Ok(
            json!({"ok":true,"applied":false,"needed":changed,"proposed":{"counts":actual,"files":{"words.jsonl":info}}}),
        );
    }
    let mut saved = None;
    if changed {
        let revision = s.meta["revision"]
            .as_u64()
            .unwrap()
            .checked_add(1)
            .ok_or("limit_exceeded")?;
        let old = bytes(dir, "meta.json")?;
        let name = format!("meta.json.mismatch-{}", uuid()?);
        atomic(&dir.join(&name), &old, false)?;
        saved = Some(name);
        s.meta["revision"] = json!(revision);
        s.meta["counts"] = actual.clone();
        s.meta["files"] = json!({"words.jsonl":info});
        s.meta["updated_at"] = json!(now());
        s.meta["last_action"] = json!({"action":"repair","at":s.meta["updated_at"]});
        atomic(&dir.join("meta.json"), s.meta.to_string().as_bytes(), true)?;
    }
    Ok(
        json!({"ok":true,"applied":changed,"counts":actual,"revision":s.meta["revision"],"previous_meta":saved}),
    )
}

fn backup(s: &Snapshot, dir: &Path, label: &str, note: &str) -> Result<Value> {
    private_dir(dir)?;
    let stamp = now();
    let safe = Regex::new("[^A-Za-z0-9._-]")
        .unwrap()
        .replace_all(label, "-");
    let id = format!(
        "{}-{:.40}-{}",
        stamp.replace(['-', ':'], ""),
        safe,
        &uuid()?[..6]
    );
    let path = dir.join(&id);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .map_err(io_error)?;
    let mut files = json!({});
    for name in &FILES[..2] {
        let data = bytes(&s.dir, name)?;
        files[*name] = json!({"sha256":sha(&data),"bytes":data.len()});
        atomic(&path.join(name), &data, false)?;
    }
    let m = &s.meta;
    let mut manifest = json!({"schema":BACKUP,"backup_id":id,"created_at":stamp,"label":label,"note":note,
        "writer":"lexicon","entry_count":s.entries.len(),"files":files,
        "store":{"schema":SCHEMA,"store_id":m["store_id"],"revision":m["revision"],"learning":m["learning"],
                 "base":m["base"],"counts":m["counts"]}});
    // Publish the manifest last so an interrupted backup cannot be restored.
    atomic(
        &path.join("manifest.json"),
        manifest.to_string().as_bytes(),
        false,
    )?;
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(io_error)?;
    manifest["ok"] = json!(true);
    Ok(manifest)
}

fn safe_dir(m: &fs::Metadata) -> bool {
    // SAFETY: geteuid takes no arguments and has no preconditions.
    m.is_dir() && m.mode() & 0o022 == 0 && m.uid() == unsafe { libc::geteuid() }
}

fn verify(dir: &Path, id: &str) -> Result<(Value, Value, Entries)> {
    if id == "."
        || id == ".."
        || !(1..=128).contains(&id.len())
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(ARG.into());
    }
    let path = dir.join(id);
    if !fs::symlink_metadata(&path).is_ok_and(|m| safe_dir(&m)) {
        return Err("unknown_backup".into());
    }
    let manifest: Value =
        serde_json::from_slice(&bytes(&path, "manifest.json")?).map_err(|_| CORRUPT)?;
    if manifest["schema"] != BACKUP || manifest["backup_id"] != id {
        return Err(CORRUPT.into());
    }
    let checked = |name: &str| -> Result<Vec<u8>> {
        let data = bytes(&path, name)?;
        let expected = &manifest["files"][name];
        if expected["sha256"] != sha(&data) || expected["bytes"] != data.len() {
            return Err("checksum_mismatch".into());
        }
        Ok(data)
    };
    let meta: Value = serde_json::from_slice(&checked("meta.json")?).map_err(|_| CORRUPT)?;
    let entries = parse_words(&checked("words.jsonl")?)?;
    if meta["schema"] != SCHEMA
        || !meta["learning"]["enabled"].is_boolean()
        || meta["counts"] != counts(&entries)
        || manifest["entry_count"] != entries.len()
    {
        return Err(CORRUPT.into());
    }
    Ok((manifest, meta, entries))
}

fn list(dir: &Path) -> Result<Vec<Value>> {
    let mut rows = vec![];
    if dir.try_exists().map_err(io_error)? {
        for item in fs::read_dir(dir).map_err(io_error)? {
            let entry = item.map_err(io_error)?;
            if !entry.file_type().map_err(io_error)?.is_dir() {
                continue;
            }
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            rows.push(match verify(dir,&id){
                Ok((m,meta,_))=>json!({"backup_id":id,"valid":true,"created_at":m["created_at"],
                    "label":m["label"],"entry_count":m["entry_count"],"store_revision":meta["revision"],
                    "learning_enabled":meta["learning"]["enabled"]}),
                Err(code)=>json!({"backup_id":id,"valid":false,"error":code})
            });
        }
    }
    rows.sort_by(|a, b| a["backup_id"].as_str().cmp(&b["backup_id"].as_str()));
    Ok(rows)
}

pub(super) fn backups(s: &mut Snapshot, args: &[&str]) -> Result<Value> {
    let dir = s.dir.join("backups");
    if dir.try_exists().map_err(io_error)? {
        let m = fs::symlink_metadata(&dir).map_err(io_error)?;
        if !safe_dir(&m) {
            return Err("unsafe_directory".into());
        }
    }
    match args {
        ["backup", opts @ ..] => {
            let (label, note) = pair(opts, "--label", "--note", "manual", "")?;
            backup(s, &dir, label, note)
        }
        ["backups", "list"] => {
            let rows = list(&dir)?;
            Ok(json!({"ok":true,"count":rows.len(),"backups":rows}))
        }
        ["backups", "restore", id] => {
            let (_, meta, entries) = verify(&dir, id)?;
            let pre = backup(
                s,
                &dir,
                "pre-restore",
                &format!("automatic before restoring {id}"),
            )?;
            let enabled = meta["learning"]["enabled"] == true;
            s.entries = entries;
            s.meta["learning"] = json!({"enabled":enabled,"updated_at":now(),"actor":"restore","reason":format!("restored from {id}")});
            s.save(Some("restore"))?;
            Ok(
                json!({"ok":true,"restored_from":id,"entries":s.entries.len(),"revision":s.meta["revision"],
                "learning_enabled":enabled,"pre_restore_backup":pre["backup_id"],"native_rebuild_required":false}),
            )
        }
        ["backups", "prune", opts @ ..] => {
            let keep = match opts {
                [] => 10usize,
                ["--keep", k] => k.parse::<usize>().ok().filter(|k| *k > 0).ok_or(ARG)?,
                _ => return Err(ARG.into()),
            };
            let mut rows = list(&dir)?;
            rows.retain(|v| v["valid"] == true);
            rows.sort_by_key(|v| {
                std::cmp::Reverse((
                    v["created_at"].as_str().unwrap_or("").to_owned(),
                    v["store_revision"].as_u64(),
                ))
            });
            let (mut kept, mut removed) = (vec![], vec![]);
            for row in &rows {
                let id = row["backup_id"].as_str().ok_or(CORRUPT)?;
                let path = dir.join(id);
                // Never recurse or delete unrecognized files, even inside a backup.
                if kept.len() < keep
                    || fs::read_dir(&path).map_err(io_error)?.any(|entry| {
                        !entry.is_ok_and(|e| FILES.iter().any(|&n| e.file_name() == n))
                    })
                {
                    kept.push(id);
                    continue;
                }
                for name in FILES.iter().rev() {
                    fs::remove_file(path.join(name)).map_err(io_error)?;
                }
                fs::remove_dir(path).map_err(io_error)?;
                removed.push(id);
            }
            Ok(json!({"ok":true,"kept":kept,"removed":removed}))
        }
        _ => Err(ARG.into()),
    }
}
