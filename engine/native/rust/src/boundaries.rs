// SPDX-License-Identifier: GPL-3.0-or-later
//! Reachable syllable boundaries for a mixed-input fragment.
use std::collections::HashSet;
use std::ffi::{c_char, c_int, CStr};
use std::sync::OnceLock;

pub(crate) const MAX_INPUT: usize = 128; // core.MAX_INPUT
pub(crate) const MAX_SYLLABLE: usize = 6; // spelling.split

pub(crate) struct Syllables {
    pub(crate) words: HashSet<Vec<u8>>,
    partial: HashSet<Vec<u8>>,
}

impl Syllables {
    fn new(lines: &[u8]) -> Self {
        let mut words = HashSet::new();
        let mut partial = HashSet::new();
        for word in lines.split(|&b| b == b'\n').filter(|s| !s.is_empty()) {
            words.insert(word.to_vec());
            for end in 1..=word.len() {
                partial.insert(word[..end].to_vec());
            }
        }
        Self { words, partial }
    }

    fn boundaries(&self, raw: &[u8]) -> [c_int; 6] {
        let n = raw.len();
        let mut out = [0; 6];
        let mut prefix = [false; MAX_INPUT + 1];
        prefix[0] = true;
        // Jump over an apostrophe only between two complete syllables.
        // The position immediately after it is never a valid prefix end.
        for i in 0..n {
            if !prefix[i] {
                continue;
            }
            let start = i + usize::from(i > 0 && raw[i] == b'\'');
            for end in start + 1..=n.min(start + MAX_SYLLABLE) {
                prefix[end] |= self.words.contains(&raw[start..end]);
            }
        }
        if n > 0 && prefix[n] {
            out[0] = 1;
            return out;
        }
        out[1] = (n.saturating_sub(MAX_SYLLABLE)..n)
            .any(|i| prefix[i] && self.partial.contains(&raw[i..])) as c_int;
        if n < 6 {
            return out;
        }

        let mut suffix = [false; MAX_INPUT + 1];
        suffix[n] = true;
        for i in (1..=n).rev() {
            if !suffix[i] {
                continue;
            }
            let end = i - usize::from(i < n && raw[i - 1] == b'\'');
            for start in end.saturating_sub(MAX_SYLLABLE)..end {
                suffix[start] |= self.words.contains(&raw[start..end]);
            }
        }
        // At least four pinyin letters and two literal letters. Prefer the
        // longest two prefixes, then the longest two suffixes, as in choices().
        let left = (4..=n - 2).rev().filter(|&i| prefix[i]);
        let right = (2..=n - 4).filter(|&i| suffix[i]);
        for (slot, i) in out[2..4].iter_mut().zip(left) {
            *slot = i as c_int;
        }
        for (slot, i) in out[4..].iter_mut().zip(right) {
            *slot = i as c_int;
        }
        out
    }
}

/// All entry points receive the same immutable, NUL-terminated syllable list.
pub(crate) unsafe fn table(lines: *const c_char) -> &'static Syllables {
    static TABLE: OnceLock<Syllables> = OnceLock::new();
    TABLE.get_or_init(|| Syllables::new(unsafe { CStr::from_ptr(lines) }.to_bytes()))
}

/// Returns 1 for success or 0 to request Python fallback.
///
/// # Safety
/// Inputs are NUL-terminated strings. Pass the same newline-separated syllable
/// table for the life of the process. Output holds six writable ints: complete,
/// typing, two prefix ends, two suffix starts (unused positions are zero).
#[no_mangle]
pub unsafe extern "C" fn sime_boundaries(
    raw: *const c_char,
    syllables: *const c_char,
    output: *mut c_int,
) -> c_int {
    if raw.is_null() || syllables.is_null() || output.is_null() {
        return 0;
    }
    let raw = unsafe { CStr::from_ptr(raw) }.to_bytes();
    if !raw.is_ascii() || raw.len() > MAX_INPUT {
        return 0;
    }
    let result = unsafe { table(syllables) }.boundaries(raw);
    unsafe { output.copy_from_nonoverlapping(result.as_ptr(), result.len()) };
    1
}
