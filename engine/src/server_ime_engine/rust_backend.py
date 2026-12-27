"""Optional native candidate batching, pinyin segmentation and key routing.

SPDX-License-Identifier: GPL-3.0-or-later
"""
import ctypes as C
import logging
import os
from pathlib import Path

from . import embedded
from .spelling import SYLLABLES

NATIVE = Path(__file__).resolve().parents[2] / "native"
LIBRARY = "libsime_candidates.so"
TABLE = "\n".join(sorted(SYLLABLES)).encode("ascii")
BUFFER_SIZE = 64 * 1024


def load(libime):
    """Use the packaged library, or a Cargo release build in a source checkout."""
    mode = os.environ.get("SERVER_IME_RUST", "auto")
    if mode == "0":
        return None
    path = NATIVE / LIBRARY
    if not path.is_file():
        path = NATIVE / "rust/target/release" / LIBRARY
    if mode != "1" and not path.is_file():
        return None
    try:
        return RustBackend(path, libime)
    except (OSError, AttributeError) as exc:
        if mode == "1":
            raise OSError(f"Rust candidate library unavailable: {exc}") from exc
        logging.getLogger("server_ime.engine").warning(
            "Rust candidate library unavailable, using Python (%s)", type(exc).__name__)
        return None


class CandidateBatch(list):
    """Decoder triples with the stable order for unmodified end positions.

    Keep the raw first row for the incomplete-prefix check. Strict spelling
    and rewritten input can still filter the original rows in a different order.
    """
    __slots__ = ("ends", "ranked")

    def __init__(self, fields, ends, ranked):
        super().__init__(zip(fields, ends, fields))
        self.ends, self.ranked = ends, ranked


class RustBackend:
    def __init__(self, path, libime):
        self.lib = C.CDLL(str(path))
        ptr, integer = C.c_void_p, C.c_int
        self.lib.sime_candidates_v2.argtypes = [
            ptr, integer, integer, ptr, ptr, ptr, ptr, C.c_size_t]
        self.lib.sime_candidates_v2.restype = C.c_ssize_t
        size = C.c_size_t
        self.lib.sime_display_v1.argtypes = [C.c_char_p, size, C.c_char_p, size, size, ptr, size]
        self.lib.sime_display_v1.restype = C.c_ssize_t
        self.lib.sime_boundaries.argtypes = [C.c_char_p, C.c_char_p, C.POINTER(integer)]
        self.lib.sime_boundaries.restype = integer
        self.lib.sime_rank_v1.argtypes = [C.c_char_p, C.c_size_t, C.c_char_p,
                                          C.c_size_t, C.c_size_t, ptr]
        self.lib.sime_rank_v1.restype = integer
        u32, flag = C.c_uint32, C.c_bool
        self.route_key = self.lib.sime_route_key_v2
        self.route_key.argtypes = [u32, flag, u32, flag, flag, u32, u32, u32]
        self.route_key.restype = C.c_int32
        self.english_pieces, self.english_corrections = embedded.bind(self.lib, TABLE)
        # Pass this exact model's C functions, never Python callbacks or a
        # second copy of libime. The caller owns the context and NATIVE_LOCK.
        self.readers = (libime.sime_text, libime.sime_end, libime.sime_pinyin)

    def candidates(self, context, count, input_len):
        """Return None on overflow so the caller can reread the same context."""
        buf = C.create_string_buffer(BUFFER_SIZE)
        used = self.lib.sime_candidates_v2(context, count, input_len, *self.readers, buf, len(buf))
        if used < 0:
            return None
        valid, ranked = buf[:2]
        if not valid:
            return []
        # Two byte columns followed by UTF-8 pairs. No per-row decimal
        # conversions or second trip through the FFI to rank the model rows.
        ends = buf[2:2 + valid]
        indices = buf[2 + count:2 + count + ranked]
        fields = iter(buf[2 + 2 * count:used - 1].decode().split("\0"))
        return CandidateBatch(fields, ends, indices)

    def boundaries(self, raw):
        result = (C.c_int * 6)()
        if not self.lib.sime_boundaries(raw.encode(), TABLE, result):
            return None
        return (bool(result[0]), bool(result[1]),
                [i for i in result[2:4] if i], [i for i in result[4:] if i])

    def display(self, prefix, texts):
        """One checked pass produces the port IDs and the matching v1 JSON.

        The engine owns these texts. Empty or oversized input, embedded NULs
        and a full output buffer all fall back to the ordinary port path.
        """
        if not texts:
            return None
        key = prefix.encode()
        data = "\0".join(texts).encode()
        buf = C.create_string_buffer(BUFFER_SIZE)
        used = self.lib.sime_display_v1(key, len(key), data, len(data), len(texts), buf, len(buf))
        if not 0 < used <= len(buf):
            return None
        fields = buf[:used].split(b"\0", len(texts))
        if len(fields) != len(texts) + 1:
            return None
        encoded = fields.pop().decode()
        return map(bytes.decode, fields), encoded

    def rank(self, texts, tags, page_size=0):
        """Stable source indices, or None to use the scalar ranking rules.

        Model rows carry raw end positions. Composed rows carry a consumption
        tag and include the literal as the final item, to be placed on paging.
        """
        if not tags:
            return b""
        data = "\0".join(texts).encode()
        indices = C.create_string_buffer(len(tags))
        count = self.lib.sime_rank_v1(data, len(data), tags, len(tags), page_size, indices)
        return None if count < 0 else indices[:count]
