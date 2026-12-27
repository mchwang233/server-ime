#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare ordered composition candidates from two independent products.

Example from the repository root:
  python3 -B integration/tools/compare_native.py \
    --payload delivery/build/rust-preview5/work/payload \
    --native rust/target/release/server-ime --correction both

This is an offline quality check. It uses no desktop session and does not time
typing. Both engines keep a session open. Use --limit 2 for a smoke run.
"""
import argparse
from contextlib import closing
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
CORPUS = ROOT / "lexicon/corpus/eval/cases-v1.jsonl"


def batch(command, cases, patch):
    requests = [dict(api_version="1.0", id=0, op="create",
                     args=dict(session_id="compare", config=patch))]
    requests.extend(dict(api_version="1.0", id=i, op="set_composition",
                         session_id="compare", args=dict(text=case["input"]))
                    for i, case in enumerate(cases, 1))
    result = subprocess.run(command, input="".join(json.dumps(r) + "\n" for r in requests),
                            capture_output=True, text=True, encoding="utf-8", timeout=120)
    replies = result.stdout.splitlines()
    if result.returncode or len(replies) != len(requests):
        raise SystemExit(f"engine returned {len(replies)}/{len(requests)} replies: {result.stderr}")
    for i, line in enumerate(replies):
        response = json.loads(line)
        if response.get("id") != i or response.get("ok") is not True:
            raise SystemExit(f"unexpected reply for request {i}: {response}")
        if i:
            yield [r["text"] for r in response["result"]["candidates"]["items"][:5]]


def compare(port_type, cases, payload, native, work, correction):
    settings = json.loads((payload / "interface/config/defaults.json").read_text("utf-8"))
    settings["input"]["correction"] = {"enabled": correction, "rules": []}
    settings["input"]["learning"] = False
    config = work / "settings.json"
    config.write_text(json.dumps(settings, ensure_ascii=False), encoding="utf-8")
    patch = {k: settings["input"][k] for k in (
        "schema", "incomplete", "page_size", "learning", "fuzzy", "correction")}
    command = [native, "--config", config, "--data-dir", work / "data",
               "--state-dir", work / "state", "engine"]
    counts = {k: {"same_order": 0, "legacy_hits": 0, "native_hits": 0} for k in (1, 5)}
    differences = []
    with closing(port_type(config=patch)) as legacy:
        for case, new in zip(cases, batch(command, cases, patch)):
            raw = case["input"]
            old = [r.text for r in legacy.convert(raw, len(raw)).candidates[:5]]
            for size, stats in counts.items():
                stats["same_order"] += old[:size] == new[:size]
                stats["legacy_hits"] += case["expected"] in old[:size]
                stats["native_hits"] += case["expected"] in new[:size]
            if old != new:
                differences.append({"id": case["id"], "legacy": old, "native": new})
    return {"correction": correction, "top1": counts[1], "top5": counts[5],
            "differences": differences}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--payload", type=Path, required=True, help="extracted Python or hybrid payload")
    parser.add_argument("--native", type=Path, default=ROOT / "rust/target/release/server-ime")
    parser.add_argument("--corpus", type=Path, default=CORPUS)
    parser.add_argument("--limit", type=int)
    parser.add_argument("--correction", choices=("on", "off", "both"), default="off")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    payload, native = args.payload.resolve(), args.native.resolve()
    if args.limit is not None and args.limit < 1:
        parser.error("--limit must be positive")
    if not (payload / "engine/src/server_ime_engine/platform_adapter.py").is_file():
        parser.error("missing legacy PlatformSession in --payload")
    if not native.is_file():
        parser.error("missing executable in --native")
    sys.dont_write_bytecode = True
    sys.path[:0] = [str(payload / name) for name in ("engine/src", "lexicon/src")]
    from server_ime_engine.platform_adapter import PlatformSession
    corpus = args.corpus.read_bytes()
    cases = [json.loads(line) for line in corpus.splitlines() if line.strip()][:args.limit]
    if not cases:
        parser.error("empty corpus")
    modes = [False, True] if args.correction == "both" else [args.correction == "on"]
    with tempfile.TemporaryDirectory(prefix="server-ime-compare-") as work:
        report = {
            "legacy": str(payload),
            "native": subprocess.check_output([native, "--version"], text=True).strip(),
            "method": "PlatformSession.convert vs JSONL set_composition, persistent sessions",
            "corpus_sha256": hashlib.sha256(corpus).hexdigest(),
            "cases": len(cases),
            "runs": [compare(PlatformSession, cases, payload, native, Path(work), mode)
                     for mode in modes],
        }
    output = json.dumps(report, ensure_ascii=False, indent=2)
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(output + "\n", encoding="utf-8")
    print(output)


if __name__ == "__main__":
    main()
