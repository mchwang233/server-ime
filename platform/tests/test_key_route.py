"""Product key decisions, with and without the optional Rust library."""
import itertools
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / p) for p in ("platform", "interface/src", "engine/src")]
from ime_interface import config
from server_ime.controller import CONTROL, DOWN, KP_ENTER, PAGE_DOWN, PAGE_UP, RELEASE, RETURN, SHIFT, UP
from server_ime.deterministic import create_session
from server_ime.port import Candidate, Conversion
from server_ime.product_controller import KP_0, KP_DECIMAL, ProductController, route_key


class KeyTests(unittest.TestCase):
    def setUp(self):
        self.settings = config.defaults()
        self.commits = []
        self.route = Mock(wraps=route_key)
        session = create_session()
        session.route_key = self.route
        self.ctrl = ProductController(session, "test", lambda state: None, self.commits.append,
                                      settings=self.settings)
        self.ctrl.enable()
        self.ctrl.focus_in()
        self.addCleanup(self.ctrl.close)

    def key(self, value, state=0):
        return self.ctrl.key(ord(value) if isinstance(value, str) else value, 0, state)

    def test_private_release_and_shortcuts_bypass_router(self):
        self.assertFalse(self.key("n", RELEASE))
        self.assertTrue(self.key(" ", CONTROL))
        self.assertFalse(self.key("n"))
        self.assertTrue(self.key(" ", CONTROL))
        self.ctrl.set_content_type(8, 0)
        self.assertFalse(self.key("n"))
        self.ctrl.set_content_type(0, 0)
        self.ctrl.focus_out()
        self.assertFalse(self.key("n"))
        self.route.assert_not_called()

    def test_digits_use_current_page_and_ignore_locks(self):
        for key in ("n", "i", PAGE_DOWN, "2"):
            self.assertTrue(self.key(key, 2 | 16))
        self.assertEqual(["妮"], self.commits)
        for key in ("n", "i", PAGE_DOWN, "3"):
            self.assertTrue(self.key(key))
        self.assertEqual("ni3", self.ctrl.composition)

    def test_numeric_literals(self):
        for digit, state in ((KP_0 + 1, 0), ("1", SHIFT), (KP_DECIMAL, 0)):
            self.ctrl.reset()
            for ch in "ni":
                self.key(ch)
            self.key(digit, state)
            self.assertEqual("ni." if digit == KP_DECIMAL else "ni1", self.ctrl.composition)
        for candidate, literal in (("v", False), ("五", True)):
            self.ctrl.reset()
            self.key("v")
            self.ctrl.conversion = Conversion("v", 1, (Candidate("v1", candidate),), literal)
            self.assertTrue(self.key("1"))
            self.assertEqual("v1", self.ctrl.composition)
        self.assertFalse(self.commits)

    def test_reconfigure_return(self):
        self.settings["shortcuts"]["commit_raw"] = "KP_Enter"
        self.ctrl.configure_platform(self.settings, 2)
        for key, state, expected in ((RETURN, 0, False), (KP_ENTER, SHIFT, False), (KP_ENTER, 0, True)):
            self.key("n")
            self.assertEqual(expected, self.key(key, state))
            self.assertEqual("", self.ctrl.composition)
        self.assertEqual(["n"], self.commits)


class RustTests(unittest.TestCase):
    def test_native_matches_fallback(self):
        from server_ime_engine.platform_adapter import PlatformSession
        session = PlatformSession()
        self.addCleanup(session.close)
        native = session.route_key
        if native is None:
            self.skipTest("Rust key routing unavailable")
        keys = [*range(32, 128), *range(KP_0, KP_0 + 10), KP_DECIMAL, KP_ENTER, RETURN, PAGE_DOWN]
        for args in itertools.product(keys, (False, True), (RETURN, KP_ENTER), (False, True), (False, True)):
            self.assertEqual(route_key(*args, 0, 5, 7), native(*args, 0, 5, 7), args)
        moves = [*range(49, 58), UP, DOWN, PAGE_UP, PAGE_DOWN]
        for key, size, count in itertools.product(moves, range(1, 10), (0, 1, 7, 10, 199, 200)):
            for selected in (0, count // 2, max(0, count - 1)):
                args = (key, False, RETURN, True, False, selected, size, count)
                self.assertEqual(route_key(*args), native(*args), args)


if __name__ == "__main__":
    unittest.main()
