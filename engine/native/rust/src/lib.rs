// SPDX-License-Identifier: GPL-3.0-or-later
//! Batch the existing libime C ABI. All input/output storage belongs to the
//! caller. No candidate or user text is retained between calls.
mod boundaries;
mod display;
mod embedded;
mod keys;
mod ranking;

use std::ffi::{c_char, c_int, c_void, CStr};
use std::io::Write;

type ReadString = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;
type ReadEnd = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

/// Write a fixed header followed by NUL-terminated UTF-8 (text, reading)
/// pairs. The header has two u8 lengths (valid, ranked), then `count` raw
/// end bytes and `count` ranked indices. Only the first valid/ranked bytes
/// of those two columns are defined. Return total bytes or -1 for fallback.
///
/// # Safety
/// The caller holds the engine lock and supplies a live context with at least
/// `count` candidates and its own libime's sime_text, sime_end and sime_pinyin.
/// Each string must be NUL-terminated and valid until the next context call.
/// `out` points to `capacity` initialized, writable bytes disjoint from the context.
#[no_mangle]
pub unsafe extern "C" fn sime_candidates_v2(
    ctx: *mut c_void,
    count: c_int,
    input_len: c_int,
    text: ReadString,
    end: ReadEnd,
    reading: ReadString,
    out: *mut u8,
    capacity: usize,
) -> isize {
    if ctx.is_null()
        || out.is_null()
        || !(0..=ranking::MAX_ROWS as c_int).contains(&count)
        || !(0..=255).contains(&input_len)
        || capacity > isize::MAX as usize
    {
        return -1;
    }
    let header = 2 + 2 * count as usize;
    if capacity < header {
        return -1;
    }
    let buffer = unsafe { std::slice::from_raw_parts_mut(out, capacity) };
    let (meta, mut dst) = buffer.split_at_mut(header);
    let (ends, indices) = meta[2..].split_at_mut(count as usize);
    let mut words: [&[u8]; ranking::MAX_ROWS] = [&[]; ranking::MAX_ROWS];
    let mut n = 0;
    for index in 0..count {
        let stop = unsafe { end(ctx, index) };
        if stop <= 0 || stop > input_len {
            continue;
        }
        let word = unsafe { text(ctx, index) };
        if word.is_null() {
            return -1;
        }
        let word = unsafe { CStr::from_ptr(word) }.to_bytes_with_nul();
        if word.len() == 1 {
            continue;
        }
        // sime_pinyin reuses sime_text's scratch string. Borrow only the
        // copy in our output buffer for filtering, never the C++ pointer.
        if word.len() > dst.len() {
            return -1;
        }
        let (copied, tail) = dst.split_at_mut(word.len());
        copied.copy_from_slice(word);
        words[n] = &copied[..copied.len() - 1];
        ends[n] = stop as u8;
        n += 1;
        dst = tail;
        let py = unsafe { reading(ctx, index) };
        if py.is_null()
            || dst
                .write_all(unsafe { CStr::from_ptr(py) }.to_bytes_with_nul())
                .is_err()
        {
            return -1;
        }
    }
    let ranked = ranking::order(&words[..n], &ends[..n], 0, indices);
    meta[0] = n as u8;
    meta[1] = ranked as u8;
    (capacity - dst.len()) as isize
}

#[cfg(test)]
mod tests {
    use super::*;

    // Match the C++ ABI: both string readers reuse the same scratch buffer.
    unsafe extern "C" fn string(ctx: *mut c_void, index: c_int) -> *const c_char {
        let value = ["你", "你", "你", "你x", "", "𠀀", "x", "skip"][index as usize];
        let scratch = unsafe { &mut *ctx.cast::<[u8; 16]>() };
        scratch[..value.len()].copy_from_slice(value.as_bytes());
        scratch[value.len()] = 0;
        scratch.as_ptr().cast()
    }

    unsafe extern "C" fn reading(ctx: *mut c_void, _: c_int) -> *const c_char {
        let scratch = unsafe { &mut *ctx.cast::<[u8; 16]>() };
        scratch[..3].copy_from_slice(b"ni\0");
        scratch.as_ptr().cast()
    }

    unsafe extern "C" fn end(_: *mut c_void, index: c_int) -> c_int {
        [1, 1, 2, 2, 2, 128, 1, 129][index as usize]
    }

    fn batch(out: &mut [u8]) -> isize {
        let mut scratch = [0u8; 16];
        unsafe {
            sime_candidates_v2(
                scratch.as_mut_ptr().cast(),
                8,
                128,
                string,
                end,
                reading,
                out.as_mut_ptr(),
                out.len(),
            )
        }
    }

    #[test]
    fn batch_preserves_raw_rows_and_returns_ranked_indices() {
        let mut out = [0u8; 128];
        let len = batch(&mut out) as usize;
        assert_eq!(out[..8], [6, 3, 1, 1, 2, 2, 128, 1]);
        assert_eq!(out[10..13], [0, 2, 4]);
        assert_eq!(
            &out[18..len],
            "你\0ni\0你\0ni\0你\0ni\0你x\0ni\0𠀀\0ni\0x\0ni\0".as_bytes()
        );
    }

    #[test]
    fn incomplete_header_text_or_reading_requests_fallback() {
        let mut out = [0u8; 128];
        let len = batch(&mut out) as usize;
        for limit in 0..len {
            out.fill(0xaa);
            assert_eq!(batch(&mut out[..limit]), -1);
            assert!(out[limit..].iter().all(|byte| *byte == 0xaa));
        }
        assert_eq!(batch(&mut out[..len]), len as isize);
    }
}
