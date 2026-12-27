// SPDX-License-Identifier: GPL-3.0-or-later
//! Deterministic spelling rules and bounded one-edit hypotheses.
use crate::boundaries::{Syllables, MAX_SYLLABLE};
use serde_json::Value;
use std::collections::HashMap;

const FUZZY: [(&str, u32); 10] = [
    ("c_ch", 1 << 8),
    ("s_sh", 1 << 11),
    ("z_zh", 1 << 12),
    ("f_h", 1 << 9),
    ("g_k", 0),
    ("l_n", 1 << 10),
    ("l_r", 1 << 20),
    ("an_ang", 1 << 2),
    ("en_eng", 1 << 3),
    ("in_ing", 1 << 5),
];
const CORRECT: [(&str, u32); 8] = [
    ("gn_ng", 1),
    ("mg_ng", 1),
    ("iou_iu", 1 << 18),
    ("uei_ui", 1 << 18),
    ("uen_un", 1 << 18),
    ("ue_ve", 1 << 13),
    ("v_u", 1 << 1),
    ("on_ong", 1 << 18),
];

pub(super) struct Options {
    pub double: bool,
    pub strict: bool,
    pub use_ime: bool,
    pub ime: u32,
    pub pinyin: u32,
    pub page: usize,
    pub edits: [bool; 4],
}

fn enabled(config: &Value, name: &str) -> bool {
    config["enabled"] == true
        && config["rules"]
            .as_array()
            .is_none_or(|rules| rules.is_empty() || rules.iter().any(|x| x == name))
}
impl Options {
    pub fn new(settings: &Value) -> Self {
        let input = &settings["input"];
        let double = input["schema"] == "double_pinyin";
        let strict = input["incomplete"] == false;
        let mut pinyin = 128 | 256 | 512 | if strict { 0 } else { 8 };
        let mut ime = (1 << 14) | (1 << 15);
        for (i, (name, flag)) in FUZZY.into_iter().enumerate() {
            if enabled(&input["fuzzy"], name) {
                pinyin |= 1 << (10 + i);
                ime |= flag;
            }
        }
        let correction = &input["correction"];
        if !double {
            for (i, (name, flag)) in CORRECT.into_iter().enumerate() {
                if enabled(correction, name) {
                    pinyin |= 1 << (21 + i);
                    ime |= flag;
                }
            }
        }
        Self {
            double,
            strict,
            use_ime: !double && pinyin & (1 << 14) == 0,
            ime,
            pinyin,
            page: input["page_size"].as_u64().unwrap_or(5).clamp(1, 9) as usize,
            edits: ["transpose", "delete", "substitute", "insert"]
                .map(|name| !double && enabled(correction, name)),
        }
    }

    // Keep an end offset in original input for every rewritten letter.
    pub fn rewrite(&self, raw: &str) -> (String, Vec<usize>) {
        let mut text = raw.to_owned();
        let mut positions: Vec<_> = (0..=raw.len()).collect();
        for (i, source, target, before, after) in [
            (0, "gn", "ng", "aeiou", "aeiouv"),
            (1, "mg", "ng", "aeiou", "aeiouv"),
            (2, "iou", "iu", "bcdfghjklmnpqrstwxyz", ""),
            (3, "uei", "ui", "bcdfghjklmnpqrstwxyz", ""),
            (4, "uen", "un", "bcdfghjklmnpqrstwxyz", ""),
            (7, "on", "ong", "", "aeiouvg"),
            (6, "v", "u", "jqxy", ""),
        ] {
            if self.pinyin & (1 << (21 + i)) == 0 {
                continue;
            }
            let mut pos = 0;
            while let Some(index) = text[pos..].find(source) {
                let start = pos + index;
                let end = start + source.len();
                if (!before.is_empty()
                    && (start == 0 || !before.as_bytes().contains(&text.as_bytes()[start - 1])))
                    || (end < text.len() && after.as_bytes().contains(&text.as_bytes()[end]))
                {
                    pos = start + 1;
                    continue;
                }
                let endpoint = positions[end];
                text.replace_range(start..end, target);
                positions.splice(
                    start + 1..end,
                    std::iter::repeat_n(endpoint, target.len() - 1),
                );
                pos = start + target.len();
            }
        }
        (text, positions)
    }
}

fn paths<'a>(text: &'a str, syllables: &Syllables, backward: bool) -> Vec<Option<Vec<&'a str>>> {
    let n = text.len();
    let mut result = vec![None; n + 1];
    result[if backward { n } else { 0 }] = Some(vec![]);
    for size in 1..=n {
        let current = if backward { n - size } else { size };
        let mut path: Option<Vec<&str>> = None;
        for offset in 0..size.min(MAX_SYLLABLE) {
            // Prefer the longest final syllable (shortest initial for suffixes) in a tie.
            let (start, end) = if backward {
                (current, current + offset + 1)
            } else {
                (size.saturating_sub(MAX_SYLLABLE) + offset, current)
            };
            let Some(prior) = &result[if backward { end } else { start }] else {
                continue;
            };
            if path.as_ref().is_some_and(|p| p.len() <= prior.len() + 1)
                || !syllables.words.contains(&text.as_bytes()[start..end])
            {
                continue;
            }
            let mut next = prior.clone();
            next.insert(if backward { 0 } else { prior.len() }, &text[start..end]);
            path = Some(next);
        }
        result[current] = path;
    }
    result
}
pub(super) fn split<'a>(raw: &'a str, syllables: &Syllables) -> Option<Vec<&'a str>> {
    let mut result = vec![];
    for chunk in raw.split('\'') {
        if chunk.is_empty() {
            return None;
        }
        result.extend(paths(chunk, syllables, false).pop()??);
    }
    Some(result)
}

fn pos(letter: u8) -> (usize, usize) {
    for (y, row) in ["qwertyuiop", "asdfghjkl", "zxcvbnm"].iter().enumerate() {
        if let Some(x) = row.as_bytes().iter().position(|&c| c == letter) {
            return (x, y);
        }
    }
    (99, 99)
}
pub(super) fn hypotheses(
    raw: &str,
    syllables: &Syllables,
    opt: &Options,
) -> Vec<(usize, u8, String)> {
    if !(5..=if opt.use_ime { 24 } else { 64 }).contains(&raw.len())
        || !opt.edits.contains(&true)
        || raw.contains('\'')
    {
        return vec![];
    }
    let prefix = paths(raw, syllables, false);
    if prefix[raw.len()].is_some() {
        return vec![];
    }
    let suffix = paths(raw, syllables, true);
    let mut found = HashMap::new();
    for (start, left) in prefix.iter().enumerate() {
        let Some(left) = left else { continue };
        for end in start + 1..=raw.len().min(start + 7) {
            let Some(right) = &suffix[end] else { continue };
            let mut add = |piece: &[u8], cost: u8| {
                if !piece.is_empty() && !syllables.words.contains(piece) {
                    return;
                }
                let len = left.len() + usize::from(!piece.is_empty()) + right.len();
                if len < 2 {
                    return;
                }
                let mut parts = left.clone();
                if !piece.is_empty() {
                    parts.push(std::str::from_utf8(piece).expect("ASCII edit"));
                }
                parts.extend(right.iter().copied());
                let entry = found.entry((len, parts.join("'"))).or_insert(cost);
                *entry = (*entry).min(cost);
            };
            let mut part = raw.as_bytes()[start..end].to_vec();
            for i in 0..part.len() {
                let ch = part[i];
                if opt.edits[0] && i + 1 < part.len() && ch != part[i + 1] {
                    part.swap(i, i + 1);
                    add(&part, 1);
                    part.swap(i, i + 1);
                }
                if opt.edits[1] {
                    let repeat = (i != 0 && part[i - 1] == ch) || part.get(i + 1) == Some(&ch);
                    part.remove(i);
                    add(&part, if repeat { 1 } else { 2 });
                    part.insert(i, ch);
                }
                if opt.edits[2] {
                    let (x, y) = pos(ch);
                    for letter in b'a'..=b'z' {
                        let (xx, yy) = pos(letter);
                        if ch != letter && x.abs_diff(xx) <= 1 && y.abs_diff(yy) <= 1 {
                            part[i] = letter;
                            add(&part, 2);
                        }
                    }
                    part[i] = ch;
                }
            }
            if opt.edits[3] {
                for i in 0..=part.len() {
                    part.insert(i, b'a');
                    for letter in b'a'..=b'z' {
                        part[i] = letter;
                        add(&part, 2);
                    }
                    part.remove(i);
                }
            }
        }
    }
    let mut rows: Vec<_> = found
        .into_iter()
        .map(|((n, key), cost)| (n, cost, key))
        .collect();
    rows.sort();
    rows.truncate(4);
    if let Some(&(n, _, _)) = rows.first() {
        rows.retain(|row| row.0 == n)
    }
    rows
}
