// SPDX-License-Identifier: GPL-3.0-or-later
//! Stable ordering for libime and composed candidates. Only row positions
//! cross back to Python. Text, readings and selection data remain together.
use std::collections::HashSet;
use std::ffi::c_int;

pub(crate) const MAX_ROWS: usize = 200;

fn rank(texts: &[u8], tags: &[u8], page_size: usize, out: &mut [u8]) -> Option<usize> {
    // Candidate strings cannot contain NUL. Reject malformed input rather
    // than misaligning the text, its consumption tag and the selection.
    let words: Vec<_> = texts.split(|&byte| byte == 0).collect();
    if words.len() != tags.len() || words.iter().any(|s| s.is_empty()) {
        return None;
    }
    Some(order(&words, tags, page_size, out))
}

// Both the native batch and the mixed list use the same ordering rules.
// The caller supplies one tag and one output byte per word.
pub(crate) fn order(words: &[&[u8]], tags: &[u8], page_size: usize, out: &mut [u8]) -> usize {
    let mut seen = HashSet::with_capacity(words.len());
    let mut used = 0;
    for position in 0..words.len() {
        // Composed input arrives with the literal at the back. Insert it
        // after the first page *before* removing duplicates, just as in render.
        let i = if page_size == 0 || position < page_size {
            position
        } else if position == page_size {
            words.len() - 1
        } else {
            position - 1
        };
        let word = words[i];
        // A model row containing ASCII still contains undecoded input.
        // Composed rows, in contrast, may include addresses and English.
        if page_size == 0 && word.iter().any(u8::is_ascii) {
            continue;
        }
        if seen.insert((word, tags[i])) {
            out[used] = i as u8;
            used += 1;
            if used == MAX_ROWS {
                break;
            }
        }
    }
    used
}

/// Returns the number of ordered indices or -1 for scalar fallback.
/// Page size 0 filters model results by (text, raw end). Sizes 1..9 merge
/// composition rows by (text, consumption) including the final literal.
///
/// # Safety
/// Text is a buffer of `len` bytes with NUL separators, without a trailing
/// separator. Tags and writable indices have `count` bytes each. The output
/// must not alias either input. No pointers or candidate data are retained.
#[no_mangle]
pub unsafe extern "C" fn sime_rank_v1(
    text: *const u8,
    len: usize,
    tags: *const u8,
    count: usize,
    page_size: usize,
    indices: *mut u8,
) -> c_int {
    if text.is_null()
        || tags.is_null()
        || indices.is_null()
        || !(1..=256).contains(&count)
        || page_size > 9
        || len > isize::MAX as usize
    {
        return -1;
    }
    let text = unsafe { std::slice::from_raw_parts(text, len) };
    let tags = unsafe { std::slice::from_raw_parts(tags, count) };
    let indices = unsafe { std::slice::from_raw_parts_mut(indices, count) };
    rank(text, tags, page_size, indices).map_or(-1, |n| n as c_int)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_order_distinguishes_coverage_and_drops_unparsed_letters() {
        let mut result = [0; 5];
        assert_eq!(
            rank(
                "你\0你x\0你\0你\0abc".as_bytes(),
                &[2, 3, 2, 3, 3],
                0,
                &mut result
            ),
            Some(2)
        );
        assert_eq!(&result[..2], &[0, 3]);
    }

    #[test]
    fn raw_insertion_precedes_deduplication() {
        let mut result = [0; 5];
        assert_eq!(
            rank(b"a\0a\0a\0b\0b", &[0, 0, 255, 255, 255], 2, &mut result),
            Some(3)
        );
        assert_eq!(&result[..3], &[0, 4, 2]);
        assert_eq!(rank(b"a\0b", &[1], 0, &mut result), None);
    }
}
