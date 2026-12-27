// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use serde_json::json;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
}

#[test]
fn desktop_cache_does_not_keep_user_rows_or_survive_reset() {
    let mut decoder = Decoder::new(root()).unwrap();
    let settings = json!({"input":{"page_size":5}});
    let lookup = |key: &str| match key {
        "nihao" => vec![("倪皓".into(), "ni'hao".into())],
        _ => vec![],
    };
    decoder.reuse_fragments(true);
    assert_eq!(
        decoder.decode_with("nihao", &settings, &lookup)[0].text,
        "倪皓"
    );
    let size = decoder.fragments.as_ref().unwrap().len();
    assert!(size > 0);
    assert_eq!(decoder.decode("nihao", &settings)[0].text, "你好");
    assert_eq!(decoder.fragments.as_ref().unwrap().len(), size);
    decoder.reuse_fragments(false);
    assert!(decoder.fragments.is_none());
    decoder.reuse_fragments(true);
    decoder.decode("nihao", &settings);
    decoder.reset();
    assert!(decoder.fragments.is_none());
}

#[test]
fn digit_routing_and_unicode_spans() {
    for (raw, cursor, value) in [
        ("", 0, true),
        ("nihao", 5, false),
        ("nüV2", 1, false),
        ("nüV2", 2, true),
        ("nüV2", 4, true),
        ("nihao🇨🇳shijie", 7, true),
        ("nihao🇨🇳shijie", 8, false),
        ("example.org/path", 4, true),
    ] {
        assert_eq!(literal_digits(raw, cursor), value, "{raw} @ {cursor}");
    }
    assert_eq!(
        protocol_spans("nüAPI2世界"),
        vec![
            json!({"start":0,"end":2,"kind":"pinyin","text":"nü"}),
            json!({"start":2,"end":8,"kind":"literal","text":"API2世界"}),
        ]
    );
}

#[test]
fn candidate_order_offsets_and_readings() {
    let mut decoder = Decoder::new(root()).unwrap();
    let settings = json!({"input":{"page_size":5}});
    assert_eq!(
        decoder.decode_pinyin("NÜ", &settings, &|_| vec![])[0].text,
        "女"
    );
    assert!(decoder
        .decode_pinyin("nihao1", &settings, &|_| vec![])
        .is_empty());
    let mixed: Value = serde_json::from_str(include_str!(
        "../../../engine/data/mixed-keystrokes-v1.json"
    ))
    .unwrap();
    for case in mixed["cases"].as_array().unwrap() {
        let raw = case["input"].as_str().unwrap();
        let cfg = json!({"input":{"schema":case["schema"]}});
        let rows = decoder.decode(raw, &cfg);
        assert!(
            rows.iter()
                .any(|r| r.text == case["expected"] && r.end == raw.chars().count()),
            "{raw}"
        );
        assert!(rows.len() <= 200);
        assert!(rows
            .iter()
            .all(|r| r.end > 0 && r.end <= raw.chars().count()));
    }
    for (raw, expected) in [
        ("nihao", "你好"),
        ("ni'hao", "你好"),
        ("nü", "女"),
        ("github", "GitHub"),
        ("women", "我们"),
        ("woyongdockerbushu", "我用Docker部署"),
    ] {
        assert_eq!(&decoder.decode(raw, &settings)[0].text, expected, "{raw}");
    }
    let rows = decoder.decode("nihaoAPI2shijie", &settings);
    assert_eq!(
        rows[0].units,
        vec![
            ("你好".into(), "ni'hao".into()),
            ("世界".into(), "shi'jie".into())
        ]
    );
    assert!(rows.iter().any(|r| r.text == "你好" && r.end == 5));
    assert!(rows.iter().any(|r| r.text == "你" && r.end == 2));
    assert_eq!(decoder.decode("nihaovv", &settings)[0].end, 5);
    assert_eq!(decoder.decode("pyhton", &settings)[1].text, "Python");
    assert_eq!(decoder.decode("women", &settings)[4].text, "women");
    assert!(decoder.decode(&"x".repeat(129), &settings).is_empty());
    let personal = |key: &str| {
        if key == "nihao" {
            vec![("倪皓".into(), "ni'hao".into())]
        } else {
            vec![]
        }
    };
    let conf = json!({"input":{"schema":"double_pinyin"}});
    assert_eq!(
        decoder.decode_with("nihkAPI2", &conf, &personal)[0].text,
        "倪皓API2"
    );
    assert_eq!(
        decoder.decode_with("ni'haoAPI2", &settings, &personal)[0].text,
        "倪皓API2"
    );
    decoder.reset();
    assert_eq!(decoder.decode("ni'haoAPI2", &settings)[0].text, "你好API2");
    assert!(decoder
        .predict(&["今天".into(), "天气".into()], 10)
        .contains(&"预报".into()));
}

#[test]
fn parser_modes_and_spelling() {
    let mut decoder = Decoder::new(root()).unwrap();
    for (rule, raw, expected) in [
        ("transpose", "huanyingguanglni", "欢迎光临"),
        ("delete", "shanghaiijiaotong", "上海交通"),
        ("insert", "shanghijiaotong", "上海交通"),
        ("substitute", "huanyingguanglim", "欢迎光临"),
    ] {
        let config = json!({"input":{"correction":{"enabled":true,"rules":[rule]}}});
        let rows = decoder.decode(raw, &config);
        assert!(
            rows.iter()
                .take(5)
                .any(|r| r.text == expected && r.end == raw.len()),
            "{raw}"
        );
    }
    for (rule, raw, expected) in [("z_zh", "zongwen", "中文"), ("g_k", "geji", "科技")] {
        let config = json!({"input":{"fuzzy":{"enabled":true,"rules":[rule]}}});
        assert_eq!(&decoder.decode(raw, &config)[0].text, expected);
    }
    let strict = json!({"input":{"incomplete":false}});
    assert!(decoder
        .decode("nh", &strict)
        .iter()
        .all(|r| r.text != "你好"));
    let all = json!({"input":{"correction":{"enabled":true,"rules":[]}}});
    let (text, positions) = Options::new(&all).rewrite("liou'on");
    assert_eq!(text, "liu'ong");
    assert_eq!(positions, [0, 1, 4, 4, 5, 7, 7, 7]);
    let fuzzy = json!({"input":{"fuzzy":{"enabled":true,"rules":["g_k"]}}});
    for raw in [
        "xi'an",
        "xi''an",
        "'xi'an'",
        "ni'hao'shi'jie'ni'hao'shi'jie",
    ] {
        let rows = decoder.decode(raw, &fuzzy);
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|row| row.end <= raw.len()));
    }
}
