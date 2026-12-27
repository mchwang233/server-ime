// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

fn cer(a: &str, b: &str) -> f64 {
    let n = b.chars().count();
    let mut d: Vec<_> = (0..=n).collect();
    for (i, x) in a.chars().enumerate() {
        let mut prev = d[0];
        d[0] = i + 1;
        for (j, y) in b.chars().enumerate() {
            let cost = (prev + usize::from(x != y)).min(d[j] + 1).min(d[j + 1] + 1);
            prev = d[j + 1];
            d[j + 1] = cost;
        }
    }
    round(d[n] as f64 / n.max(a.chars().count()).max(1) as f64)
}
fn round(v: f64) -> f64 {
    (v * 10000.).round() / 10000.
}
fn summary(rows: &[Value]) -> Value {
    let n = rows.len();
    let one = rows.iter().filter(|r| r["top1"] == true).count();
    let five = rows.iter().filter(|r| r["top5"] == true).count();
    let errors = rows.iter().filter(|r| r["status"] == "error").count();
    let rate = |x: usize| round(x as f64 / n as f64);
    json!({"cases":n,"top1":one,"top5":five,"errors":errors,"top1_rate":rate(one),
        "top5_rate":rate(five),"error_rate":rate(errors),"mean_cer":round(rows.iter().filter_map(|r|r["cer"].as_f64()).sum::<f64>()/n as f64)})
}

pub(super) fn run(dir: &Path, args: &[&str]) -> Result<Value> {
    let root = crate::process::home_dir().map_err(|_| "missing_root")?;
    let mut corpus = root.join("lexicon/corpus/eval/cases-v1.jsonl");
    let mut manifest = corpus.with_file_name("manifest.json");
    let mut out = None;
    let mut with_native = false;
    let mut size = 5usize;
    let mut input = None;
    let mut opts = args.iter().copied();
    let probe = opts.next() == Some("engine-probe");
    if probe {
        input = Some(opts.next().ok_or("invalid_argument")?);
        with_native = dir.join("native").is_dir();
    }
    while let Some(opt) = opts.next() {
        match opt {
            "--with-native" if !probe => with_native = true,
            "--base-model" if probe => with_native = false,
            "--page-size" if probe => {
                size = opts
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|n| (1..=200).contains(n))
                    .ok_or("invalid_argument")?
            }
            "--out" if !probe => out = Some(Path::new(opts.next().ok_or("invalid_argument")?)),
            "--corpus" if !probe => corpus = PathBuf::from(opts.next().ok_or("invalid_argument")?),
            "--manifest" if !probe => {
                manifest = PathBuf::from(opts.next().ok_or("invalid_argument")?)
            }
            _ => return Err("invalid_argument".into()),
        }
    }
    let mut decoder = if with_native {
        native::decoder(&root, dir)?
    } else {
        crate::decoder::Decoder::new(&root)?
    };
    let cfg = json!({"input":{"correction":{"enabled":true},"page_size":5}});
    let mut decode = |raw: &str| decoder.decode_pinyin(raw, &cfg, &|_| vec![]);
    if let Some(raw) = input {
        let rows = decode(raw);
        let texts: Vec<_> = rows.iter().take(size).map(|r| &r.text).collect();
        return Ok(
            json!({"ok":true,"user_dir":with_native.then(||dir.join("native")),"result":{"texts":texts,"total":rows.len(),"pinyin":raw}}),
        );
    }
    let out = out.ok_or("invalid_argument")?;
    let m: Value = serde_json::from_slice(&read(&manifest, MAX_BYTES)?.ok_or("missing_manifest")?)
        .map_err(|_| "invalid_manifest")?;
    let bytes = read(&corpus, MAX_BYTES)?.ok_or("missing_corpus")?;
    if m["frozen"] != true || m["sha256"] != sha(&bytes) {
        return Err("corpus_frozen".into());
    }
    let mut rows = vec![];
    let mut groups: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for line in std::str::from_utf8(&bytes)
        .map_err(|_| "invalid_corpus")?
        .lines()
    {
        let v: Value = serde_json::from_str(line).map_err(|_| "invalid_corpus")?;
        let raw = v["input"].as_str().ok_or("invalid_corpus")?;
        let expected = v["expected"]
            .as_str()
            .filter(|s| s.chars().count() <= 80)
            .ok_or("invalid_corpus")?;
        let error = !raw.bytes().all(|b| b.is_ascii_lowercase() || b == b'\'');
        let texts: Vec<_> = if error {
            vec![]
        } else {
            decode(raw).into_iter().take(5).map(|r| r.text).collect()
        };
        let first = texts.first().map(String::as_str).unwrap_or("");
        let row = json!({"id":v["id"],"category":v["category"],"input":raw,"expected":expected,"top":texts,
            "status":if error{"error"}else{"ok"},"error":error.then_some("invalid_input"),"top1":expected==first,
            "top5":texts.iter().any(|t|t==expected),"cer":cer(first,expected)});
        groups
            .entry(v["category"].as_str().ok_or("invalid_corpus")?.to_owned())
            .or_default()
            .push(row.clone());
        rows.push(row);
    }
    if rows.len() < 200 {
        return Err("invalid_corpus".into());
    }
    let categories: BTreeMap<_, _> = groups.iter().map(|(k, v)| (k, summary(v))).collect();
    let report = json!({"schema":"ime-eval-result/1","scoring":"ime-eval-score/1","generated_at":now(),
        "corpus":{"file":corpus,"sha256":m["sha256"],"cases":rows.len(),"categories":m["categories"]},
        "configuration":{"learning":false,"training":false,"page_size":5,"user_dir":with_native.then(||dir.join("native"))},
        "engine":capabilities(),"overall":summary(&rows),"categories":categories,"rows":rows});
    atomic(out, report.to_string().as_bytes(), false)?;
    Ok(
        json!({"ok":true,"out":out,"overall":report["overall"],"configuration":report["configuration"]}),
    )
}
