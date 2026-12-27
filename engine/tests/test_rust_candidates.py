"""Rust and scalar candidate readers must preserve text, coverage and reading."""
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
from server_ime_engine import Engine, rust_backend
from server_ime_engine.libime_backend import INNER, MAX_CANDIDATES


class LoaderTests(unittest.TestCase):
    def test_missing_or_incompatible_library(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(rust_backend, "NATIVE", Path(tmp)):
            with patch.dict(os.environ, SERVER_IME_RUST="auto"):
                self.assertIsNone(rust_backend.load(None))
                (Path(tmp) / rust_backend.LIBRARY).write_bytes(b"invalid")
                with self.assertLogs("server_ime.engine", level="WARNING"):
                    self.assertIsNone(rust_backend.load(None))
            with patch.dict(os.environ, SERVER_IME_RUST="0"):
                self.assertIsNone(rust_backend.load(None))
            with patch.dict(os.environ, SERVER_IME_RUST="1"):
                with self.assertRaisesRegex(OSError, "Rust candidate library"):
                    rust_backend.load(None)


class BatchTests(unittest.TestCase):
    def setUp(self):
        engine = Engine()
        self.engine = engine
        self.addCleanup(engine.close)
        self.model = engine._libime
        if self.model is None or self.model.rust is None:
            self.skipTest("Rust accelerator unavailable")
        self.context = self.model.context()
        self.addCleanup(self.model.free, self.context)

    def test_all_rows_match_including_edits_and_delimiters(self):
        model = self.model
        for raw in ("n", "ni", "nihao", "nihaoshijie", "nihaovv", "nihao", "xi'an",
                    "a''b", "zhongguo", "zhei", "shurufa", "woyongdockerbushu"):
            with self.subTest(raw=raw):
                with patch.object(model, "rust", None):
                    expected = model.decode(self.context, raw, INNER)
                if raw == "n":
                    self.assertEqual(len(expected), MAX_CANDIDATES)
                # The native function pointers are already bound. A call to
                # the scalar Python readers here would hide a broken fast path.
                with patch.object(model.lib, "sime_text", side_effect=AssertionError("scalar read")):
                    result = model.decode(self.context, raw, INNER)
                    self.assertEqual(result, expected)
                    if result:
                        self.assertEqual(result.ends, bytes(row[1] for row in expected))
                        self.assertEqual(result.ranked, model.rust.rank(
                            (row[0] for row in expected), result.ends))

    def test_plain_input_does_not_send_words_back_for_model_ranking(self):
        with self.engine.create_session() as session, \
                patch.object(self.model.rust, "rank", wraps=self.model.rust.rank) as rank:
            session.set_input("nihao")
            self.assertTrue(session.total)
            rank.assert_not_called()
            # The composed list includes extra choices and needs its own pass.
            session.set_composition("nihao")
            self.assertEqual(rank.call_count, 1)
            self.assertEqual(rank.call_args.args[2], session.config.page_size)

    def test_strict_and_mapped_input_do_not_reuse_unfiltered_order(self):
        with self.engine.create_session() as session, \
                patch.object(self.model.rust, "rank", wraps=self.model.rust.rank) as rank:
            session.set_input("liou")
            self.assertTrue(rank.called)
            self.assertTrue(all(row["end"] <= 4 for row in session._order))
            session.configure({"incomplete": False})
            rank.reset_mock()
            session.set_input("nihao")
            self.assertTrue(rank.called)

    def test_overflow_rereads_without_decoding_twice(self):
        model = self.model
        with patch.object(model, "rust", None):
            expected = model.decode(self.context, "nihao", INNER)
        self.assertTrue(expected)
        with patch.object(rust_backend, "BUFFER_SIZE", 2), \
             patch.object(model.lib, "sime_decode", wraps=model.lib.sime_decode) as decode:
            self.assertEqual(model.decode(self.context, "nihao", INNER), expected)
            decode.assert_called_once()


if __name__ == "__main__":
    unittest.main(verbosity=2)
