//! UTF-8 JSON Lines conversion service. Disk personalization is opt-in.
// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    decoder::{self, Decoder, Row},
    store::{self, Store},
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{self, BufRead, Read, Write},
    path::Path,
};

mod session;
use session::Session;

type Reply<T = Value> = std::result::Result<T, String>;
type Pair = (String, String);
const ARG: &str = "invalid_argument";
const LINE_LIMIT: u64 = 65536;

fn config_defaults() -> Value {
    json!({"schema":"full_pinyin","incomplete":true,"learning":false,"page_size":5,
           "double_pinyin_scheme":"ziranma", "fuzzy":{"enabled":false,"rules":[]},
           "correction":{"enabled":true,"rules":[]}})
}

fn capabilities() -> Value {
    let mut caps = store::capabilities();
    caps["config_defaults"] = config_defaults();
    caps["max_sessions"] = json!(64);
    caps["operations"] = json!([
        "set_context",
        "add_phrase",
        "remove_phrase",
        "import_dictionary",
        "reload_lexicon",
        "learning_status",
        "set_composition",
        "input_text"
    ]);
    caps["composition"] = json!({"operations":["set_composition","input_text"],"preserves_literal":true,
        "partial_selection":true,"digit_policy":"digits in/after literal spans insert; pure-pinyin digits select; input_text always inserts"});
    caps
}

fn configure(mut base: Value, patch: &Value, store: &mut Option<Store>) -> Reply {
    for (key, v) in patch.as_object().ok_or("invalid_config")? {
        if base.get(key).is_none() || (key == "double_pinyin_scheme" && v != "ziranma") {
            return Err("unsupported_config".into());
        }
        if key == "fuzzy" || key == "correction" {
            if v.as_object()
                .is_none_or(|o| o.keys().any(|k| !matches!(k.as_str(), "enabled" | "rules")))
            {
                return Err("invalid_config".into());
            }
        }
        base[key] = v.clone();
    }
    let settings = store::validate(json!({"version":1,"input":base})).map_err(|err| {
        if err == "invalid_rules"
            || !matches!(
                base["schema"].as_str(),
                Some("full_pinyin" | "double_pinyin")
            )
        {
            "unsupported_config"
        } else if !matches!(base["page_size"].as_u64(), Some(1..=9)) {
            ARG
        } else {
            "invalid_config"
        }
    })?;
    for key in ["fuzzy", "correction"] {
        base[key] = settings["input"][key].clone();
    }
    if let Some(enable) = patch["learning"].as_bool() {
        if let Some(s) = store {
            s.set_learning(enable)?;
        } else if enable {
            return Err("learning_unavailable".into());
        }
    }
    Ok(base)
}

struct Model {
    decoder: Decoder,
    legacy: Option<Decoder>,
    personal: Option<Store>,
    domain: HashMap<String, Vec<(Pair, u64)>>,
    generation: u64,
}

impl Model {
    fn status(&self) -> Value {
        let mut status=self.personal.as_ref().map(Store::status).unwrap_or_else(||
            json!({"available":false,"enabled":false,"store_error":null,"entries":0,"native_rejected":0,"generation":0}));
        status["generation"] = json!(self.generation + status["generation"].as_u64().unwrap_or(0));
        status
    }

    fn import(&mut self, entries: &Value) -> Reply {
        let rows = entries
            .as_array()
            .filter(|r| r.len() <= 20_000)
            .ok_or("invalid_record")?;
        let mut domain = self.domain.clone();
        for row in rows {
            if row["kind"] != "base" || row["source"].as_str().is_none_or(str::is_empty) {
                return Err("invalid_record".into());
            }
            let mut data = row.clone();
            data["kind"] = json!("custom");
            let (key, _) = store::entry(data)?;
            if key.0.chars().count() >= 16 {
                return Err("invalid_record".into());
            }
            let bucket = domain.entry(key.1.replace('\'', "")).or_default();
            let count = row["count"].as_u64().ok_or("invalid_record")?;
            if let Some((_, frequency)) = bucket.iter_mut().find(|(pair, _)| pair == &key) {
                *frequency = count;
            } else {
                bucket.push((key, count));
            }
        }
        let total = domain.values().map(Vec::len).sum::<usize>();
        if total > 20_000 {
            return Err("dictionary_error".into());
        }
        for bucket in domain.values_mut() {
            bucket.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        }
        self.domain = domain;
        self.generation += 1;
        Ok(
            json!({"accepted":rows.len(),"total":total,"persistent":false,"generation":self.status()["generation"]}),
        )
    }

    fn phrase(&mut self, add: bool, args: &Value) -> Reply {
        let text = args["text"].as_str().ok_or(ARG)?;
        if text.starts_with('-') {
            return Err(ARG.into());
        }
        let mut cmd = vec![
            "phrase".into(),
            if add { "add".into() } else { "remove".into() },
            text.into(),
        ];
        if add {
            cmd.push(args["pinyin"].as_str().ok_or(ARG)?.to_owned());
            if let Some(n) = args.get("count") {
                cmd.extend(["--count".to_owned(), n.as_u64().ok_or(ARG)?.to_string()]);
            }
        } else if !args["pinyin"].is_null() {
            cmd.extend([
                "--pinyin".to_owned(),
                args["pinyin"].as_str().ok_or(ARG)?.to_owned(),
            ]);
        }
        self.personal
            .as_mut()
            .ok_or("learning_unavailable")?
            .phrase(&cmd)
    }
}

struct Service {
    sessions: HashMap<String, Session>,
    model: Model,
}

impl Service {
    fn call(&mut self, request: &Value) -> Reply {
        if !request.is_object() {
            return Err("invalid_request".into());
        }
        if request["api_version"] != "1.0" {
            return Err("unsupported_version".into());
        }
        let op = request["op"].as_str().ok_or("invalid_request")?;
        let empty = json!({});
        let args = request.get("args").unwrap_or(&empty);
        let keys: &[&str] = match op {
            "capabilities" | "destroy" | "learning_status" | "reload_lexicon" | "reset"
            | "state" => &[],
            "create" => &["config", "session_id"],
            "add_phrase" => &["text", "pinyin", "count"],
            "remove_phrase" => &["text", "pinyin"],
            "import_dictionary" => &["entries"],
            "set_context" => &["private", "purpose", "hints"],
            "set_input" | "set_composition" => &["text", "cursor"],
            "input" | "input_text" => &["text"],
            "edit" => &["start", "end", "text"],
            "configure" => &["patch"],
            "select" => &["candidate_id"],
            "commit" => &["mode"],
            "key" => &["key"],
            "candidates" => &["page"],
            _ => return Err("unknown_operation".into()),
        };
        if args
            .as_object()
            .ok_or("invalid_request")?
            .keys()
            .any(|k| !keys.contains(&k.as_str()))
        {
            return Err(ARG.into());
        }
        match op {
            "capabilities" => Ok(capabilities()),
            "learning_status" => Ok(self.model.status()),
            "add_phrase" | "remove_phrase" | "import_dictionary" | "reload_lexicon" => {
                let response = match op {
                    "import_dictionary" => self.model.import(args.get("entries").ok_or(ARG)?)?,
                    "reload_lexicon" => {
                        if let Some(store) = &mut self.model.personal {
                            store.reload()?;
                        }
                        self.model.status()
                    }
                    _ => self.model.phrase(op == "add_phrase", args)?,
                };
                for session in self.sessions.values_mut() {
                    session.refresh(&mut self.model);
                }
                Ok(response)
            }
            "create" => {
                let id = if args["session_id"].is_null() {
                    store::uuid()?
                } else {
                    args["session_id"].as_str().ok_or(ARG)?.to_owned()
                };
                if !(1..=64).contains(&id.len())
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    return Err(ARG.into());
                }
                if self.sessions.contains_key(&id) {
                    return Err("session_exists".into());
                }
                if self.sessions.len() >= 64 {
                    return Err("session_limit".into());
                }
                let patch = if args["config"].is_null() {
                    &empty
                } else {
                    &args["config"]
                };
                let config = configure(config_defaults(), patch, &mut self.model.personal)?;
                let mut session = Session::new(id.clone(), config)?;
                let state = session.call("state", &empty, &mut self.model)?;
                self.sessions.insert(id, session);
                Ok(state)
            }
            _ => {
                let id = request["session_id"].as_str().ok_or("unknown_session")?;
                if op == "destroy" {
                    self.sessions.remove(id).ok_or("unknown_session")?;
                    return Ok(Value::Null);
                }
                self.sessions
                    .get_mut(id)
                    .ok_or("unknown_session")?
                    .call(op, args, &mut self.model)
            }
        }
    }

    fn handle(&mut self, line: &[u8]) -> Value {
        let mut id = Value::Null;
        let result = (|| -> Reply {
            let request: Value = serde_json::from_slice(line).map_err(|_| "invalid_json")?;
            let key = &request["id"];
            if !(key.is_string() || key.is_i64() || key.is_u64() || key.is_null()) {
                return Err("invalid_request".into());
            }
            id = key.clone();
            self.call(&request)
        })();
        match result {
            Ok(v) => json!({"api_version":"1.0","id":id,"ok":true,"result":v}),
            Err(code) => json!({"api_version":"1.0","id":id,"ok":false,
                              "error":{"code":code,"message":code.replace('_'," ")}}),
        }
    }

    fn serve(&mut self, mut input: impl BufRead, mut out: impl Write) -> io::Result<()> {
        let mut line = Vec::new();
        loop {
            line.clear();
            if (&mut input)
                .take(LINE_LIMIT + 1)
                .read_until(b'\n', &mut line)?
                == 0
            {
                return Ok(());
            }
            if line.len() > LINE_LIMIT as usize {
                if !line.ends_with(b"\n") {
                    input.skip_until(b'\n')?;
                }
                line.clear();
            }
            writeln!(out, "{}", self.handle(&line))?;
            out.flush()?;
        }
    }
}

#[derive(Default, Debug)]
struct EnginePaths<'a> {
    runtime: Option<&'a Path>,
    data: Option<&'a Path>,
    base: Option<&'a Path>,
    personal: Option<&'a Path>,
    legacy: Option<&'a Path>,
}

fn engine_paths(args: &[String]) -> crate::Result<Option<EnginePaths<'_>>> {
    let mut paths = EnginePaths::default();
    let mut opts = args.iter();
    while let Some(arg) = opts.next() {
        let (option, value) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(key, v)| (key, Some(v)));
        match option {
            "--capabilities" => {
                println!("{}", capabilities());
                return Ok(None);
            }
            "--runtime-dir" | "--data-dir" | "--base-lexicon" | "--user-data-dir"
            | "--user-dir" => {
                let value = value
                    .or_else(|| opts.next().map(String::as_str))
                    .filter(|v| !v.is_empty() && !v.starts_with("--"))
                    .ok_or_else(|| format!("Missing path after {option}"))?;
                let path = Some(Path::new(value));
                match option {
                    "--runtime-dir" => paths.runtime = path,
                    "--data-dir" => paths.data = path,
                    "--base-lexicon" => paths.base = path,
                    "--user-dir" => paths.legacy = path,
                    _ => paths.personal = path,
                }
            }
            "--help" | "-h" => {
                println!("server-ime engine [--capabilities] [--runtime-dir DIR] [--data-dir DIR] [--base-lexicon FILE] [--user-data-dir DIR] [--user-dir DIR]\n\
                    --runtime-dir selects a trusted libpinyin runtime containing lib/ and data/.\n\
                    --data-dir overrides its data/ directory. --base-lexicon supplies base JSON Lines records.\n\
                    --user-dir loads a private snapshot of trusted legacy tables for non-sensitive sessions.");
                return Ok(None);
            }
            _ => return Err("Unsupported engine option".into()),
        }
    }
    Ok(Some(paths))
}

/// Validate caller-supplied records and the optional adjacent manifest before
/// handing data to the model. Nothing is copied into the personal dictionary.
fn checked_base(path: &Path) -> crate::Result<String> {
    use sha2::{Digest, Sha256};
    let source = std::fs::read_to_string(path)
        .map_err(|e| format!("--base-lexicon {}: {e}", path.display()))?;
    let manifest = path.with_file_name("manifest.json");
    if manifest.is_file() {
        let metadata: Value = serde_json::from_slice(&std::fs::read(manifest)?)?;
        if let Some(hash) = metadata["files"]["lexicon-v1.jsonl"]["sha256"].as_str() {
            if hash != format!("{:x}", Sha256::digest(source.as_bytes())) {
                return Err("base lexicon does not match its manifest".into());
            }
        }
    }
    let mut checked = String::new();
    for (index, line) in source.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let mut row: Value = serde_json::from_str(line)?;
        if row["kind"] != "base" || row["source"].as_str().is_none_or(str::is_empty) {
            return Err(format!("invalid base lexicon record at line {}", index + 1).into());
        }
        // Apply the same reading, count, ID and text checks as import_dictionary.
        row["kind"] = json!("custom");
        let (_, mut canonical) =
            store::entry(row).map_err(|e| format!("base lexicon line {}: {e}", index + 1))?;
        canonical["kind"] = json!("base");
        checked.push_str(&canonical.to_string());
        checked.push('\n');
    }
    Ok(checked)
}

pub fn run(root: &Path, args: &[String]) -> crate::Result<()> {
    let Some(paths) = engine_paths(args)? else {
        return Ok(());
    };
    let base = paths.base.map(checked_base).transpose()?;
    let (decoder, legacy) = if let Some(source) = paths.legacy {
        let (public, user) = Decoder::legacy_pair(root, paths.runtime, paths.data, base, source)?;
        (public, Some(user))
    } else {
        (
            Decoder::with_model(root, paths.runtime, paths.data, base)?,
            None,
        )
    };
    let mut service = Service {
        sessions: HashMap::new(),
        model: Model {
            decoder,
            legacy,
            personal: paths.personal.map(Store::at),
            domain: HashMap::new(),
            generation: 0,
        },
    };
    match service.serve(io::stdin().lock(), io::stdout().lock()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[test]
fn model_path_options() {
    let args = [
        "--runtime-dir",
        "runtime",
        "--data-dir=data",
        "--base-lexicon",
        "base.jsonl",
        "--user-data-dir",
        "words",
    ]
    .map(String::from);
    let paths = engine_paths(&args).unwrap().unwrap();
    assert_eq!(paths.runtime, Some(Path::new("runtime")));
    assert_eq!(paths.data, Some(Path::new("data")));
    assert_eq!(paths.base, Some(Path::new("base.jsonl")));
    assert_eq!(paths.personal, Some(Path::new("words")));
    assert!(engine_paths(&["--runtime-dir".into()]).is_err());
    assert_eq!(
        engine_paths(&["--user-dir=original".into()])
            .unwrap()
            .unwrap()
            .legacy,
        Some(Path::new("original"))
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let runtime = root.join("engine/vendor/runtime");
    let data = runtime.join("data");
    let base = checked_base(&root.join("lexicon/data/base/lexicon-v1.jsonl")).unwrap();
    let mut decoder = Decoder::with_model(root, Some(&runtime), Some(&data), Some(base)).unwrap();
    assert_eq!(
        decoder.decode("nihk", &json!({"input":{"schema":"double_pinyin"}}))[0].text,
        "你好"
    );
}

#[cfg(test)]
#[test]
fn custom_base_checks_source_reading_and_manifest() {
    let dir = std::env::temp_dir().join(format!("server-ime-base-{}", store::uuid().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("base.jsonl");
    let mut entry = json!({"text":"女","pinyin":"nü","kind":"base","count":10});
    std::fs::write(&path, entry.to_string()).unwrap();
    assert!(checked_base(&path).is_err());
    entry["source"] = json!("test");
    std::fs::write(&path, entry.to_string()).unwrap();
    let row: Value = serde_json::from_str(&checked_base(&path).unwrap()).unwrap();
    assert_eq!(row["pinyin"], "nv");
    std::fs::write(
        dir.join("manifest.json"),
        r#"{"files":{"lexicon-v1.jsonl":{"sha256":"mismatch"}}}"#,
    )
    .unwrap();
    assert!(checked_base(&path)
        .unwrap_err()
        .to_string()
        .contains("manifest"));
    std::fs::remove_dir_all(&dir).unwrap();
}
