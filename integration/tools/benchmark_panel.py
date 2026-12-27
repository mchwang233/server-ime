#!/usr/bin/env python3
"""Benchmark ProductPanel on an existing isolated X11 display.

Replay real controller snapshots prepared before timing. Measure synchronous
render and, separately, render plus currently ready GTK events. Neither waits
for a frame or includes input conversion, transport, or desktop presentation.
"""
import argparse
from contextlib import closing
import json
import math
import os
from pathlib import Path
from statistics import median
import sys
import tempfile
from time import perf_counter_ns
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[2]
WORDS = ("nihao", "zhongguoshurufa", "woyongdockerbushu")


def prepare(controller):
    frames = []
    for word in WORDS:
        controller.reset()
        for i, ch in enumerate(word):
            controller.insert_text(ch)
            if controller.error or not controller.conversion.candidates:
                raise RuntimeError("Expected real conversion candidates")
            frames.append(("typing", controller.snapshot()))
            controller.set_cursor_location(50 + i * 9, 100, 1, 18)
            frames.append(("cursor_only", controller.snapshot()))
    # Model fresh objects at the receiving end of the state channel.
    return json.loads(json.dumps(frames, ensure_ascii=False))


def stats(values):
    values = sorted(values)
    n = len(values)
    return {"samples": n, "median": round(median(values), 4),
            "p95": round(values[math.ceil(0.95 * n) - 1], 4),
            "mean": round(sum(values) / n, 4), "max": round(values[-1], 4)}


def check_interaction(panel, controller, commits):
    from gi.repository import Gdk

    controller.reset()
    controller.insert_text("ni")
    panel.render(controller.snapshot())
    if not panel.page(1) or panel.snapshot["page_start"] != controller.page_size:
        raise RuntimeError("Could not switch to the second page")
    controller.set_cursor_location(87, 130, 1, 18)
    state = controller.snapshot()
    panel.render(state)
    expected = state["candidates"][controller.page_size + 1]
    row = panel.rows[1]
    if row["id"] != expected["id"] or row["text_widget"].get_text() != expected["text"]:
        raise RuntimeError("Stale second-page row")
    event = Gdk.Event.new(Gdk.EventType.BUTTON_PRESS)
    event.button = 1
    row["widget"].emit("button-press-event", event)
    if commits != [expected["text"]]:
        raise RuntimeError("Row click did not commit the current candidate")
    controller.insert_text("wo")
    panel.render(controller.snapshot())
    if not panel.window.get_visible():
        raise RuntimeError("Expected a visible panel before password mode")
    controller.set_content_type(8, 0)
    panel.render(controller.snapshot())
    if panel.window.get_visible() or panel.rows or panel.snapshot["candidates"]:
        raise RuntimeError("Private context retained visible candidates")


def benchmark(manager, repeats):
    from server_ime_product.panel import ProductPanel
    from gi.repository import GLib

    commits = []
    ctrl = manager.create_controller(manager.probe, "bench", lambda state: None, commits.append)
    ctrl.enable()
    ctrl.focus_in()

    def act(state, kind, value):
        revision = state["revision"]
        accepted = (ctrl.move(value, page=True, revision=revision) if kind == "page"
                    else ctrl.select(value, revision=revision))
        return accepted, ctrl.snapshot()

    panel = ProductPanel(manager.view(), SimpleNamespace(act=act))
    context = GLib.MainContext.default()
    timings = {kind: {"render": [], "render_plus_ready_events": []}
               for kind in ("typing", "cursor_only")}
    for r in range(repeats + 1):  # warm up with a complete, uncounted pass
        for kind, state in prepare(ctrl):
            start = perf_counter_ns()
            panel.render(state)
            rendered = perf_counter_ns()
            while context.iteration(False):
                pass
            finished = perf_counter_ns()
            if (panel.snapshot["revision"] != state["revision"] or
                    panel.snapshot["cursor_rect"] != state["cursor_rect"]):
                raise RuntimeError("Panel did not track the latest cursor and revision")
            if r:
                timings[kind]["render"].append((rendered - start) / 1e6)
                timings[kind]["render_plus_ready_events"].append((finished - start) / 1e6)
    check_interaction(panel, ctrl, commits)
    return {kind: {label: stats(data) for label, data in groups.items()}
            for kind, groups in timings.items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="Source or unpacked product root")
    parser.add_argument("--repeats", type=int, default=5)
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("--repeats must be positive")
    if not os.environ.get("DISPLAY"):
        parser.error("Set DISPLAY to an isolated X11 display")
    os.environ.update(GDK_BACKEND="x11", SERVER_IME_UI_EVENTS="0")
    root = args.root.resolve()
    sys.path[:0] = [str(root / p) for p in
                    ("integration/src", "platform", "interface/src", "engine/src", "lexicon/src")]
    from server_ime_product.runtime import Manager

    with tempfile.TemporaryDirectory() as tmp:
        manager = Manager(Path(tmp) / "config.json", tmp)
        with closing(manager.probe):
            results = benchmark(manager, args.repeats)
    print(json.dumps({"unit": "ms", "root": str(root), "repeats": args.repeats,
                      "frame_wait": False, "interaction_checks": "passed", **results}, indent=2))


if __name__ == "__main__":
    main()
