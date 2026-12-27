#!/usr/bin/env python3
"""Replay the desktop defaults from insert_text through JSON encoding, without IBus or GTK.

Both paths use libime. Timings use independent processes. A separate untimed
pass compares native rows, full composition metadata and platform snapshots
using the same native decode. The input corpus always comes from this checkout.
"""
import argparse
from collections import defaultdict, deque
from contextlib import closing
import hashlib
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from time import perf_counter_ns
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
CORPUS = ROOT / "lexicon/corpus/eval/cases-v1.jsonl"


def stats(values):
    values = sorted(values)
    n = len(values)
    return {"samples": n, "mean": round(sum(values) / n, 3),
            **{f"p{p}": round(values[math.ceil(p * n / 100) - 1], 3) for p in (50, 95, 99)},
            "max": round(values[-1], 3)}


def create_manager(root, tmp):
    sys.path[:0] = [str(root / p) for p in
                    ("integration/src", "platform", "interface/src", "engine/src", "lexicon/src")]
    from server_ime_product.runtime import Manager

    return Manager(Path(tmp) / "config.json", tmp)


def check_composition(actual, expected, key):
    # The port hides annotations, input coverage, learning units and _local
    # selection coordinates. Compare the complete ordered rows before paging.
    if actual.total != expected.total or len(actual._order) != len(expected._order):
        raise SystemExit(f"Composition candidate count mismatch at {key}")
    for i, (a, b) in enumerate(zip(actual._order, expected._order)):
        if a != b:
            fields = sorted(k for k in a.keys() | b.keys() if k not in a or k not in b or a[k] != b[k])
            raise SystemExit(f"Composition mismatch at {key}, index {i}, fields {fields}")


def verify(cases, root=ROOT):
    """libime can rank candidates differently on independent runs, even in Python.

    Read each native result both ways before libime advances. Replay its scalar
    rows into a second session so the two composers see identical decoder input.
    """
    pending = deque()
    snapshots = {}
    checked = 0
    with tempfile.TemporaryDirectory() as tmp:
        manager = create_manager(root, tmp)
        with closing(manager.probe) as fast, closing(manager.create_session()) as ref:
            model = fast._session._libime
            if model is None or model.rust is None or ref._session._libime is not model:
                raise SystemExit("Expected two sessions sharing the accelerated libime model")
            decode, batch = model.decode, model.rust.candidates

            def capture(ctx, raw, flags):
                scalar = []  # Zero-candidate decodes skip the batch reader.

                def compare_readers(ctx, count, length):
                    rows = batch(ctx, count, length)
                    scalar.extend(model.scalar_candidates(ctx, count, length))
                    if rows != scalar:
                        raise SystemExit(f"Native candidate mismatch at {key}")
                    return rows

                with patch.object(model.rust, "candidates", compare_readers):
                    rows = decode(ctx, raw, flags)
                pending.append((raw, flags, scalar))
                return rows

            def replay(ctx, raw, flags):
                if not pending or pending[0][:2] != (raw, flags):
                    raise SystemExit(f"Different decode request at {key}")
                return pending.popleft()[2]

            def controller(port):
                def publish(state):
                    if not isinstance(state["candidates"], list):
                        state = dict(state, candidates=json.loads(state["candidates"].rows_json))
                        if state != ctrl.snapshot():
                            raise SystemExit(f"Native display snapshot mismatch at {key}")
                    prefix = '"id": "' + port._session._nonce + ":"
                    snapshots[port] = json.dumps(state, ensure_ascii=False).replace(prefix, '"id": "')
                ctrl = manager.create_controller(port, "bench", publish, lambda text: None)
                ctrl.custom_panel = True
                ctrl.enable()
                ctrl.focus_in()
                return ctrl

            a, b = controller(fast), controller(ref)
            for case in cases:
                a.reset()
                b.reset()
                for i, ch in enumerate(case["input"], 1):
                    key = f"{case['id']}/{i}"
                    snapshots.clear()
                    with patch.object(model, "decode", capture):
                        a.insert_text(ch)
                    with patch.object(model, "rust", None), patch.object(model, "decode", replay):
                        b.insert_text(ch)
                    if a.error or b.error or pending:
                        raise SystemExit(f"Conversion or decode replay failed at {key}")
                    check_composition(fast._session, ref._session, key)
                    if snapshots[fast] != snapshots[ref]:
                        raise SystemExit(f"Snapshot mismatch at {key}")
                    checked += 1
    return checked


def measure(cases, backend, repeats, root=ROOT):
    payload = ""

    def publish(state):
        nonlocal payload
        payload = json.dumps(state, ensure_ascii=False)

    timings, snapshots = defaultdict(list), {}
    with tempfile.TemporaryDirectory() as tmp:
        manager = create_manager(root, tmp)
        with closing(manager.probe) as probe:
            libime = probe._session._libime
            if libime is None or (getattr(libime, "rust", None) is not None) != (backend == "rust"):
                raise SystemExit(f"Could not activate the {backend} candidate path with libime")
            prefix = '"id": "' + probe._session._nonce + ":"
            controller = manager.create_controller(probe, "bench", publish, lambda text: None)
            controller.enable()
            controller.focus_in()
            # Round zero warms the model and the Python code before sampling.
            for r in range(repeats + 1):
                for case in (cases if r else cases[:6] + cases[120:123]):
                    controller.reset()
                    for i, ch in enumerate(case["input"], 1):
                        payload = ""
                        start = perf_counter_ns()
                        controller.insert_text(ch)
                        elapsed = (perf_counter_ns() - start) / 1e6
                        key = f"{r}/{case['id']}/{i}"
                        if controller.error or not payload or controller.composition != case["input"][:i]:
                            raise SystemExit(f"{backend} failed at round/case/character {key}")
                        if r:
                            timings["all"].append(elapsed)
                            timings[case["category"]].append(elapsed)
                            normalized = payload.replace(prefix, '"id": "')
                            snapshots[key] = hashlib.sha256(normalized.encode()).hexdigest()
    return {group: stats(values) for group, values in timings.items()}, snapshots


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="Source or unpacked product root")
    parser.add_argument("--backend", choices=("python", "rust", "both"), default="both")
    parser.add_argument("--repeats", type=int, default=1)
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("--repeats must be positive")
    root = args.root.resolve()
    if not (root / "integration/src/server_ime_product/runtime.py").is_file():
        parser.error("Expected a product runtime under --root")
    cases = [json.loads(line) for line in CORPUS.read_text(encoding="utf-8").splitlines()]
    if args.worker:
        print(json.dumps(measure(cases, args.backend, args.repeats, root)))
        return

    report = {"unit": "ms", "root": str(root), "repeats": args.repeats}
    reference = None
    for backend in (("python", "rust") if args.backend == "both" else (args.backend,)):
        cmd = [sys.executable, "-B", __file__, "--worker", "--root", root, "--backend", backend,
               "--repeats", str(args.repeats)]
        env = dict(os.environ, SERVER_IME_RUST="1" if backend == "rust" else "0")
        result = subprocess.run(cmd, env=env, stdout=subprocess.PIPE)
        if result.returncode:
            raise SystemExit(f"{backend} benchmark failed (exit {result.returncode})")
        report[backend], snapshots = json.loads(result.stdout)
        if reference is not None:
            if reference.keys() != snapshots.keys():
                raise SystemExit("Inconsistent snapshot keys")
            report["independent_run_differences"] = sum(
                digest != snapshots[key] for key, digest in reference.items())
            with patch.dict(os.environ, SERVER_IME_RUST="1"):
                report["matching_snapshots_same_decode"] = verify(cases, root)
        reference = snapshots
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
