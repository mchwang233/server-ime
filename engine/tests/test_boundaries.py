"""Compare mixed-input boundaries with the original Python syllable parser."""
from pathlib import Path
import random
import sys
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
from server_ime_engine import Engine
from server_ime_engine.composition import Composer
from server_ime_engine.spelling import SYLLABLES, split


def reference(raw):
    shape = Composer.pinyin_shape(raw)
    if shape == 'complete':
        return True, False, [], []
    left = [i for i in range(len(raw)-2, 3, -1) if split(raw[:i]) is not None]
    right = [i for i in range(2, len(raw)-3) if split(raw[i:]) is not None]
    return False, shape == 'typing', left[:2], right[:2]


class BoundaryTests(unittest.TestCase):
    def test_rust_matches_split(self):
        with Engine() as engine:
            rust = getattr(engine._libime, 'rust', None)
            if rust is None:
                self.skipTest("Rust accelerator unavailable")
            cases = ["", "zh", "wansh", "ni'hao'zh", "ni'haozh", "'xi'an'", "xi''an",
                     "niaavv", "vvniaa", "nihaovvshijie", "ni'hao'vvshi'jie", "ni" * 63 + "zh"]
            rng = random.Random(174)
            parts = sorted(SYLLABLES) + ["'", "vv", "zh", "docker"] * 30
            cases += [''.join(rng.choices(parts, k=8)) for _ in range(250)]
            for raw in cases:
                result = rust.boundaries(raw)
                self.assertEqual(reference(raw), result, raw)
                self.assertEqual(Composer.pinyin_shape(raw), Composer.pinyin_shape(raw, result), raw)

    def test_render_matches_python_fallback(self):
        with Engine() as engine, engine.create_session() as session:
            if engine._libime is None:
                self.skipTest("libime unavailable")

            def rows(raw):
                session.reset()
                session.set_composition(raw)
                return [{k: v for k, v in c.items() if k != 'id'} for c in session.candidate_list()]

            for raw in ("women", "went", "nihaozh", "ni'haovvshijie", "woyongdockerbushu",
                        "lüshe", "nühaovv", "nü'hao", "nihaoAPI2shijie"):
                actual = rows(raw)
                with patch.object(engine._libime, 'rust', None, create=True):
                    self.assertEqual(rows(raw), actual, raw)


if __name__ == "__main__":
    unittest.main(verbosity=2)
