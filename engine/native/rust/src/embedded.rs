// SPDX-License-Identifier: GPL-3.0-or-later
//! English words inside pinyin, using only the public word and syllable lists.
use crate::boundaries::{self, Syllables, MAX_INPUT, MAX_SYLLABLE};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, CStr};
use std::sync::OnceLock;

struct Words {
    ranks: HashMap<Box<[u8]>, c_int>,
    longest: usize,
}

static WORDS: OnceLock<Words> = OnceLock::new();

/// Index the public English list on model load, before the first typed word.
///
/// # Safety
/// The NUL-terminated keys arrive in frequency order from english.WORDS.
/// All models sharing this library must use the same list.
#[no_mangle]
pub unsafe extern "C" fn sime_english_init_v1(lines: *const c_char) -> c_int {
    if lines.is_null() {
        return 0;
    }
    WORDS.get_or_init(|| {
        let data = unsafe { CStr::from_ptr(lines) }.to_bytes();
        let mut ranks = HashMap::with_capacity(data.split(|&b| b == b'\n').count());
        let mut longest = 0;
        for (rank, word) in data.split(|&b| b == b'\n').enumerate() {
            ranks.insert(Box::from(word), rank as c_int);
            longest = longest.max(word.len());
        }
        Words { ranks, longest }
    });
    1
}

#[derive(Clone, Copy)]
struct Step {
    start: usize,
    is_word: bool,
    score: (usize, Reverse<usize>),
}

fn pieces(
    raw: &[u8],
    syllables: &Syllables,
    words: &Words,
    most: usize,
    out: &mut [c_int],
) -> usize {
    // A set bit at start means raw[start..end] is a chain of whole syllables.
    // Only the *starts* need bits, so 128 input bytes fit in a single u128.
    let mut starts = [0u128; MAX_INPUT + 1];
    let mut best = [None; MAX_INPUT + 1];
    best[0] = Some(Step {
        start: 0,
        is_word: true,
        score: (0, Reverse(0)),
    });
    for end in 1..=raw.len() {
        for start in end.saturating_sub(MAX_SYLLABLE)..end {
            if syllables.words.contains(&raw[start..end]) {
                starts[end] |= starts[start] | (1u128 << start);
            }
        }
        // Match Composer.english_pieces: preserve the earliest start on ties.
        for start in end.saturating_sub(64)..end {
            let Some(before) = best[start] else { continue };
            let is_word = starts[end] & (1u128 << start) == 0;
            let (count, Reverse(letters)) = before.score;
            let score = if is_word {
                if (before.is_word && start != 0)
                    || count >= most
                    || !(3..=16).contains(&(end - start))
                    || !words.ranks.contains_key(&raw[start..end])
                {
                    continue;
                }
                (count + 1, Reverse(letters + end - start))
            } else if before.is_word {
                before.score
            } else {
                continue;
            };
            if best[end].map_or(true, |previous| score < previous.score) {
                best[end] = Some(Step {
                    start,
                    is_word,
                    score,
                });
            }
        }
    }
    let mut end = raw.len();
    let mut count = 0;
    if best[end].map_or(true, |step| step.score.0 == 0) {
        return 0;
    }
    while end > 0 {
        let step = best[end].unwrap(); // Each step is built from a reachable prefix.
        out[count] = if step.is_word {
            end as c_int
        } else {
            -(end as c_int)
        };
        count += 1;
        end = step.start;
    }
    out[..count].reverse();
    count
}

/// Returns piece count, 0 for no match or -1 for Python fallback.
/// Positive endpoints denote English, negative endpoints denote pinyin.
///
/// # Safety
/// All input strings must be NUL-terminated, with the same newline-separated
/// tables on each call. Output has room for one int per input byte.
#[no_mangle]
pub unsafe extern "C" fn sime_english_pieces_v1(
    raw: *const c_char,
    syllables: *const c_char,
    most: c_int,
    output: *mut c_int,
) -> c_int {
    let Some(words) = WORDS.get() else { return -1 };
    if raw.is_null() || syllables.is_null() || output.is_null() || most < 0 {
        return -1;
    }
    let raw = unsafe { CStr::from_ptr(raw) }.to_bytes();
    if raw.len() > MAX_INPUT || !raw.iter().all(u8::is_ascii_lowercase) {
        return -1;
    }
    let syllables = unsafe { boundaries::table(syllables) };
    let out = unsafe { std::slice::from_raw_parts_mut(output, raw.len()) };
    pieces(raw, syllables, words, most as usize, out) as c_int
}

// Track only the two lowest distinct ranks, rather than collecting every edit.
fn corrections(raw: &[u8], words: &Words, cutoff: c_int) -> [c_int; 2] {
    let mut ranks = [cutoff; 2];
    let n = raw.len();
    if n > words.longest + 1 {
        return ranks;
    }
    let mut check = |candidate: &[u8]| {
        if let Some(&rank) = words.ranks.get(candidate) {
            if rank < ranks[0] {
                ranks = [rank, ranks[0]];
            } else if rank != ranks[0] && rank < ranks[1] {
                ranks[1] = rank;
            }
        }
    };
    let mut edit = [0u8; MAX_INPUT + 1];
    for i in 0..=n {
        edit[..i].copy_from_slice(&raw[..i]);
        if i < n {
            edit[i..n - 1].copy_from_slice(&raw[i + 1..]);
            check(&edit[..n - 1]); // delete
            edit[i..n].copy_from_slice(&raw[i..]);
            if i + 1 < n && raw[i] != raw[i + 1] {
                edit.swap(i, i + 1);
                check(&edit[..n]); // transpose
                edit.swap(i, i + 1);
            }
            for letter in b'a'..=b'z' {
                if letter != raw[i] {
                    edit[i] = letter;
                    check(&edit[..n]); // substitute
                }
            }
        }
        edit[i + 1..n + 1].copy_from_slice(&raw[i..]);
        for letter in b'a'..=b'z' {
            edit[i] = letter;
            check(&edit[..=n]); // insert
        }
    }
    ranks
}

/// Return 0-2 ranks below cutoff, or -1 for Python fallback.
///
/// # Safety
/// Input is NUL-terminated. Output has space for two ints.
#[no_mangle]
pub unsafe extern "C" fn sime_english_corrections_v1(
    raw: *const c_char,
    cutoff: c_int,
    output: *mut c_int,
) -> c_int {
    let Some(words) = WORDS.get() else { return -1 };
    if raw.is_null() || output.is_null() {
        return -1;
    }
    let raw = unsafe { CStr::from_ptr(raw) }.to_bytes();
    if raw.len() > MAX_INPUT || !raw.iter().all(u8::is_ascii_lowercase) {
        return -1;
    }
    let ranks = corrections(raw, words, cutoff);
    unsafe { output.copy_from_nonoverlapping(ranks.as_ptr(), ranks.len()) };
    ranks.iter().take_while(|&&r| r < cutoff).count() as c_int
}
