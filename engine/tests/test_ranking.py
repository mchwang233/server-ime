"""Model coverage, literal placement and stable candidate order."""
from pathlib import Path
import random
import sys
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
from server_ime_engine import Engine


class RankingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.engine = Engine()
        cls.addClassCleanup(cls.engine.close)
        cls.model = cls.engine._libime
        cls.rust = getattr(cls.model, 'rust', None)
        if not cls.rust:
            raise unittest.SkipTest("Rust accelerator unavailable")

    def test_consumption_and_first_occurrence(self):
        rng = random.Random(619)
        pool = ["你好", "我", "你好vv", "𠀀", "github", "p'inyin", "用户短语", "。", "你\t好"]
        for count in (1, 2, 8, 19, 128, 200, 224, 256):
            texts = rng.choices(pool, k=count)
            tags = bytes(rng.choices([0, 1, 2, 128, 255], k=count))
            for size in range(10):
                order = list(range(count))
                if size:
                    order.insert(size, order.pop())
                first = {}
                for i in order:
                    if not size and any(c.isascii() for c in texts[i]):
                        continue
                    first.setdefault((texts[i], tags[i]), i)
                self.assertEqual(self.rust.rank(texts, tags, size), bytes(first.values()), (size, count))

    def test_limits_and_bad_input(self):
        self.assertEqual(self.rust.rank(["词" + chr(0x4e00 + i) for i in range(256)], bytes(256)),
                         bytes(range(200)))
        self.assertIsNone(self.rust.rank(["a\0b"], b"\x01", 1))
        self.assertIsNone(self.rust.rank([""], b"\x01", 1))
        self.assertIsNone(self.rust.rank(["我"] * 257, bytes(257)))
        self.assertEqual(self.rust.rank([], b""), b"")

    def test_strict_match_precedes_dedup_and_apostrophes(self):
        # A wrong syllable count must not hide a later valid reading.
        rows = [("你好", 5, "ni"), ("你好", 5, "ni'hao"), ("你", 2, "ni"),
                ("你好", 2, "ni"), ("你", 2, "ni"), ("你x", 5, "ni'hao")]
        with self.engine.create_session(config={'incomplete': False}) as session, \
                patch.object(self.model, 'decode', return_value=rows):
            session.set_input("nihao'")
            self.assertEqual([(r['text'], r['end'], r['candidate_kind']) for r in session._order],
                             [("你好", 5, "sentence"), ("你", 2, "phrase"), ("你好", 2, "phrase")])
            self.assertEqual(session.parsed, 6)

    def test_fallback_keeps_selection_metadata(self):
        with self.engine.create_session() as session:
            for raw in ("ni", "xi'an", "nihaoV2.7", "docker", "中文 nihao", "v2.0"):
                session.set_composition(raw)
                with patch.object(self.rust, 'rank', return_value=None):
                    self.assertEqual(session._composer.render(), session._order, raw)


if __name__ == "__main__":
    unittest.main()
