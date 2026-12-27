// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::os::unix::fs::symlink;

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("server-ime-store-{}", uuid().unwrap()));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    fn cli(&self, args: &[&str]) -> Result<Value> {
        lexicon_cli(
            &self.0,
            &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        )
    }
    fn bytes(&self, file: &str) -> Vec<u8> {
        fs::read(self.0.join("learning").join(file)).unwrap()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn settings_preserve_unknown_keys_and_reject_invalid_or_corrupt_data() {
    let d = Temp::new();
    let file = d.0.join("settings.json");
    assert_eq!(load_settings(&file).unwrap(), defaults());
    assert!(!file.exists());
    let input = json!({"version":1, "input":{"schema":"double_pinyin", "double_pinyin_scheme":"ziranma",
        "fuzzy":{"enabled":true, "rules":["s_sh"], "future":true}, "correction":null},
        "shortcuts":{"commit_raw":" KP_Enter "}, "extra":[1]});
    let saved = save_settings(&file, &input).unwrap();
    assert_eq!(saved["input"]["fuzzy"]["future"], true);
    assert_eq!(saved["input"]["correction"]["enabled"], false);
    assert_eq!(saved["extra"], json!([1]));
    assert_eq!(saved["shortcuts"]["commit_raw"], "KP_Enter");
    assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
    for bad in [
        json!({"version":1,"input":{"learning":1}}),
        json!({"version":1,"input":{"fuzzy":{"rules":["l_n","l_n"]}}}),
        json!({"version":1,"input":{"correction":{"rules":["anything"]}}}),
        json!({"version":1,"input":{"page_size":10}}),
        json!({"version":1,"panel":{"font_scale":0}}),
        json!({"version":1,"shortcuts":{"unknown":"Return"}}),
        json!({"version":2}),
    ] {
        assert!(save_settings(&file, &bad).is_err());
    }
    assert_eq!(load_settings(&file).unwrap(), saved);
    fs::write(&file, b"invalid").unwrap();
    assert!(save_settings(&file, &defaults()).is_err());
    assert_eq!(fs::read(file).unwrap(), b"invalid");
}

#[test]
fn master_switch_is_rechecked_under_lock_and_only_eligible_words_are_learned() {
    let d = Temp::new();
    let mut store = Store::new(&d.0);
    let units = [
        ("星河".to_owned(), "xing'he".to_owned()),
        ("foo@example.org".to_owned(), "foo".to_owned()),
        ("星河".to_owned(), "xinghe".to_owned()),
    ];
    store.learn(&units).unwrap();
    assert!(d.bytes("words.jsonl").is_empty());
    store.set_learning(true).unwrap();
    store.learn(&units).unwrap();
    assert_eq!(store.status()["entries"], 1);
    assert_eq!(store.lookup("XINGHE"), vec![units[0].clone()]);
    let first = d.bytes("words.jsonl");
    let row: Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(row["count"], 1);
    // Same ID as lexicon.records.entry_id for the normalized reading.
    assert_eq!(row["id"], "w-bc1a8178f5ba97c9");
    d.cli(&["learning", "off"]).unwrap();
    store.learn(&units).unwrap();
    assert_eq!(first, d.bytes("words.jsonl"));
    assert_eq!(store.status()["enabled"], false);
    assert!(!String::from_utf8(d.bytes("audit.jsonl"))
        .unwrap()
        .contains("星河"));
    assert_eq!(store.dir.metadata().unwrap().mode() & 0o777, 0o700);
    for name in ["meta.json", "words.jsonl", "lock", "audit.jsonl"] {
        assert_eq!(
            store.dir.join(name).metadata().unwrap().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn lock_contention_and_corruption_do_not_overwrite_the_store() {
    let d = Temp::new();
    let mut store = Store::new(&d.0);
    let before = d.bytes("meta.json");
    let held = Snapshot::load(&store.dir, false).unwrap();
    assert_eq!(store.set_learning(true).unwrap_err(), "store_locked");
    drop(held);
    fs::write(store.dir.join("words.jsonl"), b"{}").unwrap();
    assert_eq!(store.reload().unwrap_err(), CORRUPT);
    assert_eq!(store.status()["available"], false);
    assert!(store.set_learning(true).is_err());
    assert!(d.cli(&["phrase", "add", "好", "hao"]).is_err());
    assert_eq!(d.bytes("words.jsonl"), b"{}");
    assert_eq!(d.bytes("meta.json"), before);
}

#[test]
fn interrupted_write_recovers_only_the_matching_metadata() {
    let d = Temp::new();
    let mut store = Store::new(&d.0);
    let before = d.bytes("meta.json");
    d.cli(&["phrase", "add", "女", "NÜ"]).unwrap();
    let after = d.bytes("meta.json");
    let next: Value = serde_json::from_slice(&after).unwrap();
    let tx = json!({"previous":sha(&before),"next":next,"checksum":sha(&after)});
    fs::write(store.dir.join("meta.json"), &before).unwrap();
    fs::write(store.dir.join(".meta.pending"), tx.to_string()).unwrap();
    store.reload().unwrap();
    assert_eq!(store.lookup("nv")[0].0, "女");
    assert_eq!(d.bytes("meta.json"), after);
    fs::write(store.dir.join(".meta.pending"), tx.to_string()).unwrap();
    fs::write(store.dir.join("meta.json"), b"broken").unwrap();
    assert!(store.reload().is_err());
    assert_eq!(d.bytes("meta.json"), b"broken");
}

#[test]
fn bundle_roundtrip_checks_checksum_and_preserves_local_learning_choice() {
    let a = Temp::new();
    let b = Temp::new();
    let path = a.0.join("bundle.json");
    let out = path.to_str().unwrap();
    a.cli(&["learning", "on"]).unwrap();
    a.cli(&["phrase", "add", "你好", "ni hao", "--count", "200"])
        .unwrap();
    a.cli(&["phrase", "add", "拟好", "ni hao"]).unwrap();
    a.cli(&["export", "--out", out]).unwrap();
    assert!(a.cli(&["export", "--out", out]).is_err());
    assert_eq!(b.cli(&["import", out, "--dry-run"]).unwrap()["added"], 2);
    assert!(!b.0.join("learning").exists());
    b.cli(&["import", out]).unwrap();
    let s = Store::new(&b.0);
    assert_eq!(s.status()["enabled"], false);
    assert_eq!(s.lookup("ni'hao")[0].0, "你好");
    let mut tampered: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    tampered["entries"][0]["count"] = json!(888);
    fs::write(&path, tampered.to_string()).unwrap();
    let before = b.bytes("words.jsonl");
    assert_eq!(
        b.cli(&["import", out, "--mode", "replace"]).unwrap_err(),
        "checksum_mismatch"
    );
    assert_eq!(b.bytes("words.jsonl"), before);
    assert_eq!(
        b.cli(&["phrase", "remove", "你好", "--pinyin", "ni hao"])
            .unwrap()["count"],
        1
    );
}

#[test]
fn symlinks_cannot_redirect_settings_or_word_writes() {
    let d = Temp::new();
    let other = Temp::new();
    let protected = other.0.join("settings.json");
    save_settings(&protected, &defaults()).unwrap();
    let settings = d.0.join("settings.json");
    symlink(&protected, &settings).unwrap();
    assert!(save_settings(&settings, &defaults()).is_err());
    assert!(settings.is_symlink());
    symlink(&other.0, d.0.join("learning")).unwrap();
    assert!(d.cli(&["phrase", "add", "好", "hao"]).is_err());
    assert!(!other.0.join("meta.json").exists());
}

#[test]
fn explicit_maintenance_commands_apply_only_to_valid_data() {
    let d = Temp::new();
    d.cli(&["learning", "on", "--actor", "test"]).unwrap();
    for options in [
        &["--private"][..],
        &["--not-eligible"],
        &["--purpose", "password"],
    ] {
        let mut command = vec!["learn", "星河", "xing he"];
        command.extend_from_slice(options);
        assert_eq!(d.cli(&command).unwrap()["recorded"], false);
    }
    assert!(d.bytes("words.jsonl").is_empty());
    let command = ["learn", "星河", "xing he", "--event-id", "sample"];
    assert_eq!(d.cli(&command).unwrap()["recorded"], true);
    assert_eq!(d.cli(&command).unwrap()["reason"], "duplicate_event");
    let snapshot = d.cli(&["backup", "--label", "demo"]).unwrap();
    let id = snapshot["backup_id"].as_str().unwrap();
    d.cli(&["phrase", "remove", "星河"]).unwrap();
    assert!(d.cli(&["backups", "restore", "../"]).is_err());
    let restored = d.cli(&["backups", "restore", id]).unwrap();
    assert_eq!(restored["entries"], 1);
    assert_eq!(d.cli(&["backups", "list"]).unwrap()["count"], 2);
    assert!(d.cli(&["backups", "prune", "--keep", "0"]).is_err());
    let pruned = d.cli(&["backups", "prune", "--keep", "1"]).unwrap();
    assert_eq!(pruned["removed"].as_array().unwrap().len(), 1);
    let remaining = pruned["kept"][0].as_str().unwrap();
    let path = d.0.join("learning/backups").join(remaining);
    fs::write(path.join("words.jsonl"), b"broken").unwrap();
    let before = d.bytes("words.jsonl");
    assert_eq!(
        d.cli(&["backups", "restore", remaining]).unwrap_err(),
        "checksum_mismatch"
    );
    assert_eq!(before, d.bytes("words.jsonl"));
}

#[test]
fn repair_requires_explicit_confirmation_preserves_metadata_and_never_rewrites_rows() {
    let d = Temp::new();
    d.cli(&["phrase", "add", "你好", "ni hao"]).unwrap();
    let words = d.bytes("words.jsonl");
    let mut meta: Value = serde_json::from_slice(&d.bytes("meta.json")).unwrap();
    meta["counts"]["total"] = json!(88);
    let broken = meta.to_string().into_bytes();
    fs::write(d.0.join("learning/meta.json"), &broken).unwrap();
    assert!(d.cli(&["verify"]).is_err());
    assert_eq!(d.cli(&["repair"]).unwrap()["applied"], false);
    assert_eq!(d.bytes("meta.json"), broken);
    let result = d.cli(&["repair", "--yes"]).unwrap();
    assert_eq!(result["applied"], true);
    assert_eq!(d.bytes(result["previous_meta"].as_str().unwrap()), broken);
    assert_eq!(d.bytes("words.jsonl"), words);
    assert_eq!(d.cli(&["verify"]).unwrap()["entries"], 1);
    fs::write(d.0.join("learning/words.jsonl"), b"bad").unwrap();
    assert!(d.cli(&["repair", "--yes"]).is_err());
    assert_eq!(d.bytes("words.jsonl"), b"bad");
}

#[test]
fn native_build_options_probe_verified_snapshot_and_staleness() {
    let d = Temp::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let dir = d.0.join("learning");
    let runtime = root.join("engine/vendor/runtime");
    let data = runtime.join("data");
    let base = root.join("lexicon/data/base/lexicon-v1.jsonl");
    let manifest = base.with_file_name("manifest.json");
    let options = [
        "--runtime-dir",
        runtime.to_str().unwrap(),
        "--system-data",
        data.to_str().unwrap(),
        "--base",
        base.to_str().unwrap(),
        "--base-manifest",
        manifest.to_str().unwrap(),
        "--probe",
        "1",
    ];
    let phrase = "醒禾试研栈";
    d.cli(&[
        "phrase",
        "add",
        phrase,
        "xing he shi yan zhan",
        "--count",
        "20000",
    ])
    .unwrap();
    assert_eq!(d.cli(&["status"]).unwrap()["native"], Value::Null);
    let s = Snapshot::load(&dir, false).unwrap();
    let result = native::build(root, &s, &options).unwrap();
    assert_eq!(result["personal"], 1);
    assert_eq!(result["probe"][0]["top"][0], phrase);
    let fingerprint = || {
        fs::read_dir(dir.join("native"))
            .unwrap()
            .map(|file| {
                let file = file.unwrap();
                (file.file_name(), sha(&fs::read(file.path()).unwrap()))
            })
            .collect::<BTreeMap<_, _>>()
    };
    let before = fingerprint();
    let rows = native::list(root, &dir, &options[..4]).unwrap();
    assert!(rows.iter().any(|v| v["text"] == phrase));
    let bad = d.0.join("mismatch.json");
    fs::write(&bad, b"{}").unwrap();
    assert_eq!(
        native::build(root, &s, &["--base-manifest", bad.to_str().unwrap()]).unwrap_err(),
        "invalid_base"
    );
    drop(s);
    let mut decoder = native::decoder(root, &dir).unwrap();
    let items = decoder.decode_pinyin("xingheshiyanzhan", &defaults(), &|_| vec![]);
    assert_eq!(items[0].text, phrase);
    drop(decoder);
    assert_eq!(
        d.cli(&["status"]).unwrap()["native"]["entry_count"],
        rows.len()
    );
    assert_eq!(d.cli(&["verify"]).unwrap()["warnings"], json!([]));
    d.cli(&["phrase", "remove", phrase]).unwrap();
    assert_eq!(
        d.cli(&["verify"]).unwrap()["warnings"][0]["code"],
        "native_stale"
    );
    assert_eq!(before, fingerprint());
    fs::write(dir.join("native/user.conf"), b"corrupt").unwrap();
    assert_eq!(d.cli(&["verify"]).unwrap_err(), "checksum_mismatch");
    assert!(native::decoder(root, &dir).is_err());
}
