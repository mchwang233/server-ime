#!/usr/bin/env python3
"""Interleave two product releases in disposable Xvnc/IBus sessions."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
from statistics import median
import subprocess
import sys
import tempfile

TOOLS = Path(__file__).resolve().parent


def measure(side, product, rounds, directory):
    try:
        data = subprocess.check_output([sys.executable, "-B", TOOLS / "benchmark_desktop.py",
                                        "--pair-dir", directory, "--side", str(side),
                                        "--rust", "1", "--root", product, "--repeats", str(rounds)],
                                       timeout=180 + 35*rounds)
        report = json.loads(data)
        assert report["ibus"]["interaction_checks"] == "passed"
        assert report["ibus"]["key_roundtrip_ms"]["samples"] == rounds*37
        return report["ibus"]
    except BaseException:
        (directory/"failed").touch()
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path)
    parser.add_argument("current", type=Path)
    parser.add_argument("--rounds", type=int, default=20)
    args = parser.parse_args()
    if args.rounds < 2 or args.rounds % 2:
        parser.error("Choose an even number of rounds")
    paths = [args.previous.resolve(), args.current.resolve()]
    with tempfile.TemporaryDirectory(prefix="ime-compare-") as tmp, ThreadPoolExecutor(2) as pool:
        folder = Path(tmp)
        results = list(pool.map(lambda i: measure(i, paths[i], args.rounds, folder), range(2)))
        samples = [[json.loads((folder / str(2*r+((r%2)^side))).read_text())
                    for r in range(1, args.rounds+1)] for side in range(2)]
        ratios = [median(b)/median(a) for a,b in zip(*samples)]
        print(json.dumps(dict(rounds=args.rounds, earlier=results[0], current=results[1],
                              faster_rounds=sum(r<1 for r in ratios),
                              median_round_ratio=median(ratios), samples_ms=samples), indent=2))


if __name__ == "__main__":
    main()
