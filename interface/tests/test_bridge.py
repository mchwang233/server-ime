"""Candidate actions use the displayed revision and never retry stale choices."""
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock, call

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
from ime_interface.bridge import Client


class BridgeTests(unittest.TestCase):
    def setUp(self):
        self.snapshot = {"context_id": "a", "revision": 3}
        self.fresh = {"context_id": "a", "revision": 4}
        self.transport = Mock()
        self.transport.get_state.return_value = self.fresh
        self.client = Client(self.transport, selection_via_signal=True)

    def test_default_select_still_returns_new_snapshot(self):
        self.transport.select_candidate.return_value = True
        client = Client(self.transport)
        self.assertEqual(client.act(self.snapshot, "select", "id2"), (True, self.fresh))
        self.transport.get_state.assert_called_once_with("a")

    def test_successful_panel_select_skips_get_state(self):
        self.transport.select_candidate.return_value = True
        self.assertEqual(self.client.act(self.snapshot, "select", "id2"), (True, None))
        self.assertEqual(self.transport.mock_calls, [call.select_candidate(self.snapshot, "id2")])

    def test_stale_select_rereads_without_retry(self):
        self.transport.select_candidate.return_value = False
        self.assertEqual(self.client.act(self.snapshot, "select", "id2"), (False, self.fresh))
        self.assertEqual(self.transport.mock_calls, [
            call.select_candidate(self.snapshot, "id2"), call.get_state("a")])

    def test_paging_and_mode_always_return_new_snapshot(self):
        for kind, method, value in (("page", "page", -1), ("mode", "set_mode", "en")):
            for accepted in (True, False):
                with self.subTest(kind=kind, accepted=accepted):
                    self.transport.reset_mock()
                    getattr(self.transport, method).return_value = accepted
                    self.assertEqual(self.client.act(self.snapshot, kind, value),
                                     (accepted, self.fresh))
                    self.assertEqual(self.transport.mock_calls, [
                        getattr(call, method)(self.snapshot, value), call.get_state("a")])

    def test_no_snapshot_sends_no_action(self):
        self.assertEqual(self.client.act(None, "select", "id2"), (False, None))
        self.assertEqual(self.transport.mock_calls, [])


if __name__ == "__main__":
    unittest.main(verbosity=2)
