"""Verify v1 JSON over real GLib variants without a live D-Bus connection."""
import json
import unittest
from unittest.mock import Mock

from gi.repository import GLib

from server_ime.controller import Controller
from server_ime.deterministic import create_session
from server_ime.port import Candidate, Conversion
from server_ime.state_service import INTERFACE, OBJECT_PATH, StateService


class StateSnapshotTest(unittest.TestCase):
    def setUp(self):
        self.bus = Mock()
        self.bus.is_closed.return_value = False
        self.service = StateService(self.bus)
        self.addCleanup(self.service.close)
        self.ctrl = Controller(create_session(), "test", self.service.publish, Mock())
        self.service.add(self.ctrl)
        self.ctrl.enable()
        self.ctrl.focus_in()
        self.ctrl.set_cursor_location(19, 20, 1, 15)

    def payloads(self):
        target, path, interface, name, params = self.bus.emit_signal.call_args.args
        self.assertEqual((target, path, interface, name), (None, OBJECT_PATH, INTERFACE, "StateChanged"))
        self.assertEqual(params.get_type_string(), "(ss)")
        context, payload = params.unpack()
        self.assertEqual(context, self.ctrl.context_id)
        invocation = Mock()
        self.service.call(self.bus, "client", OBJECT_PATH, INTERFACE, "GetState",
                          GLib.Variant("(s)", (context,)), invocation)
        reply = invocation.return_value.call_args.args[0]
        self.assertEqual(reply.get_type_string(), "(s)")
        return payload, reply.unpack()[0]

    def test_complete_compact_snapshot_in_both_channels(self):
        rows = tuple(Candidate(f"id:{i}", f'中文 "{i}" \\ test', "a, b: c\t\n") for i in range(200))
        self.ctrl.session.convert = lambda raw, cursor: Conversion(raw, cursor, rows, True)
        self.ctrl.composition = '拼音 + English "x" \\'
        self.ctrl.cursor = len(self.ctrl.composition)
        self.ctrl.convert()
        self.ctrl.move(1, page=True)
        state = self.ctrl.snapshot()
        self.assertEqual(len(state["candidates"]), 200)
        self.assertEqual(state["page_start"], 5)
        self.assertEqual(state["schema_version"], 1)
        compact = json.dumps(state, ensure_ascii=False, separators=(",", ":"))
        for payload in self.payloads():
            self.assertEqual(json.loads(payload), state)
            self.assertEqual(payload, compact)
            self.assertLess(len(payload.encode()), len(json.dumps(state, ensure_ascii=False).encode()))

    def test_cursor_snapshot_is_independent_and_emits_once_per_change(self):
        self.ctrl.key(ord("n"), 0, 0)
        self.ctrl.key(ord("i"), 0, 0)
        before = self.ctrl.snapshot()
        before["cursor_rect"]["x"] = -1
        self.assertEqual(self.ctrl.snapshot()["cursor_rect"]["x"], 19)
        self.bus.emit_signal.reset_mock()
        self.ctrl.set_cursor_location(19, 20, 1, 15)
        self.bus.emit_signal.assert_not_called()
        self.ctrl.set_cursor_location(23, 20, 1, 15)
        self.bus.emit_signal.assert_called_once()
        for payload in self.payloads():
            state = json.loads(payload)
            self.assertEqual(state["revision"], before["revision"] + 1)
            self.assertEqual(state["cursor_rect"]["x"], 23)
            self.assertEqual(state["candidates"], before["candidates"])
        self.assertFalse(self.ctrl.select("ni:0", before["revision"]))

    def test_password_and_pin_clear_both_channels(self):
        for purpose in (8, 9):
            self.ctrl.set_content_type(0, 0)
            self.ctrl.key(ord("n"), 0, 0)
            self.ctrl.key(ord("i"), 0, 0)
            self.assertTrue(self.ctrl.snapshot()["candidate_visible"])
            self.ctrl.set_content_type(purpose, 0)
            self.assertIsNone(self.service._active_rows)
            self.assertFalse(self.ctrl.key(ord("p"), 0, 0))
            for payload in self.payloads():
                state = json.loads(payload)
                self.assertTrue(state["private"] and state["direct_input"])
                self.assertEqual(state["preedit"], {"text": "", "cursor": 0, "visible": False})
                self.assertEqual(state["candidates"], [])
                self.assertFalse(state["candidate_visible"])

    def test_current_rows_only_and_independent_snapshots(self):
        for ch in "ni":
            self.ctrl.key(ord(ch), 0, 0)
        first = self.ctrl.snapshot()
        cached = self.service._active_rows
        self.assertIsNotNone(cached)
        self.ctrl.set_cursor_location(25, 20, 1, 15)
        self.ctrl.move(1, page=True)
        self.assertIs(cached, self.service._active_rows)
        for payload in self.payloads():
            self.assertEqual(json.loads(payload), self.ctrl.snapshot())
        # Changing only a display annotation must invalidate the encoded list.
        first["candidates"][0]["annotation"] = 'test "quoted" \\ 候选'
        updated = self.service._encode(first)
        self.assertEqual(json.loads(updated), first)
        self.assertIsNot(self.service._active_rows, cached)
        first["candidates"][0]["text"] = "changed after encoding"
        self.assertEqual(json.loads(self.service._encode(first)), first)
        self.ctrl.focus_out()
        self.assertIsNone(self.service._active_rows)

    def test_context_switch_reset_disconnect_and_removal_drop_cached_rows(self):
        for ch in "ni":
            self.ctrl.key(ord(ch), 0, 0)
        state = self.ctrl.snapshot()
        cached = self.service._active_rows
        self.service.publish(dict(state, context_id="second"))
        self.assertIsNot(cached, self.service._active_rows)
        self.service.remove("second")
        self.assertIsNone(self.service._active_rows)
        self.service.publish(state)
        self.assertIsNotNone(self.service._active_rows)
        self.ctrl.reset()
        self.assertIsNone(self.service._active_rows)
        for ch in "ni":
            self.ctrl.key(ord(ch), 0, 0)
        self.assertIsNotNone(self.service._active_rows)
        self.bus.is_closed.return_value = True
        self.ctrl.disable()
        self.assertIsNone(self.service._active_rows)


if __name__ == "__main__":
    unittest.main()
