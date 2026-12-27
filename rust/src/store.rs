//! The Linux v1 personal dictionary. One writer lock is shared with the legacy CLI.
// SPDX-License-Identifier: GPL-3.0-or-later

use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

mod eval;
mod maintenance;
mod native;
mod settings;
#[cfg(test)]
mod tests;
mod transfer;
pub(crate) use settings::validate;
pub use settings::{capabilities, defaults, load_settings, save_settings};
pub use transfer::lexicon_cli;

type Result<T> = std::result::Result<T, String>;
type Key = (String, String);
type Entries = BTreeMap<Key, Value>;
const SCHEMA: &str = "ime-lexicon-user/1";
const MAX_ENTRIES: usize = 20_000;
const MAX_COUNT: u64 = 1_000_000;
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const CORRUPT: &str = "store_corrupt";

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn now() -> String {
    let t = std::time::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_secs() as libc::time_t;
    // SAFETY: gmtime_r writes a single tm into caller-provided storage.
    let mut tm = unsafe { std::mem::zeroed::<libc::tm>() };
    unsafe { libc::gmtime_r(&t, &mut tm) };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

fn io_error(_: io::Error) -> String {
    "storage_error".to_owned()
}

fn private_dir(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(io_error)?;
    if !fs::symlink_metadata(dir).map_err(io_error)?.is_dir() {
        return Err("unsafe_directory".into());
    }
    Ok(())
}

fn open() -> OpenOptions {
    let mut opts = OpenOptions::new();
    opts.mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    opts
}

fn read(path: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
    let file = match open().read(true).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_error(e)),
    };
    if !file.metadata().map_err(io_error)?.is_file() {
        return Err("unsafe_file".into());
    }
    let mut data = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut data)
        .map_err(io_error)?;
    if data.len() as u64 > limit {
        return Err("limit_exceeded".into());
    }
    Ok(Some(data))
}

// Stage in the destination directory. Sync both the contents and directory entry.
// An export must never clobber an existing file (including the dictionary itself).
fn atomic(path: &Path, bytes: &[u8], replace: bool) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    private_dir(dir)?;
    let temp = dir.join(format!(".ime-{}.tmp", uuid()?));
    let mut file = open()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(io_error)?;
    let result = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        if replace {
            fs::rename(&temp, path)?;
        } else {
            fs::hard_link(&temp, path)?;
            fs::remove_file(&temp)?;
        }
        File::open(dir)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result.map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            "file_exists".into()
        } else {
            io_error(e)
        }
    })
}

pub(crate) fn uuid() -> Result<String> {
    Ok(fs::read_to_string("/proc/sys/kernel/random/uuid")
        .map_err(io_error)?
        .trim()
        .to_owned())
}

fn valid_text(text: &str) -> bool {
    (1..=16).contains(&text.chars().count()) && text.chars().all(|c| {
        matches!(c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x2fa1f)
    })
}

pub(crate) fn entry(mut row: Value) -> Result<(Key, Value)> {
    // Syllable inventory from lexicon/src/lexicon/records.py.
    static SYLLABLES: LazyLock<HashSet<&str>> = LazyLock::new(|| {
        include_str!("store/syllables.txt")
            .split_whitespace()
            .collect()
    });
    static DOMAIN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("^[a-z][a-z0-9_-]{0,31}$").unwrap());
    let text = row["text"]
        .as_str()
        .filter(|s| valid_text(s))
        .ok_or("invalid_text")?
        .to_owned();
    let pinyin = row["pinyin"]
        .as_str()
        .ok_or("invalid_pinyin")?
        .to_lowercase()
        .replace("u\u{308}", "v")
        .replace('ü', "v")
        .replace(['’', '`'], "'")
        .replace('·', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("'");
    let mut parts = pinyin.split('\'');
    if pinyin.len() > 200
        || parts.clone().count() != text.chars().count()
        || !parts.all(|s| SYLLABLES.contains(s))
    {
        return Err("invalid_pinyin".into());
    }
    let id = format!("w-{}", &sha(format!("{text}\0{pinyin}").as_bytes())[..16]);
    if !matches!(row["kind"].as_str(), Some("learned" | "custom"))
        || !matches!(row["count"].as_u64(), Some(1..=MAX_COUNT))
        || row.get("id").is_some_and(|v| v != &id)
        || row
            .get("domain")
            .is_some_and(|v| !DOMAIN.is_match(v.as_str().unwrap_or("")))
    {
        return Err("invalid_record".into());
    }
    row["id"] = id.into();
    row["pinyin"] = json!(pinyin);
    Ok(((text, pinyin), row))
}

fn counts(entries: &Entries) -> Value {
    let custom = entries.values().filter(|r| r["kind"] == "custom").count();
    json!({"base": 0, "custom": custom, "learned": entries.len() - custom, "total": entries.len()})
}

fn parse_words(words: &[u8]) -> Result<Entries> {
    let mut rows = Entries::new();
    for line in std::str::from_utf8(words)
        .map_err(|_| CORRUPT)?
        .lines()
        .filter(|s| !s.trim().is_empty())
    {
        let (key, row) =
            entry(serde_json::from_str(line).map_err(|_| CORRUPT)?).map_err(|_| CORRUPT)?;
        if rows.insert(key, row).is_some() || rows.len() > MAX_ENTRIES {
            return Err(CORRUPT.into());
        }
    }
    Ok(rows)
}

struct Snapshot {
    dir: PathBuf,
    _lock: File,
    meta: Value,
    entries: Entries,
}

impl Snapshot {
    fn load(dir: &Path, create: bool) -> Result<Self> {
        Self::load_inner(dir, create, false)
    }

    fn load_inner(dir: &Path, create: bool, repair_summary: bool) -> Result<Self> {
        if !create && !dir.try_exists().map_err(io_error)? {
            return Err("store_missing".into());
        }
        if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
            private_dir(parent)?;
        }
        private_dir(dir)?;
        let info = fs::symlink_metadata(dir).map_err(io_error)?;
        // SAFETY: geteuid takes no arguments and has no preconditions.
        if info.mode() & 0o022 != 0 || info.uid() != unsafe { libc::geteuid() } {
            return Err("unsafe_directory".into());
        }
        let lock = open()
            .read(true)
            .write(true)
            .create(true)
            .open(dir.join("lock"))
            .map_err(io_error)?;
        if !lock.metadata().map_err(io_error)?.is_file() {
            return Err("unsafe_file".into());
        }
        // SAFETY: the descriptor stays open until this snapshot is dropped.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err("store_locked".into());
        }
        let mut snapshot = Self {
            dir: dir.to_owned(),
            _lock: lock,
            meta: Value::Null,
            entries: Entries::new(),
        };
        let old = read(&dir.join("meta.json"), MAX_BYTES)?;
        let data = read(&dir.join("words.jsonl"), MAX_BYTES)?;
        let pending = dir.join(".meta.pending");
        let words = data.as_deref().unwrap_or_default();
        let digest = sha(words);
        let mut recover = false;
        if let Some(bytes) = read(&pending, MAX_BYTES)? {
            let tx: Value = serde_json::from_slice(&bytes).map_err(|_| CORRUPT)?;
            // A crash between renames leaves a complete, synced next metadata
            // record. Only roll it forward for the exact old/new pair.
            if tx["checksum"] != sha(tx["next"].to_string().as_bytes()) {
                return Err(CORRUPT.into());
            }
            if tx["previous"] == sha(old.as_deref().unwrap_or_default())
                && tx["next"]["files"]["words.jsonl"]["sha256"] == digest
            {
                snapshot.meta = tx["next"].clone();
                recover = true;
            }
        }
        if !recover {
            if let Some(bytes) = old {
                snapshot.meta = serde_json::from_slice(&bytes).map_err(|_| CORRUPT)?;
            } else {
                if !create {
                    return Err("store_missing".into());
                }
                for f in fs::read_dir(dir).map_err(io_error)? {
                    if f.map_err(io_error)?.file_name() != "lock" {
                        return Err(CORRUPT.into());
                    }
                }
                let stamp = now();
                snapshot.meta = json!({
                    "schema":SCHEMA, "store_id":uuid()?, "created_at":stamp, "updated_at":stamp,
                    "revision":0, "writer":"lexicon", "base":null,
                    "learning":{"enabled":false,"updated_at":stamp,"reason":"created disabled","actor":"init"},
                    "limits":{"max_entries": MAX_ENTRIES, "max_count": MAX_COUNT,"dedupe_window":256},
                    "last_event_ids":[],"last_action":null
                });
                snapshot.save(None)?;
                return Ok(snapshot);
            }
        }
        let meta = &snapshot.meta;
        if meta["schema"] != SCHEMA {
            return Err("incompatible_version".into());
        }
        let pending_creation = recover && data.is_none() && meta["revision"] == 0;
        if (data.is_none() && !pending_creation)
            || meta["revision"].as_u64().is_none()
            || !meta["learning"]["enabled"].is_boolean()
        {
            return Err(CORRUPT.into());
        }
        snapshot.entries = parse_words(words)?;
        if (!repair_summary || recover)
            && (counts(&snapshot.entries) != meta["counts"]
                || meta["files"]["words.jsonl"]["sha256"] != digest
                || meta["files"]["words.jsonl"]["bytes"] != words.len())
        {
            return Err(CORRUPT.into());
        }
        if recover {
            if pending_creation {
                atomic(&dir.join("words.jsonl"), &[], false)?;
            }
            atomic(&dir.join("meta.json"), meta.to_string().as_bytes(), true)?;
            let _ = fs::remove_file(pending);
        }
        Ok(snapshot)
    }

    fn record(&mut self, text: &str, reading: &str, source: &str, stamp: &str) -> Result<Key> {
        let (key, row) = entry(
            json!({"text":text,"pinyin":reading,"count":1,"kind":"learned",
                                   "source":source,"first_seen":stamp,"last_seen":stamp}),
        )?;
        let limit = self.meta["limits"]["max_entries"]
            .as_u64()
            .unwrap_or(MAX_ENTRIES as u64)
            .min(MAX_ENTRIES as u64) as usize;
        if let Some(old) = self.entries.get_mut(&key) {
            old["count"] = json!((old["count"].as_u64().unwrap() + 1).min(MAX_COUNT));
            old["last_seen"] = json!(stamp);
        } else if self.entries.len() < limit {
            self.entries.insert(key.clone(), row);
        } else {
            return Err("limit_exceeded".into());
        }
        Ok(key)
    }

    fn save(&mut self, action: Option<&str>) -> Result<()> {
        if self.entries.len() > MAX_ENTRIES {
            return Err("limit_exceeded".into());
        }
        let mut words = Vec::new();
        for row in self.entries.values() {
            serde_json::to_writer(&mut words, row).map_err(|_| "storage_error")?;
            words.push(b'\n');
        }
        if words.len() as u64 > MAX_BYTES {
            return Err("limit_exceeded".into());
        }
        if let Some(action) = action {
            let revision = self.meta["revision"]
                .as_u64()
                .unwrap()
                .checked_add(1)
                .ok_or("limit_exceeded")?;
            self.meta["revision"] = json!(revision);
            self.meta["updated_at"] = json!(now());
            self.meta["last_action"] = json!({"action":action,"at":self.meta["updated_at"]});
        }
        self.meta["counts"] = counts(&self.entries);
        let digest = sha(&words);
        let meta_path = self.dir.join("meta.json");
        if self.meta["files"]["words.jsonl"]["sha256"] == digest {
            return atomic(&meta_path, self.meta.to_string().as_bytes(), true);
        }
        self.meta["files"]["words.jsonl"] = json!({"bytes": words.len(), "sha256": digest});
        let pending = self.dir.join(".meta.pending");
        let old = read(&meta_path, MAX_BYTES)?.unwrap_or_default();
        let next = self.meta.to_string();
        let tx = json!({"previous":sha(&old), "next":self.meta, "checksum": sha(next.as_bytes())});
        let bytes = tx.to_string();
        if bytes.len() as u64 > MAX_BYTES {
            return Err("limit_exceeded".into());
        }
        atomic(&pending, bytes.as_bytes(), true)?;
        atomic(&self.dir.join("words.jsonl"), &words, true)?;
        atomic(&meta_path, next.as_bytes(), true)?;
        let _ = fs::remove_file(pending);
        Ok(())
    }

    fn set_learning(&mut self, enabled: bool, actor: &str, reason: &str) -> Result<()> {
        if self.meta["learning"]["enabled"] == enabled {
            return Ok(());
        }
        self.meta["learning"] = json!({
            "enabled":enabled, "updated_at":now(), "actor":actor, "reason":reason
        });
        let action = if enabled {
            "learning_on"
        } else {
            "learning_off"
        };
        self.save(Some(action))?;
        // The append-only switch audit is informational. It never contains
        // candidate text or readings and cannot roll back a completed commit.
        if let Ok(mut audit) = open()
            .append(true)
            .create(true)
            .open(self.dir.join("audit.jsonl"))
        {
            if matches!(audit.metadata(), Ok(m) if m.is_file() && m.nlink() == 1) {
                let record =
                    json!({"at":now(),"action":action,"details":{"actor":actor,"reason":reason}});
                let _ = writeln!(audit, "{record}");
                let _ = audit.sync_all();
            }
        }
        Ok(())
    }
}

pub struct Store {
    dir: PathBuf,
    error: Option<String>,
    enabled: bool,
    entries: usize,
    generation: u64,
    index: HashMap<String, Vec<Key>>,
}

impl Store {
    pub fn new(data_dir: &Path) -> Self {
        Self::at(&data_dir.join("learning"))
    }

    pub(crate) fn at(dir: &Path) -> Self {
        let mut store = Self {
            dir: dir.to_owned(),
            error: None,
            enabled: false,
            entries: 0,
            generation: 0,
            index: HashMap::new(),
        };
        let _ = store.reload();
        store
    }

    pub(crate) fn phrase(&mut self, args: &[String]) -> Result<Value> {
        let value = transfer::command(self.dir.clone(), args)?;
        self.reload()?;
        Ok(value)
    }

    fn update(&mut self, change: impl FnOnce(&mut Snapshot) -> Result<()>) -> Result<()> {
        let loaded = Snapshot::load(&self.dir, true).and_then(|mut s| {
            change(&mut s)?;
            Ok(s)
        });
        let s = loaded.map_err(|e| {
            self.error = Some(e.clone());
            if e != "store_locked" {
                self.enabled = false;
                self.entries = 0;
                self.index.clear();
            }
            e
        })?;
        self.error = None;
        self.enabled = s.meta["learning"]["enabled"] == true;
        self.entries = s.entries.len();
        self.index.clear();
        for key in s.entries.keys() {
            self.index
                .entry(key.1.replace('\'', ""))
                .or_default()
                .push(key.clone());
        }
        for keys in self.index.values_mut() {
            keys.sort_by_key(|k| {
                let row = &s.entries[k];
                (
                    std::cmp::Reverse(row["count"].as_u64().unwrap()),
                    row["last_seen"].as_str().unwrap_or(""),
                )
            });
        }
        self.generation += 1;
        Ok(())
    }

    pub fn reload(&mut self) -> Result<()> {
        self.update(|_| Ok(()))
    }

    pub fn status(&self) -> Value {
        json!({"available": self.error.is_none(), "store_error": self.error, "enabled":self.enabled,
               "entries":self.entries,"generation":self.generation, "native_rejected":0})
    }

    pub fn lookup(&self, raw: &str) -> Vec<Key> {
        if raw.bytes().all(|c| c.is_ascii_lowercase()) {
            return self.index.get(raw).cloned().unwrap_or_default();
        }
        self.index
            .get(&raw.to_lowercase().replace('ü', "v").replace('\'', ""))
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_learning(&mut self, enabled: bool) -> Result<()> {
        self.update(|s| s.set_learning(enabled, "engine", "engine configuration"))
    }

    // The caller additionally gates on the active session's privacy and learning
    // settings. Recheck the master switch under the lock before recording.
    pub fn learn(&mut self, units: &[Key]) -> Result<()> {
        self.learn_recorded(units).map(|_| ())
    }

    pub(crate) fn learn_recorded(&mut self, units: &[Key]) -> Result<Vec<bool>> {
        let mut recorded = vec![false; units.len()];
        if !self.enabled || units.is_empty() {
            return Ok(recorded);
        }
        self.update(|s| {
            if s.meta["learning"]["enabled"] != true {
                return Ok(());
            }
            let stamp = now();
            for (index, (text, reading)) in units.iter().enumerate() {
                recorded[index] = s.record(text, reading, "engine.candidate", &stamp).is_ok();
            }
            if recorded.contains(&true) {
                s.save(Some("learn"))?;
            }
            Ok(())
        })?;
        Ok(recorded)
    }
}
