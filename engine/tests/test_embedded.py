"""Differential checks for mixed English/pinyin segmentation and correction."""
from pathlib import Path
import random
import sys
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
from server_ime_engine import Engine, english
from server_ime_engine.composition import Composer
from server_ime_engine.spelling import SYLLABLES


class EmbeddedTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.engine = Engine()
        cls.addClassCleanup(cls.engine.close)
        cls.rust = getattr(cls.engine._libime, "rust", None)
        if cls.rust is None:
            raise unittest.SkipTest("Rust accelerator unavailable")

    def test_mixed_choices_match_python(self):
        samples = ["woyongdockerbushu", "jiangjsonzhuanhuanchengxml", "github",
                   "zhongguoren", "nigithubhaodocker", "pythondocker",
                   "a" * 64 + "docker", "a" * 65 + "docker", "a" * 128,
                   "ni" * 31 + "docker" + "ni" * 30]
        for text in samples:
            for most in (0, 1, 2, 3):
                self.assertEqual(self.rust.english_pieces(text, most),
                                 Composer.english_pieces(text, most), (text, most))
        rng = random.Random(28734)
        pool = sorted(SYLLABLES) + rng.sample(list(english.WORDS), len(SYLLABLES))
        for _ in range(200):
            text = "".join(rng.choices(pool, k=rng.randint(1, 8)))
            self.assertEqual(self.rust.english_pieces(text), Composer.english_pieces(text), text)

    def test_spellings_match_rank_case_and_duplicates(self):
        samples = ["pyhton", "recieve", "githbu", "gitub", "githhub", "githob",
                   "javascript", "lettter", "docker", "receive", "aaa", "x" * 128]
        rng = random.Random(539)
        for word in rng.sample(list(english.WORDS), 120):
            pos = rng.randrange(len(word))
            samples.append(word[:pos] + "z" + word[pos:])
        for text in samples:
            for limit in (1, 2):
                self.assertEqual(self.rust.english_corrections(text, limit),
                                 english.corrections(text, limit), (text, limit))
        with patch.object(english, "CORRECTION_RANK", 10):
            self.assertEqual(self.rust.english_corrections("recieve"), [])

    def test_unsupported_requests_defer_to_python(self):
        for text in ("", "lüshe", "ni'hao", "Docker", "api2", "ni\0hao", "a" * 129):
            self.assertIs(self.rust.english_pieces(text), NotImplemented)
            self.assertIs(self.rust.english_corrections(text), NotImplemented)
        self.assertIs(self.rust.english_corrections("recieve", 3), NotImplemented)

    def test_composer_fallback_preserves_the_full_list(self):
        with self.engine.create_session() as session:
            for raw in ("pyhton", "recieve", "woyongdockerbushu", "jiangjsonzhuanhuanchengxml"):
                session.reset()
                session.set_composition(raw)
                # Compare the same decoded fragments. Re-decoding via libime
                # can reorder rare, tied single-character candidates.
                with patch.object(self.rust, "english_pieces", return_value=NotImplemented) as pieces, \
                     patch.object(self.rust, "english_corrections", return_value=NotImplemented) as edits:
                    self.assertEqual(session._composer.render(), session._order, raw)
                    pieces.assert_called_once()
                    edits.assert_called_once()


if __name__ == "__main__":
    unittest.main(verbosity=2)
