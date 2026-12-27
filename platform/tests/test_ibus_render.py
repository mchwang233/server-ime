"""Exercise real IBus value objects without starting a bus or a display."""
from types import SimpleNamespace
import unittest
from unittest.mock import Mock

from server_ime.controller import Controller
from server_ime.deterministic import create_session
from server_ime.ibus_adapter import IBus, ServerIME


class RenderTest(unittest.TestCase):
    def setUp(self):
        self.calls = calls = Mock()
        self.adapter = adapter = SimpleNamespace(
            candidate_presentation="custom", settings_command=None,
            get_connection=lambda: None, state_service=calls,
            update_preedit_text_with_mode=calls.preedit,
            update_lookup_table=calls.lookup, hide_lookup_table=calls.hide_lookup,
            update_auxiliary_text=calls.aux, hide_auxiliary_text=calls.hide_aux,
            register_properties=calls.register, update_property=calls.icon)
        adapter.properties = calls.properties
        calls.properties.side_effect = lambda state: ServerIME.properties(adapter, state)
        adapter._render_panel = lambda state: ServerIME._render_panel(adapter, state)
        self.controller = adapter.controller = Controller(
            create_session(), "render", lambda state: ServerIME.render(adapter, state), calls.commit)
        ServerIME.do_enable(adapter)
        ServerIME.do_focus_in(adapter)
        calls.reset_mock()

    def type_ni(self):
        for ch in "ni":
            self.assertTrue(self.controller.key(ord(ch), 0, 0))

    def assert_hidden(self):
        table, visible = self.calls.lookup.call_args.args
        self.assertFalse(visible)
        self.assertEqual(table.get_number_of_candidates(), 0)
        text, visible = self.calls.aux.call_args.args
        self.assertFalse(visible)
        self.assertEqual(text.get_text(), "")
        self.calls.hide_lookup.assert_called_once_with()
        self.calls.hide_aux.assert_called_once_with()

    def test_typing_and_paging_publish_every_snapshot_without_panel_calls(self):
        self.type_ni()
        self.controller.move(1, page=True)
        self.assertEqual([name for name, _, _ in self.calls.mock_calls], ["preedit", "publish"] * 3)
        snapshots = [call.args[0] for call in self.calls.publish.call_args_list]
        self.assertEqual([s["preedit"]["text"] for s in snapshots], ["n", "ni", "ni"])
        self.assertEqual(snapshots[-1], self.controller.snapshot())
        self.assertEqual(len(snapshots[-1]["candidates"]), 7)
        self.assertEqual(snapshots[-1]["page_start"], 5)

    def test_refocus_and_reenable_restore_panel_and_icon(self):
        for lose, gain in ((ServerIME.do_focus_out, ServerIME.do_focus_in),
                           (ServerIME.do_disable, ServerIME.do_enable)):
            self.type_ni()
            lose(self.adapter)
            self.assertFalse(self.calls.publish.call_args.args[0]["candidate_visible"])
            self.assertFalse(self.calls.preedit.call_args.args[2])
            self.calls.reset_mock()
            gain(self.adapter)
            self.assert_hidden()
            self.calls.register.assert_called_once()
            self.assertEqual(self.calls.icon.call_args.args[0].get_symbol().get_text(), "中")
            self.calls.reset_mock()

    def test_privacy_and_mode_switch_update_the_tray(self):
        self.type_ni()
        self.controller.set_content_type(8, 0)
        self.assert_hidden()
        self.assertEqual(self.calls.publish.call_args.args[0]["candidates"], [])
        self.assertEqual(self.calls.preedit.call_args.args[0].get_text(), "")
        mode = self.calls.register.call_args.args[0].get(0)
        self.assertFalse(mode.get_sensitive())
        self.assertEqual(mode.get_label().get_text(), "直接输入")
        self.controller.set_content_type(0, 0)
        self.controller.set_mode("en")
        symbols = [call.args[0].get_symbol().get_text() for call in self.calls.icon.call_args_list]
        self.assertEqual(symbols, ["英", "中", "英"])
        self.assertTrue(self.calls.register.call_args.args[0].get(0).get_sensitive())

    def test_caret_reports_publish_geometry_only(self):
        self.type_ni()
        self.calls.reset_mock()
        ServerIME.do_set_cursor_location(self.adapter, 10, 20, 1, 22)
        self.calls.publish.assert_called_once_with(self.controller.snapshot())
        self.assertEqual(len(self.calls.mock_calls), 1)
        self.controller.move(1)
        self.calls.preedit.assert_called_once()
        self.calls.register.assert_not_called()

    def test_native_lookup_keeps_candidates_until_switch_to_custom(self):
        self.adapter.candidate_presentation = "native"
        self.type_ni()
        self.controller.move(1)
        self.assertEqual(self.calls.lookup.call_count, 3)
        table, visible = self.calls.lookup.call_args.args
        self.assertTrue(visible)
        self.assertEqual(table.get_orientation(), IBus.Orientation.VERTICAL)
        self.assertEqual(table.get_cursor_pos(), 1)
        self.assertEqual(table.get_candidate(0).get_text(), "你")
        self.assertEqual(table.get_label(0).get_text(), "1")
        self.assertTrue(self.calls.aux.call_args.args[1])
        self.calls.hide_lookup.assert_not_called()
        self.calls.reset_mock()
        self.adapter.candidate_presentation = "custom"
        self.controller.move(1)
        self.controller.move(1)
        self.assert_hidden()
        self.calls.lookup.assert_called_once()
        self.assertEqual(self.calls.publish.call_args.args[0], self.controller.snapshot())


if __name__ == "__main__":
    unittest.main()
