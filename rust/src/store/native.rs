// SPDX-License-Identifier: GPL-3.0-or-later
//! Read and build the optional legacy table only in a private scratch directory.
use super::*;
use crate::model_ffi::{api, libraries, path_string, string, P, PINYIN, S};
use std::ffi::CString;
use std::ptr::null_mut;

api! { Table {
    pinyin_init(S,S)->P;
    pinyin_fini(P)->();
    pinyin_begin_add_phrases(P,u8)->P;
    pinyin_iterator_add_phrase(P,S,S,i32)->bool;
    pinyin_end_add_phrases(P)->();
    pinyin_save(P)->bool;
    pinyin_begin_get_phrases(P,u32)->P;
    pinyin_iterator_has_next_phrase(P)->bool;
    pinyin_iterator_get_next_phrase(P,*mut P,*mut P,*mut i32)->bool;
    pinyin_end_get_phrases(P)->();
    g_free(P)->();
}}

const NAMES: [&str; 11] = [
    "user.conf",
    "user_phrase_index.bin",
    "user_pinyin_index.bin",
    "user_bigram.db",
    "addon.bin",
    "gb_char.dbin",
    "gbk_char.dbin",
    "merged.dbin",
    "network.bin",
    "opengram.dbin",
    "user.bin",
];
const FAIL: &str = "native_build_failed";
const SCHEMA_NATIVE: &str = "ime-lexicon-native/1";

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Scratch {
    fn new(dir: &Path) -> Result<Self> {
        let path = dir.join(format!(".native-{}", uuid()?));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(io_error)?;
        Ok(Self(path))
    }
}

struct Options {
    runtime: PathBuf,
    data: PathBuf,
    base: PathBuf,
    manifest: PathBuf,
    require_manifest: bool,
    probe: usize,
}

impl Options {
    fn parse(root: &Path, args: &[&str], build: bool) -> Result<Self> {
        let mut runtime = root.join("engine/vendor/runtime");
        let mut data = None;
        let mut base = root.join("lexicon/data/base/lexicon-v1.jsonl");
        let mut manifest = None;
        let mut probe = 0;
        let mut opts = args.iter().copied();
        while let Some(k) = opts.next() {
            let v = opts.next().ok_or("invalid_argument")?;
            match k {
                "--runtime-dir" => runtime = PathBuf::from(v),
                "--system-data" => data = Some(PathBuf::from(v)),
                "--base" if build => base = PathBuf::from(v),
                "--base-manifest" if build => manifest = Some(PathBuf::from(v)),
                "--probe" if build => probe = v.parse().map_err(|_| "invalid_argument")?,
                _ => return Err("invalid_argument".into()),
            }
        }
        let data = data.unwrap_or_else(|| runtime.join("data"));
        let require_manifest = manifest.is_some();
        let manifest = manifest.unwrap_or_else(|| base.with_file_name("manifest.json"));
        crate::model_ffi::validate_data(&data).map_err(|e| {
            if e.starts_with("incompatible") {
                "engine_incompatible"
            } else {
                "native_unavailable"
            }
        })?;
        Ok(Self {
            runtime,
            data,
            base,
            manifest,
            require_manifest,
            probe,
        })
    }

    fn probe(&self, root: &Path, s: &Snapshot, source: &Path) -> Result<Value> {
        if self.probe == 0 || s.entries.is_empty() {
            return Ok(Value::Null);
        }
        let mut decoder = crate::decoder::Decoder::legacy_read_only(
            root,
            Some(&self.runtime),
            Some(&self.data),
            source,
        )?;
        let cfg = json!({"input":{"correction":{"enabled":true},"page_size":5}});
        let mut results = vec![];
        for (text, reading) in s.entries.keys().take(self.probe) {
            let rows = decoder.decode_pinyin(reading, &cfg, &|_| vec![]);
            let top: Vec<_> = rows.iter().take(5).map(|r| &r.text).collect();
            results.push(
                json!({"text":text,"pinyin":reading,"top":top,"total":rows.len(),
                "top1":top.first()==Some(&text),"top5":top.contains(&text)}),
            );
        }
        Ok(Value::Array(results))
    }
}

fn table(
    options: &Options,
    temp: &Scratch,
    build: Option<&BTreeMap<Key, u64>>,
) -> Result<Vec<Value>> {
    let _guard = PINYIN.lock().unwrap_or_else(|e| e.into_inner());
    let runtime = &options.runtime;
    let api = Table::load(libraries(
        &runtime.join("lib"),
        &[
            "libpcre.so.1",
            "libdb-5.3.so",
            "libglib-2.0.so.0",
            "libpinyin.so.13.0.0",
        ],
    )?)?;
    let data = path_string(&options.data)?;
    let user = path_string(&temp.0)?;
    // SAFETY: both path strings and all function pointers outlive the context.
    // Every iterator is closed before its owner, and exported GLib strings
    // are copied before freeing them using the same library's allocator.
    unsafe {
        if let Some(rows) = build {
            let ctx = (api.pinyin_init)(data.as_ptr(), user.as_ptr());
            if ctx.is_null() {
                return Err(FAIL.into());
            }
            let it = (api.pinyin_begin_add_phrases)(ctx, 7);
            let mut ok = !it.is_null();
            if ok {
                for ((word, reading), count) in rows {
                    let text = CString::new(word.as_bytes()).unwrap();
                    let py = CString::new(reading.as_bytes()).unwrap();
                    if !(api.pinyin_iterator_add_phrase)(
                        it,
                        text.as_ptr(),
                        py.as_ptr(),
                        *count as i32,
                    ) {
                        ok = false;
                        break;
                    }
                }
                (api.pinyin_end_add_phrases)(it);
                ok = ok && (api.pinyin_save)(ctx);
            }
            (api.pinyin_fini)(ctx);
            if !ok {
                return Err(FAIL.into());
            }
        }
        let ctx = (api.pinyin_init)(data.as_ptr(), user.as_ptr());
        if ctx.is_null() {
            return Err(FAIL.into());
        }
        let it = (api.pinyin_begin_get_phrases)(ctx, 7);
        let mut rows = vec![];
        let mut ok = !it.is_null();
        if ok {
            while (api.pinyin_iterator_has_next_phrase)(it) {
                let (mut word, mut py, mut count) = (null_mut(), null_mut(), 0);
                if rows.len() >= MAX_ENTRIES
                    || !(api.pinyin_iterator_get_next_phrase)(it, &mut word, &mut py, &mut count)
                {
                    ok = false;
                    break;
                }
                rows.push(
                    json!({"text":string(word.cast()),"pinyin":string(py.cast()),"count":count}),
                );
                (api.g_free)(word);
                (api.g_free)(py);
            }
            (api.pinyin_end_get_phrases)(it);
        }
        (api.pinyin_fini)(ctx);
        if !ok {
            return Err(FAIL.into());
        }
        Ok(rows)
    }
}

fn manifest(dir: &Path) -> Result<Option<Value>> {
    let Some(bytes) = read(&dir.join("native-manifest.json"), MAX_BYTES)? else {
        return Ok(None);
    };
    let m: Value = serde_json::from_slice(&bytes).map_err(|_| CORRUPT)?;
    let files = m["files"].as_object().ok_or(CORRUPT)?;
    if m["schema"] != SCHEMA_NATIVE
        || files.keys().any(|k| !NAMES.contains(&k.as_str()))
        || NAMES[..4]
            .iter()
            .any(|name| !m["files"][*name]["sha256"].is_string())
    {
        return Err(CORRUPT.into());
    }
    Ok(Some(m))
}

pub(super) fn status(dir: &Path) -> Value {
    match manifest(dir) {
        Ok(Some(m)) => json!({"built_at":m["built_at"],"store_revision":m["store_revision"],
            "entry_count":m["entry_count"],"base":m["base"],"files":m["files"]}),
        Ok(None) => Value::Null,
        Err(e) => json!({"error":{"code":e}}),
    }
}

// Only fixed relative file names are ever opened. Legacy manifests hash the
// four mandatory files. Current writers also hash the seven supporting tables.
fn checked(dir: &Path, dest: Option<&Path>) -> Result<Value> {
    let source = dir.join("native");
    if !fs::symlink_metadata(&source).is_ok_and(|m| m.is_dir()) {
        return Err("native_unavailable".into());
    }
    let m = manifest(dir)?.ok_or("native_unavailable")?;
    for name in NAMES {
        let info = m["files"].get(name);
        let Some(bytes) = read(&source.join(name), MAX_BYTES)? else {
            if info.is_some() {
                return Err("native_corrupt".into());
            }
            continue;
        };
        if let Some(info) = info {
            if info["sha256"] != sha(&bytes) || info["bytes"] != bytes.len() {
                return Err("checksum_mismatch".into());
            }
        }
        if let Some(dir) = dest {
            atomic(&dir.join(name), &bytes, false)?;
        }
    }
    Ok(m)
}

pub(super) fn verify(s: &Snapshot) -> Result<Value> {
    let mut warnings = vec![];
    let m = if manifest(&s.dir)?.is_some() || s.dir.join("native").try_exists().map_err(io_error)? {
        let m = checked(&s.dir, None)?;
        if m["store_revision"] != s.meta["revision"]
            || m["store_id"] != s.meta["store_id"]
            || (s.meta["base"]["sha256"].is_string()
                && m["base"]["sha256"] != s.meta["base"]["sha256"])
        {
            warnings.push(
                json!({"code":"native_stale","message":"Native user table needs rebuilding"}),
            );
        }
        m
    } else {
        Value::Null
    };
    let mut backups = vec![];
    let dir = s.dir.join("backups");
    if fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
        for e in fs::read_dir(dir).map_err(io_error)? {
            let entry = e.map_err(io_error)?;
            if entry.file_type().map_err(io_error)?.is_dir() {
                backups.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        backups.sort();
    }
    Ok(
        json!({"ok":true,"counts":s.meta["counts"],"revision":s.meta["revision"],
        "root":s.dir,"schema":SCHEMA,"entries":s.entries.len(),"learning":s.meta["learning"]["enabled"],
        "issues":[],"warnings":warnings,"native":m,"backups":backups}),
    )
}

pub(super) fn decoder(root: &Path, dir: &Path) -> Result<crate::decoder::Decoder> {
    let _lock = Snapshot::load(dir, false)?;
    checked(dir, None)?;
    crate::decoder::Decoder::legacy_read_only(root, None, None, &dir.join("native"))
}

pub(super) fn list(root: &Path, dir: &Path, args: &[&str]) -> Result<Vec<Value>> {
    let opts = Options::parse(root, args, false)?;
    let temp = Scratch::new(dir)?;
    let m = checked(dir, Some(&temp.0))?;
    let rows = table(&opts, &temp, None)?;
    if rows.len() != m["entry_count"] {
        return Err(CORRUPT.into());
    }
    Ok(rows)
}

pub(super) fn build(root: &Path, s: &Snapshot, args: &[&str]) -> Result<Value> {
    let opts = Options::parse(root, args, true)?;
    let bytes = read(&opts.base, MAX_BYTES)?.ok_or("invalid_base")?;
    let base_version = if let Some(raw) = read(&opts.manifest, MAX_BYTES)? {
        let m: Value = serde_json::from_slice(&raw).map_err(|_| "invalid_base")?;
        if m["files"]["lexicon-v1.jsonl"]["sha256"] != sha(&bytes) {
            return Err("invalid_base".into());
        }
        m["lexicon_version"].clone()
    } else if opts.require_manifest {
        return Err("invalid_base".into());
    } else {
        Value::Null
    };
    let mut entries = BTreeMap::new();
    for line in std::str::from_utf8(&bytes)
        .map_err(|_| "invalid_base")?
        .lines()
    {
        let mut row: Value = serde_json::from_str(line).map_err(|_| "invalid_base")?;
        if row["kind"] != "base" || row["source"].as_str().is_none_or(str::is_empty) {
            return Err("invalid_base".into());
        }
        row["kind"] = json!("custom");
        let (key, v) = entry(row)?;
        entries.insert(key, v["count"].as_u64().unwrap());
    }
    let n = entries.len();
    for (k, row) in &s.entries {
        let count = entries.entry(k.clone()).or_insert(0);
        *count = (*count + row["count"].as_u64().unwrap()).min(MAX_COUNT);
    }
    if entries.len() > MAX_ENTRIES || entries.keys().any(|k| k.0.chars().count() >= 16) {
        return Err(FAIL.into());
    }
    let temp = Scratch::new(&s.dir)?;
    let exported = table(&opts, &temp, Some(&entries))?;
    let mut actual = HashSet::new();
    for row in &exported {
        actual.insert((
            row["text"].as_str().ok_or(FAIL)?.to_owned(),
            row["pinyin"].as_str().ok_or(FAIL)?.to_owned(),
        ));
    }
    if actual.len() != entries.len() || !entries.keys().all(|k| actual.contains(k)) {
        return Err(FAIL.into());
    }
    let mut files = json!({});
    let mut hashes = json!({});
    for name in NAMES {
        let raw = read(&temp.0.join(name), MAX_BYTES)?.ok_or(FAIL)?;
        hashes[name] = json!(sha(&raw));
        files[name] = json!({"sha256":hashes[name],"bytes":raw.len()});
    }
    let probe = opts.probe(root, s, &temp.0)?;
    let manifest = json!({"schema":SCHEMA_NATIVE,"kind":"user","built_at":now(),"store_id":s.meta["store_id"],
        "store_revision":s.meta["revision"],"entry_count":entries.len(),"base_entry_count":n,
        "personal_entry_count":s.entries.len(),"base":{"sha256":sha(&bytes),"entry_count":n,"lexicon_version":base_version},"probe":probe,
        "files":files,"exported":exported.len(),"engine":{"backend":"libpinyin","backend_version":"2.6.0","runtime_dir":opts.runtime,"system_data":opts.data}});
    let target = s.dir.join("native");
    let old = s.dir.join(format!(".native-old-{}", uuid()?));
    let existed = target.try_exists().map_err(io_error)?;
    if existed {
        if !fs::symlink_metadata(&target).map_err(io_error)?.is_dir() {
            return Err("unsafe_directory".into());
        }
        // Never discard an unrelated directory or an unverifiable existing table.
        checked(&s.dir, None)?;
        fs::rename(&target, &old).map_err(io_error)?;
    }
    let published = fs::rename(&temp.0, &target)
        .map_err(io_error)
        .and_then(|_| {
            atomic(
                &s.dir.join("native-manifest.json"),
                manifest.to_string().as_bytes(),
                true,
            )
        });
    if let Err(err) = published {
        if !temp.0.exists() {
            let _ = fs::rename(&target, &temp.0);
        }
        if existed {
            let _ = fs::rename(old, target);
        }
        return Err(err);
    }
    if existed {
        for name in NAMES {
            let _ = fs::remove_file(old.join(name));
        }
        let _ = fs::remove_dir(old);
    }
    Ok(
        json!({"ok":true,"native":target,"entries":entries.len(),"base":n,"personal":s.entries.len(),
              "store_revision":s.meta["revision"],"files":hashes,"probe":probe}),
    )
}
