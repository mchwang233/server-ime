"""Bindings for the optional English/pinyin segmenter and spelling corrections.

SPDX-License-Identifier: GPL-3.0-or-later
"""
import ctypes as C
from functools import lru_cache

from . import english


@lru_cache(maxsize=1)
def _dictionary():
    # english._load assigns ranks in insertion order. Keep display casing here.
    return ("\n".join(english.WORDS).encode("utf-8"),
            tuple(text for _, text in english.WORDS.values()))


def bind(lib, syllables):
    words, display = _dictionary()
    string, integer, output = C.c_char_p, C.c_int, C.POINTER(C.c_int)
    init = lib.sime_english_init_v1
    init.argtypes = [string]
    init.restype = integer
    if not init(words):
        raise OSError("Rust English dictionary initialization failed")
    pieces = lib.sime_english_pieces_v1
    pieces.argtypes = [string, string, integer, output]
    pieces.restype = integer
    corrections = lib.sime_english_corrections_v1
    corrections.argtypes = [string, integer, output]
    corrections.restype = integer

    def english_pieces(raw, most=3):
        if not (raw.isascii() and raw.isalpha() and raw.islower()
                and isinstance(most, int) and 0 <= most <= 128 and len(raw) <= 128):
            return NotImplemented
        ends = (integer * len(raw))()
        count = pieces(raw.encode(), syllables, most, ends)
        if count < 0:
            return NotImplemented
        if count == 0:
            return None
        result, start = [], 0
        for code in ends[:count]:
            piece = raw[start:abs(code)]
            result.append((english.lookup(piece) if code > 0 else piece, code > 0))
            start = abs(code)
        return tuple(result)

    def english_corrections(raw, limit=2):
        if not (raw.isascii() and raw.isalpha() and raw.islower()
                and limit in (1, 2) and len(raw) <= 128):
            return NotImplemented
        ranks = (integer * 2)()
        count = corrections(raw.encode(), english.CORRECTION_RANK, ranks)
        if count < 0:
            return NotImplemented
        return [display[rank] for rank in ranks[:min(count, limit)]]

    return english_pieces, english_corrections
