// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
}

fn service() -> Service {
    Service {
        sessions: HashMap::new(),
        model: Model {
            decoder: Decoder::new(root()).unwrap(),
            legacy: None,
            personal: None,
            domain: HashMap::new(),
            generation: 0,
        },
    }
}

fn request(s: &mut Service, op: &str, args: Value) -> Reply {
    s.call(&json!({"api_version":"1.0","session_id":"s","op":op,"args":args}))
}

#[test]
fn bounded_lines_resync_before_the_example_session() {
    let mut input = vec![b'x'; LINE_LIMIT as usize + 1000];
    input.extend_from_slice(b"\n{broken\n[]\n\xff\n");
    input.extend(std::fs::read(root().join("engine/examples/requests.jsonl")).unwrap());
    let mut out = Vec::new();
    service().serve(input.as_slice(), &mut out).unwrap();
    let replies: Vec<Value> = std::str::from_utf8(&out)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(replies.len(), 9);
    assert!(replies[..4].iter().all(|r| r["ok"] == false));
    assert!(replies[4..].iter().all(|r| r["ok"] == true));
    assert_eq!(replies[7]["result"]["commits"][0]["text"], "我爱北京天安门");
    assert_eq!(replies[8]["result"], Value::Null);
}

#[test]
fn cursor_page_and_revision_are_session_local() {
    let mut s = service();
    request(&mut s, "create", json!({"session_id":"s"})).unwrap();
    assert_eq!(
        request(&mut s, "configure", json!({"patch":{"learning":true}})).unwrap_err(),
        "learning_unavailable"
    );
    let old = request(&mut s, "input", json!({"text":"NIHAO"})).unwrap();
    let stale = &old["candidates"]["items"][0]["id"];
    let page = request(&mut s, "key", json!({"key":"Page_Down"})).unwrap();
    assert_eq!(page["candidates"]["page"], 1);
    assert_eq!(page["revision"], old["revision"]);
    let mixed = request(
        &mut s,
        "set_composition",
        json!({"text":"nihao🖥API","cursor":6}),
    )
    .unwrap();
    assert_eq!(mixed["preedit"]["cursor"], 6);
    assert_eq!(
        request(&mut s, "select", json!({"candidate_id":stale})).unwrap_err(),
        "stale_candidate"
    );
    let edited = request(&mut s, "edit", json!({"start":5,"end":6,"text":"V2"})).unwrap();
    assert_eq!(edited["input"]["text"], "nihaoV2API");
    let literal = request(&mut s, "commit", json!({"mode":"literal"})).unwrap();
    assert_eq!(literal["commits"][0]["text"], "nihaoV2API");
    let state = request(&mut s, "set_input", json!({"text":"nihao"})).unwrap();
    let selected = request(
        &mut s,
        "select",
        json!({"candidate_id":state["candidates"]["items"][0]["id"]}),
    )
    .unwrap();
    assert_eq!(selected["commits"][0]["text"], "你好");
    assert_eq!(
        request(&mut s, "state", json!({})).unwrap()["commits"],
        json!([])
    );
}

#[test]
fn sensitive_context_excludes_personal_candidates_and_learning() {
    let mut s = service();
    let dir = std::env::temp_dir().join(format!("server-ime-protocol-{}", store::uuid().unwrap()));
    s.model.personal = Some(Store::at(&dir));
    request(
        &mut s,
        "add_phrase",
        json!({"text":"醒禾试研栈","pinyin":"xing'he'shi'yan'zhan"}),
    )
    .unwrap();
    request(
        &mut s,
        "create",
        json!({"session_id":"s","config":{"learning":true}}),
    )
    .unwrap();
    let query = json!({"text":"xingheshiyanzhan"});
    let state = request(&mut s, "set_input", query.clone()).unwrap();
    assert_eq!(state["candidates"]["items"][0]["text"], "醒禾试研栈");
    let event = request(&mut s, "commit", json!({})).unwrap();
    assert_eq!(event["commits"][0]["learning"]["recorded"], true);
    let words = dir.join("words.jsonl");
    let before = std::fs::read(&words).unwrap();
    for ctx in [
        json!({"purpose":"pin"}),
        json!({"private":true}),
        json!({"hints":2048}),
    ] {
        request(&mut s, "set_context", ctx).unwrap();
        let state = request(&mut s, "set_input", query.clone()).unwrap();
        assert_ne!(state["candidates"]["items"][0]["text"], "醒禾试研栈");
        assert_eq!(state["personalization"]["active"], false);
        request(&mut s, "set_input", json!({"text":"nihao"})).unwrap();
        let event = request(&mut s, "commit", json!({})).unwrap();
        assert_eq!(event["commits"][0]["learning"]["recorded"], false);
    }
    assert_eq!(before, std::fs::read(words).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn domain_import_is_in_memory_and_invalid_batches_are_atomic() {
    let mut s = service();
    let row = json!({"text":"醒禾","pinyin":"xing he","kind":"base","source":"test","count":10});
    let invalid = json!({"entries":[row,{}]});
    assert!(request(&mut s, "import_dictionary", invalid).is_err());
    assert!(s.model.domain.is_empty());
    let mut preferred = row.clone();
    preferred["text"] = json!("型合");
    preferred["count"] = json!(50);
    let valid = json!({"entries":[row,preferred]});
    assert_eq!(
        request(&mut s, "import_dictionary", valid).unwrap()["persistent"],
        false
    );
    request(&mut s, "create", json!({"session_id":"s"})).unwrap();
    let result = request(&mut s, "input", json!({"text":"xinghe"})).unwrap();
    assert_eq!(result["candidates"]["items"][0]["text"], "型合");
    assert_eq!(
        request(&mut s, "set_composition", json!({"text":"A\u{200b}B"})).unwrap_err(),
        "invalid_input"
    );
    assert_eq!(
        request(&mut s, "learning_status", json!({})).unwrap()["available"],
        false
    );
}

#[test]
fn legacy_tables_are_isolated_and_read_only() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("server-ime-test-{}", store::uuid().unwrap()));
    decoder::legacy_fixture(root(), &dir);
    let fingerprint = || {
        fs::read_dir(&dir)
            .unwrap()
            .map(|e| {
                let file = e.unwrap();
                (file.file_name(), fs::read(file.path()).unwrap())
            })
            .collect::<HashMap<_, _>>()
    };
    let before = fingerprint();
    let (decoder, legacy) = Decoder::legacy_pair(root(), None, None, None, &dir).unwrap();
    let mut s = Service {
        sessions: HashMap::new(),
        model: Model {
            decoder,
            legacy: Some(legacy),
            personal: None,
            domain: HashMap::new(),
            generation: 0,
        },
    };
    request(&mut s, "create", json!({"session_id":"s"})).unwrap();
    for (ctx, expected) in [
        (json!({}), true),
        (json!({"purpose":"password"}), false),
        (json!({"private":true}), false),
        (json!({"hints":2048}), false),
        (json!({}), true),
    ] {
        request(&mut s, "set_context", ctx).unwrap();
        for op in ["set_input", "set_composition"] {
            let result = request(&mut s, op, json!({"text":"xingheshiyanzhan"})).unwrap();
            let items = result["candidates"]["items"].as_array().unwrap();
            assert_eq!(
                items.iter().any(|v| v["text"] == "醒禾试研栈"),
                expected,
                "{op} {items:?}"
            );
        }
    }
    drop(s);
    assert_eq!(before, fingerprint());
    fs::remove_dir_all(&dir).unwrap();
}
