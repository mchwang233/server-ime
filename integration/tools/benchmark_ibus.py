#!/usr/bin/env python3
"""Exercise a disposable, managed product session from benchmark_desktop.py.

Measure synchronous IBus requests during bursts. The panel check verifies that
the last revision reached the GTK process, without claiming a screen paint time.
"""
import argparse
import json
import os
from pathlib import Path
from time import monotonic, perf_counter_ns, sleep

import gi
gi.require_version("IBus", "1.0")
from gi.repository import Gio, GLib, IBus
from server_ime.controller import CONTROL, ESCAPE, PAGE_DOWN, RELEASE, SHIFT
from server_ime.ui_client import StateClient
from benchmark_panel import WORDS, stats


def spin(seconds):
    end = monotonic() + seconds
    context = GLib.MainContext.default()
    while monotonic() < end:
        while context.iteration(False):
            pass
        sleep(.001)


def wait_for_step(folder, step):
    deadline = monotonic() + 120
    while not (folder / str(step)).exists():
        if monotonic() > deadline or (folder / 'failed').exists():
            raise RuntimeError('Paired client unavailable')
        sleep(.005)


def exercise(ctx, client, repeats, pair_dir=None, side=0):
    commits, visible_tables, times = [], [], []
    ctx.connect("commit-text", lambda _, text: commits.append(text.get_text()))
    ctx.connect("update-lookup-table", lambda _, table, visible: visible_tables.append(visible))
    ctx.set_capabilities(int(IBus.Capabilite.FOCUS | IBus.Capabilite.PREEDIT_TEXT |
                             IBus.Capabilite.LOOKUP_TABLE | IBus.Capabilite.PROPERTY))
    ctx.focus_in()
    ctx.set_engine("server-ime")
    spin(.2)
    assert ctx.get_engine().get_name() == "server-ime"
    cid = next(c for c in client.list_contexts() if client.get_state(c)["focused"])

    def key(value, state=0, handled=True):
        start = perf_counter_ns()
        accepted = ctx.process_key_event(value, 0, state)
        elapsed = (perf_counter_ns() - start) / 1e6
        assert accepted == handled, (value, state, accepted)
        return elapsed

    def panel_ready(state):
        deadline = monotonic() + 4
        while monotonic() < deadline:
            reply = client.connection.call_sync(
                "org.freedesktop.IBus.ServerIME.Panel", "/org/freedesktop/IBus/ServerIME/Panel",
                "org.superpartner.ServerIME.Panel1", "Geometry", GLib.Variant("()", ()),
                None, Gio.DBusCallFlags.NONE, 4000, None)
            geometry = json.loads(reply.unpack()[0])
            if geometry["context_id"] == cid and geometry["revision"] == state["revision"]:
                if state["candidate_visible"]:
                    expected = state["candidates"][state["page_start"]]["id"]
                    if not geometry["rows"] or geometry["rows"][0]["id"] != expected:
                        spin(.005)
                        continue
                else:
                    assert not geometry["rows"]
                return
            spin(.005)
        raise RuntimeError("Panel did not reach current revision")

    ctx.set_cursor_location(30, 60, 1, 18)
    for r in range(repeats + 1):
        if pair_dir:
            # Alternate AB, BA with a single warm-up round, outside timing.
            step = 2 * r + ((r % 2) ^ side)
            if step:
                wait_for_step(pair_dir, step - 1)
            first = len(times)
        for raw in WORDS:
            for i, char in enumerate(raw):
                elapsed = key(ord(char))
                if r:
                    times.append(elapsed)
                ctx.set_cursor_location(40 + i * 9, 60, 1, 18)
            spin(.01)
            st = client.get_state(cid)
            assert st["preedit"]["text"] == raw and st["candidate_visible"] and not st["error"]
            panel_ready(st)
            key(ESCAPE)
        if pair_dir:
            (pair_dir / str(step)).write_text(json.dumps(times[first:]))

    if pair_dir:
        wait_for_step(pair_dir, 2 * repeats + 1)
    for ch in "nihao":
        key(ord(ch))
    key(32)
    spin(.05)
    assert commits == ["你好"]
    for ch in "ni":
        key(ord(ch))
    first = client.get_state(cid)
    key(PAGE_DOWN)
    page = client.get_state(cid)
    assert page["page_start"] == 5 and not client.select_candidate(first, first["candidates"][0]["id"])
    panel_ready(page)
    key(ord("2"))
    spin(.05)
    assert commits == ["你好", page["candidates"][6]["text"]]
    for ch in "ni":
        key(ord(ch))
    current = client.get_state(cid)
    panel_ready(current)
    selected = current["candidates"][1]
    assert client.select_candidate(current, selected["id"])
    spin(.05)
    after = client.get_state(cid)
    assert len(commits) == 3 and commits[-1] == selected["text"]
    assert after["revision"] > current["revision"] and not after["candidate_visible"]
    panel_ready(after)
    key(32, CONTROL)
    key(ord("x"), handled=False)
    key(0xFFE1, handled=False)
    key(0xFFE1, SHIFT | RELEASE, False)
    assert client.get_state(cid)["mode"] == "zh"
    key(ord("n"))
    ctx.set_content_type(int(IBus.InputPurpose.PASSWORD), 0)
    spin(.08)
    key(ord("z"), handled=False)
    private = client.get_state(cid)
    assert private["private"] and not private["candidates"] and not private["preedit"]["text"]
    panel_ready(private)
    assert not any(visible_tables)
    return {"key_roundtrip_ms": stats(times), "interaction_checks": "passed"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--pair-dir", type=Path)
    parser.add_argument("--side", type=int, choices=(0, 1), default=0)
    args = parser.parse_args()
    if args.repeats < 1 or os.environ.get("SERVER_IME_ISOLATED") != "1":
        parser.error("Use benchmark_desktop.py with a positive repeat count")
    client = StateClient()
    ctx = client.bus.create_input_context("server-ime-benchmark")
    try:
        print(json.dumps(exercise(ctx, client, args.repeats, args.pair_dir, args.side), indent=2))
    finally:
        ctx.focus_out()
        ctx.destroy()
        client.close()


if __name__ == "__main__":
    main()
