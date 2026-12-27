#!/usr/bin/env python3
"""Measure v1 StateChanged encoding without a desktop or a live bus.

Time the controller event through entry to emit_signal, also timing the final
publish stage separately. Validation and size measurements are untimed.
The reconstructed D-Bus message excludes any
headers subsequently added by a bus daemon and all transport overhead.
"""
import argparse
from contextlib import closing
import json
from pathlib import Path
import tempfile
from time import perf_counter_ns

from gi.repository import Gio

from benchmark_panel import WORDS, stats
from benchmark_typing import ROOT, create_manager


class RecordingConnection:
    def __init__(self):
        self.signals = []

    def register_object(self, *args):
        return 1

    def unregister_object(self, registration):
        return True

    def is_closed(self):
        return False

    def emit_signal(self, destination, path, interface, name, params):
        finished = perf_counter_ns()
        self.signals.append((finished, destination, path, interface, name, params))
        return True


def benchmark(manager, service, connection, repeats):
    from server_ime.state_service import INTERFACE, OBJECT_PATH

    samples, elapsed = [], []
    event_start = 0

    def publish(state):
        start = perf_counter_ns()
        service.publish(state)
        if len(connection.signals) != 1:
            raise RuntimeError("Expected one signal per published state")
        end, dest, path, iface, name, params = connection.signals.pop()
        elapsed.append((end - event_start) / 1e6)
        if ((dest, path, iface, name) != (None, OBJECT_PATH, INTERFACE, "StateChanged")
                or params.get_type_string() != "(ss)"):
            raise RuntimeError("Unexpected v1 signal")
        context, payload = params.unpack()
        if context != ctrl.context_id or json.loads(payload) != ctrl.snapshot():
            raise RuntimeError("StateChanged differs from the full controller snapshot")
        message = Gio.DBusMessage.new_signal(path, iface, name)
        message.set_body(params)
        size = len(message.to_blob(Gio.DBusCapabilityFlags.NONE))
        samples.append(((end - start) / 1e6, len(payload.encode("utf-8")), params.get_size(), size))

    ctrl = manager.create_controller(manager.probe, "engine-" + "0" * 32, publish, lambda text: None)
    ctrl.custom_panel = True
    service.add(ctrl)
    ctrl.enable()
    ctrl.focus_in()
    ctrl.set_cursor_location(30, 60, 1, 18)
    typing, cursor, keys, moves = [], [], [], []
    for r in range(repeats + 1):  # First pass warms the engine and GLib.
        for word in WORDS:
            ctrl.reset()
            for i, char in enumerate(word):
                samples.clear()
                elapsed.clear()
                event_start = perf_counter_ns()
                if not ctrl.key(ord(char), 0, 0) or ctrl.error or not ctrl.conversion.candidates:
                    raise RuntimeError("Expected conversion candidates on each key")
                if len(samples) != 1:
                    raise RuntimeError("Expected one state update on a typing key")
                event_start = perf_counter_ns()
                ctrl.set_cursor_location(40 + i * 9, 60, 1, 18)
                if len(samples) != 2:
                    raise RuntimeError("Expected one state update on a cursor move")
                if r:
                    typing.append(samples[0])
                    cursor.append(samples[1])
                    keys.append(elapsed[0])
                    moves.append(elapsed[1])
    return {"keys": len(typing), **summarize(typing + cursor),
            "key_to_signal_ms": stats(keys), "cursor_to_signal_ms": stats(moves),
            "key_and_cursor_to_signal_ms": stats([a + b for a, b in zip(keys, moves)]),
            "typing": summarize(typing), "cursor_only": summarize(cursor),
            "publish_ms_per_key_with_cursor": stats([a[0] + b[0] for a, b in zip(typing, cursor)])}


def summarize(rows):
    times, payload, variant, message = zip(*rows)
    return {"messages": len(rows), "json_utf8_bytes": sum(payload), "variant_bytes": sum(variant),
            "dbus_message_bytes": sum(message), "publish_ms": stats(times)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="Source or unpacked product root")
    parser.add_argument("--repeats", type=int, default=5)
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("--repeats must be positive")
    root = args.root.resolve()
    if not (root / "integration/src/server_ime_product/runtime.py").is_file():
        parser.error("Expected a product runtime under --root")
    with tempfile.TemporaryDirectory() as tmp:
        manager = create_manager(root, tmp)
        from server_ime.state_service import StateService
        connection = RecordingConnection()
        with closing(manager.probe), closing(StateService(connection)) as service:
            report = benchmark(manager, service, connection, args.repeats)
    print(json.dumps({"root": str(root), "repeats": args.repeats,
                      "full_snapshots_verified": True, **report}, indent=2))


if __name__ == "__main__":
    main()
