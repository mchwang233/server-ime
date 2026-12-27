"""Exercise the product's custom v1 publisher without a live bus or user data."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

from gi.repository import GLib

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / p) for p in
                ('integration/src', 'platform', 'interface/src', 'engine/src', 'lexicon/src')]
from server_ime.port import DisplayConversion
from server_ime.state_service import StateService
from server_ime_engine import rust_backend
from server_ime_product.runtime import Manager


class DisplayTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        manager = Manager(Path(tmp.name) / 'config.json', tmp.name)
        self.addCleanup(manager.probe.close)
        self.native = getattr(manager.probe._session._libime, 'rust', None)
        bus = self.bus = Mock()
        bus.is_closed.return_value = False
        self.service = StateService(bus)
        self.addCleanup(self.service.close)
        self.commits = []
        ctrl = self.ctrl = manager.create_controller(manager.probe, 'display',
                                                     self.service.publish, self.commits.append)
        self.service.add(ctrl)
        ctrl.custom_panel = True
        ctrl.enable()
        ctrl.focus_in()

    def verify_snapshot(self):
        ctrl = self.ctrl
        actual = self.bus.emit_signal.call_args.args[-1].unpack()[1]
        request = Mock()
        self.service.call(self.bus, None, None, None, 'GetState',
                          GLib.Variant('(s)', (ctrl.context_id,)), request)
        self.assertEqual(actual, request.return_value.call_args.args[0].unpack()[0])
        self.assertEqual(json.loads(actual), ctrl.snapshot())
        self.assertFalse(ctrl.error)

    def test_page_and_caret_reuse_without_reaccepting_old_click(self):
        ctrl = self.ctrl
        ctrl.insert_text('ni')
        self.verify_snapshot()
        active = ctrl.conversion
        self.assertEqual(type(active) is DisplayConversion, bool(self.native))
        old = ctrl.snapshot()
        old['candidates'][0]['text'] = 'private mutation'
        ctrl.set_cursor_location(20, 5, 1, 15)
        ctrl.move(1, page=True)
        self.assertIs(ctrl.conversion, active)
        self.verify_snapshot()
        self.assertNotEqual(ctrl.snapshot()['candidates'][0]['text'], 'private mutation')
        chosen = active.candidates[ctrl.selected]
        self.assertFalse(ctrl.select(chosen.id, old['revision']))
        self.assertTrue(ctrl.select(chosen.id, ctrl.revision))
        self.assertEqual(self.commits, [chosen.text])
        self.verify_snapshot()

    def test_sensitive_context_and_reset_release_batch(self):
        ctrl = self.ctrl
        for action in (ctrl.reset, ctrl.focus_out, lambda: ctrl.set_content_type(8, 0),
                       lambda: ctrl.set_content_type(9, 0), ctrl.disable):
            ctrl.set_content_type(0, 0)
            ctrl.focus_in()
            ctrl.insert_text('woyongdockerbushu')
            self.verify_snapshot()
            self.assertTrue(ctrl.conversion.candidates)
            action()
            self.assertFalse(ctrl.conversion.candidates)
            self.assertFalse(isinstance(ctrl.conversion, DisplayConversion))
            self.assertIsNone(self.service._active_rows)
            self.verify_snapshot()

    def test_standard_port_and_buffer_fallback(self):
        self.ctrl.custom_panel = False
        self.ctrl.insert_text('ni')
        self.assertIsInstance(self.ctrl.publication()['candidates'], list)
        self.verify_snapshot()
        self.ctrl.custom_panel = True
        with patch.object(rust_backend, 'BUFFER_SIZE', 4):
            self.ctrl.insert_text('hao')
        self.assertIsInstance(self.ctrl.publication()['candidates'], list)
        self.assertEqual(self.ctrl.conversion.candidates[0].text, '你好')
        self.verify_snapshot()

    def test_display_encoder_exact_json_and_invalid_rows(self):
        if not self.native:
            self.skipTest('Rust disabled')
        prefix = 'abc-DEF_012:999:'
        texts = ['中"文\\a', '𠀀😊\u2028', ''.join(map(chr, range(1, 32))), 'id":"text']
        texts += [str(i) for i in range(196)]
        ids, encoded = self.native.display(prefix, texts)
        expected = [dict(id=prefix + str(i), text=t, annotation='', index=i) for i, t in enumerate(texts)]
        self.assertEqual(list(ids), [r['id'] for r in expected])
        self.assertEqual(encoded, json.dumps(expected, ensure_ascii=False, separators=(',', ':')))
        for rows in ([], [''], ['a\0b'], texts + ['201'], ['汉' * 30000]):
            self.assertIsNone(self.native.display(prefix, rows))
        self.assertIsNone(self.native.display('bad"', ['text']))


if __name__ == '__main__':
    unittest.main()
