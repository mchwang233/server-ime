"""GTK candidate updates with synthetic snapshots. No IBus service required."""
import os
from pathlib import Path
import sys
import time
import unittest
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / name) for name in ("interface/src", "integration/src")]


def state(revision=1, count=5, **kwargs):
    candidates = [dict(id=f"{revision}:{i}", index=i, text=f"选词{i}", annotation="")
                  for i in range(count)]
    result = dict(context_id="a", focused=True, enabled=True, mode="zh", revision=revision,
                  preedit=dict(text="xuanci", cursor=6, visible=True), candidates=candidates,
                  candidate_visible=True, selected_index=0, page_start=0, page_size=5,
                  cursor_rect=dict(x=10, y=10, width=1, height=16), error="")
    result.update(kwargs)
    return result


@unittest.skipUnless(os.environ.get("DISPLAY"), "GTK display unavailable")
class PanelTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        global Gtk, Gdk, GLib, ProductPanel, config
        import gi
        gi.require_version("Gtk", "3.0")
        from gi.repository import Gtk, Gdk, GLib
        if not Gtk.init_check()[0]:
            raise unittest.SkipTest("GTK display unavailable")
        from ime_interface import config
        from server_ime_product.panel import ProductPanel

    def setUp(self):
        self.client = Mock()
        self.client.act.return_value = True, None
        self.settings = config.defaults()
        self.panel = ProductPanel(dict(settings=self.settings, revision=1), self.client)

    def tearDown(self):
        GLib.idle_add(self.panel.window.destroy)
        Gtk.main()

    def wait_for(self, ready):
        until = time.monotonic() + 2
        while time.monotonic() < until:
            while Gtk.events_pending():
                Gtk.main_iteration_do(False)
            if ready():
                return
            time.sleep(0.005)
        self.fail("GTK layout did not settle")

    def click(self, button):
        event = Gdk.Event.new(Gdk.EventType.BUTTON_PRESS)
        event.button.button = 1
        button.emit("button-press-event", event)

    def test_reuse_replaces_id_annotation_and_selection(self):
        p = self.panel
        first = state()
        first["candidates"][1]["annotation"] = "拼音"
        p.render(first)
        widget = p.rows[1]["widget"]
        self.assertTrue(p.rows[1]["note_widget"].get_visible())
        second = state(2, 7, page_start=5, selected_index=6)
        p.render(second)
        self.assertIs(widget, p.rows[1]["widget"])
        self.assertFalse(p.rows[1]["note_widget"].get_visible())
        self.assertEqual(p.rows[1]["text_widget"].get_text(), "选词6")
        self.assertTrue(widget.get_style_context().has_class("ime-row-selected"))
        self.assertFalse(p.rows[0]["selected"])
        self.assertEqual(len(p.rows_box.get_children()), 2)
        self.click(widget)
        self.client.act.assert_called_once_with(second, "select", "2:6")
        p.render(state(3, 5, direct_input=True, candidates=[], candidate_visible=False))
        self.assertEqual(p.rows_box.get_children(), [])
        self.assertFalse(p.window.get_visible())
        self.click(widget)
        self.client.act.assert_called_once()

    def test_caret_update_moves_only_and_click_uses_new_revision(self):
        p = self.panel
        first = state()
        second = dict(first, revision=2, cursor_rect=dict(first["cursor_rect"], x=100))
        with patch.object(p, "_fit_to_screen", wraps=p._fit_to_screen) as fit, \
                patch.object(p, "place", wraps=p.place) as place, \
                patch.object(p, "row_geometry") as rows, patch.object(p, "metrics") as metrics, \
                patch.object(config, "defaults") as read, \
                patch.dict(os.environ, SERVER_IME_UI_EVENTS="0"):
            p.render(first)
            self.wait_for(lambda: p._settled_serial == 1)
            place.reset_mock()
            p.render(second)
            place.assert_called_once()
            fit.assert_called_once()
            rows.assert_not_called()
            metrics.assert_not_called()
            read.assert_not_called()
        self.click(p.rows[0]["widget"])
        self.client.act.assert_called_once_with(second, "select", "1:0")

    def test_new_context_rejects_old_click_even_for_identical_text(self):
        p = self.panel
        p.render(state())
        widget = p.rows[0]["widget"]
        other = state(2, context_id="b")
        p.render(other)
        p.render(state(3, focused=False))
        self.click(widget)
        self.client.act.assert_not_called()
        self.click(p.rows[0]["widget"])
        self.client.act.assert_called_once_with(other, "select", "2:0")
        p.render(dict(other, focused=False))
        self.assertFalse(p.window.get_visible())
        self.assertFalse(p.rows)
        self.assertEqual(p.pinyin.get_text(), "")

    def test_narrow_page_reveals_highlight_and_shrinks(self):
        p = self.panel
        p._width_limit = lambda: 360
        p.set_options(dict(font_scale=3.0, max_visible=3))
        first = state(1, 10, page_size=9)
        p.render(first)
        self.wait_for(lambda: p._settled_serial == 1)
        span = p.metrics()["scroll"]["upper"]
        p.render(dict(first, revision=2, selected_index=8))
        p._after_layout()
        self.assertEqual(p.metrics()["scroll"]["value"], 0)
        self.wait_for(lambda: p._settled_serial == 2 and p._row_in_view(p.rows[-1]))
        self.assertGreater(p.metrics()["scroll"]["value"], 0)
        p.render(dict(first, revision=3, page_start=9, selected_index=9))
        self.wait_for(lambda: p._settled_serial == 3 and p.metrics()["scroll"]["upper"] < span)
        self.assertEqual([row["index"] for row in p.rows], [9])
        self.assertTrue(p._row_in_view(p.rows[0]))

    def test_live_settings_update(self):
        p = self.panel
        p.render(state())
        self.wait_for(lambda: p._settled_serial == 1)
        widget = p.rows[0]["widget"]
        height = widget.get_allocated_height()
        self.settings["panel"].update(show_hints=True, font_scale=1.5)
        self.settings["shortcuts"]["commit_raw"] = "KP_Enter"
        p.update_settings(dict(settings=self.settings, revision=2))
        self.wait_for(lambda: widget.get_allocated_height() > height)
        self.assertIs(widget, p.rows[0]["widget"])
        self.assertIn("小键盘回车", p.hints.get_text())
        self.assertTrue(p.hints.get_visible())
        self.settings["panel"]["layout"] = "vertical"
        p.update_settings(dict(settings=self.settings, revision=3))
        self.assertEqual(p.rows_box.get_orientation(), Gtk.Orientation.VERTICAL)
        self.assertFalse(p.rows[0]["widget"].get_style_context().has_class("ime-cell"))
        p.render(state(2, literal_digits=True))
        self.assertIn("数字输入", p.hints.get_text())


if __name__ == "__main__":
    unittest.main(verbosity=2)
