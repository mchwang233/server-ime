// SPDX-License-Identifier: GPL-3.0-or-later
//! Compose mixed text without losing raw offsets. All public offsets count
//! Unicode scalars. Only normalized ASCII pinyin crosses the model boundary.
mod native;
mod snapshot;
mod spelling;

use crate::{
    boundaries::{self, Syllables, MAX_INPUT},
    embedded,
};
use native::{Ime, Pinyin};
use regex::Regex;
use serde_json::Value;
use spelling::{split, Options};
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::path::Path;
use std::sync::LazyLock;

type Units = Vec<(String, String)>;
type Lookup<'a> = dyn Fn(&str) -> Units + 'a;

#[derive(Clone, Debug)]
pub struct Row {
    pub text: String,
    pub end: usize,
    pub units: Units,
}

impl Row {
    fn literal(s: &str) -> Self {
        Self {
            text: s.to_owned(),
            end: s.chars().count(),
            units: vec![],
        }
    }
    fn append(&mut self, part: &Self) {
        self.text.push_str(&part.text);
        self.end += part.end;
        self.units.extend(part.units.iter().cloned());
    }
}

#[derive(Clone)]
struct Candidate {
    text: String,
    end: usize,
    reading: String,
    sentence: bool,
    native_sentence: bool,
    extra: bool,
}
impl Candidate {
    fn new(text: String, end: usize, reading: String, sentence: bool) -> Self {
        Self {
            text,
            end,
            reading,
            sentence,
            native_sentence: sentence,
            extra: false,
        }
    }
    fn extra(text: String, end: usize, reading: String) -> Self {
        Self {
            extra: true,
            ..Self::new(text, end, reading, true)
        }
    }
    fn learnable(&self) -> bool {
        !self.reading.is_empty() && self.reading.split('\'').count() == self.text.chars().count()
    }
    fn row(&self, end: usize) -> Row {
        let units = if self.learnable() {
            vec![(self.text.clone(), self.reading.clone())]
        } else {
            vec![]
        };
        Row {
            text: self.text.clone(),
            end,
            units,
        }
    }
    fn into_row(self, end: usize) -> Row {
        let units = if self.learnable() {
            vec![(self.text.clone(), self.reading)]
        } else {
            vec![]
        };
        Row {
            text: self.text,
            end,
            units,
        }
    }
}

static CHUNKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+|\S+").unwrap());
static PARTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[a-zü']+|[A-ZÜ]+[a-zü]*|[0-9]+(?:[._][0-9]+)*|[^a-zA-ZüÜ0-9']+").unwrap()
});
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"\A(?:[^\s@]+@[^\s@]*|[A-Za-z][A-Za-z0-9+.-]*://\S*|[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*\.[A-Za-z]{2,}(?:[/:?#]\S*)?|/\S*)\z"
).unwrap()
});

struct Span<'a> {
    text: &'a str,
    pinyin: bool,
}
fn spans(raw: &str) -> Vec<Span<'_>> {
    let mut result: Vec<Span> = Vec::new();
    let mut last = 0;
    for chunk in CHUNKS.find_iter(raw) {
        if ADDRESS.is_match(chunk.as_str()) {
            continue;
        }
        for part in PARTS.find_iter(chunk.as_str()) {
            if !matches!(part.as_str().chars().next(), Some('a'..='z' | 'ü' | '\'')) {
                continue;
            }
            let start = chunk.start() + part.start();
            if start > last {
                result.push(Span {
                    text: &raw[last..start],
                    pinyin: false,
                })
            }
            result.push(Span {
                text: part.as_str(),
                pinyin: true,
            });
            last = chunk.start() + part.end();
        }
    }
    if last < raw.len() {
        result.push(Span {
            text: &raw[last..],
            pinyin: false,
        })
    }
    result
}
pub fn literal_digits(raw: &str, cursor: usize) -> bool {
    let mut start = 0;
    raw.is_empty()
        || spans(raw).iter().any(|part| {
            let end = start + part.text.chars().count();
            let found = !part.pinyin && (start..=end).contains(&cursor);
            start = end;
            found
        })
}

pub fn protocol_spans(raw: &str) -> Vec<Value> {
    let mut offset = 0;
    spans(raw)
        .into_iter()
        .map(|span| {
            let start = offset;
            offset += span.text.chars().count();
            let kind = if span.pinyin { "pinyin" } else { "literal" };
            serde_json::json!({"start":start,"end":offset,"kind":kind,"text":span.text})
        })
        .collect()
}

struct Words {
    syllables: &'static Syllables,
    lines: CString,
    words: Vec<String>,
    ranks: HashMap<String, usize>,
}
impl Words {
    fn new(root: &Path) -> Result<Self, String> {
        let data = root.join("engine/data");
        let json = std::fs::read(data.join("syllables-v1.json")).map_err(|e| e.to_string())?;
        let syllables: Value = serde_json::from_slice(&json).map_err(|e| e.to_string())?;
        let lines = syllables["syllables"]
            .as_array()
            .ok_or("missing syllables")?
            .iter()
            .map(|s| s.as_str().ok_or("invalid syllable"))
            .collect::<Result<Vec<_>, _>>()?
            .join("\n");
        let lines = CString::new(lines).map_err(|e| e.to_string())?;
        let corpus =
            std::fs::read_to_string(data.join("english-v1.txt")).map_err(|e| e.to_string())?;
        let mut ranks = HashMap::new();
        let mut words = vec![];
        let mut keys = vec![];
        for word in corpus
            .lines()
            .filter(|w| !w.is_empty() && !w.starts_with('#'))
        {
            let key = word.to_ascii_lowercase();
            if ranks.contains_key(&key) {
                continue;
            }
            ranks.insert(key.clone(), words.len());
            keys.push(key);
            words.push(word.to_owned());
        }
        let english = CString::new(keys.join("\n")).map_err(|e| e.to_string())?;
        // These two tables hold only immutable public vocabulary, never input.
        let syllables = unsafe {
            embedded::sime_english_init_v1(english.as_ptr());
            boundaries::table(lines.as_ptr())
        };
        Ok(Self {
            syllables,
            lines,
            words,
            ranks,
        })
    }
    fn word(&self, key: &str) -> Option<&str> {
        self.ranks.get(key).map(|i| self.words[*i].as_str())
    }
    fn plan(&self, raw: &str) -> [i32; 6] {
        // For ambiguity checks only, an umlaut breaks the unnormalized split.
        let text = CString::new(raw.replace('ü', "?")).expect("pinyin token");
        let mut plan = [0; 6];
        unsafe {
            boundaries::sime_boundaries(text.as_ptr(), self.lines.as_ptr(), plan.as_mut_ptr());
        }
        if !raw.is_ascii() && split(&raw.replace('ü', "v"), self.syllables).is_some() {
            plan[0] = 1;
        }
        plan
    }
}

pub struct Decoder {
    ime: Option<Ime>,
    pinyin: Pinyin,
    words: Words,
    // Only the active desktop composition opts in. Never cache a user's
    // lexical overlay, corrections or a JSONL client's input across sessions.
    fragments: Option<std::collections::VecDeque<(String, u32, bool, Vec<Candidate>)>>,
}
impl Decoder {
    pub fn new(root: &Path) -> Result<Self, String> {
        Self::with_model(root, None, None, None)
    }

    /// CLI overrides apply to libpinyin only. The desktop and libime keep
    /// using the bundled dictionaries and language model.
    pub(crate) fn with_model(
        root: &Path,
        runtime: Option<&Path>,
        data: Option<&Path>,
        base_jsonl: Option<String>,
    ) -> Result<Self, String> {
        Self::build(root, runtime, data, base_jsonl, true, None)
    }

    /// Independent public and legacy decoders. Only the latter can see the
    /// snapshot, and neither uses libime's incompatible dictionary format.
    pub(crate) fn legacy_pair(
        root: &Path,
        runtime: Option<&Path>,
        data: Option<&Path>,
        base_jsonl: Option<String>,
        source: &Path,
    ) -> Result<(Self, Self), String> {
        let snapshot = snapshot::Snapshot::copy_from(source)?;
        let public = Self::build(root, runtime, data, base_jsonl.clone(), false, None)?;
        let personal = Self::build(root, runtime, data, base_jsonl, false, Some(snapshot))?;
        Ok((public, personal))
    }
    /// Decode with a private copy of an already merged libpinyin table. Its
    /// base weights are present, so do not import a second copy on top of them.
    pub(crate) fn legacy_read_only(
        root: &Path,
        runtime: Option<&Path>,
        data: Option<&Path>,
        source: &Path,
    ) -> Result<Self, String> {
        let snapshot = snapshot::Snapshot::copy_from(source)?;
        Self::build(
            root,
            runtime,
            data,
            Some(String::new()),
            false,
            Some(snapshot),
        )
    }

    fn build(
        root: &Path,
        runtime: Option<&Path>,
        data: Option<&Path>,
        base_jsonl: Option<String>,
        use_ime: bool,
        snapshot: Option<snapshot::Snapshot>,
    ) -> Result<Self, String> {
        let default_runtime = root.join("engine/vendor/runtime");
        let runtime = runtime.unwrap_or(&default_runtime);
        let default_data = runtime.join("data");
        Ok(Self {
            ime: use_ime.then(|| Ime::new(root)).transpose()?,
            pinyin: Pinyin::new(
                root,
                runtime,
                data.unwrap_or(&default_data),
                base_jsonl,
                snapshot,
            )?,
            words: Words::new(root)?,
            fragments: None,
        })
    }
    pub fn reset(&mut self) {
        self.fragments = None;
        if let Some(ime) = self.ime.as_mut() {
            ime.reset()
        }
        self.pinyin.reset();
    }
    pub fn reuse_fragments(&mut self, enabled: bool) {
        if enabled {
            self.fragments.get_or_insert_with(Default::default);
        } else {
            self.fragments = None;
        }
    }
    pub fn predict(&mut self, history: &[String], limit: usize) -> Vec<String> {
        self.ime
            .as_mut()
            .map_or_else(Vec::new, |ime| ime.predict(history, limit))
    }
    fn options(&self, settings: &Value) -> Options {
        let mut opt = Options::new(settings);
        opt.use_ime &= self.ime.is_some();
        opt
    }
    pub fn decode(&mut self, raw: &str, settings: &Value) -> Vec<Row> {
        self.decode_with(raw, settings, &|_| vec![])
    }
    pub fn decode_pinyin(&mut self, raw: &str, settings: &Value, lookup: &Lookup) -> Vec<Row> {
        if !(1..=MAX_INPUT).contains(&raw.chars().count())
            || !raw
                .chars()
                .all(|c| matches!(c,'a'..='z'|'A'..='Z'|'ü'|'Ü'|'\''))
        {
            return vec![];
        }
        self.fragment(&raw.to_lowercase(), &self.options(settings), lookup)
            .into_iter()
            .map(|r| {
                let end = r.end;
                r.into_row(end)
            })
            .collect()
    }

    fn full(&mut self, raw: &str, opt: &Options) -> Vec<Candidate> {
        if let Some(cache) = &self.fragments {
            if let Some((_, _, _, rows)) = cache.iter().rev().find(|(s, flags, strict, _)| {
                s == raw && *flags == opt.pinyin && *strict == opt.strict
            }) {
                return rows.clone();
            }
        }
        let rows = self.decode_full(raw, opt);
        if let Some(cache) = &mut self.fragments {
            if cache.len() >= 16 {
                cache.pop_front();
            }
            cache.push_back((raw.to_owned(), opt.pinyin, opt.strict, rows.clone()));
        }
        rows
    }
    fn decode_full(&mut self, raw: &str, opt: &Options) -> Vec<Candidate> {
        let (rest, positions) = opt.rewrite(raw);
        let Some(ime) = self.ime.as_mut() else {
            return vec![];
        };
        let mut rows = ime.decode(&rest, opt.ime);
        let syllables = self.words.syllables;
        if rows
            .first()
            .is_some_and(|c| !c.text.is_ascii() && c.text.chars().any(|x| x.is_ascii()))
        {
            if let Some(end) = (1..rest.len())
                .rev()
                .find(|&n| split(rest[..n].trim_matches('\''), syllables).is_some())
            {
                rows = ime.decode(&rest[..end], opt.ime);
            }
        }
        let mut seen = HashSet::with_capacity(rows.len());
        let mut counts = HashMap::new();
        let complete = raw.trim_end_matches('\'').len();
        let mut keep = Vec::with_capacity(rows.len());
        for item in &mut rows {
            if item.text.bytes().any(|b| b.is_ascii()) {
                keep.push(false);
                continue;
            }
            if opt.strict {
                let count = counts.entry(item.end).or_insert_with(|| {
                    split(rest[..item.end].trim_matches('\''), syllables).map_or(0, |s| s.len())
                });
                if *count != item.reading.split('\'').count() {
                    keep.push(false);
                    continue;
                }
            }
            item.end = positions[item.end];
            item.sentence = item.end >= complete;
            keep.push(seen.insert((item.text.as_str(), item.end)));
        }
        rows.into_iter()
            .zip(keep)
            .filter_map(|(row, keep)| keep.then_some(row))
            .collect()
    }
    fn expand(&mut self, raw: &str, opt: &Options, items: &mut Vec<Candidate>, lookup: &Lookup) {
        if !(5..=64).contains(&raw.len()) {
            return;
        }
        let mut additions = vec![];
        for (count, cost, reading) in spelling::hypotheses(raw, self.words.syllables, opt) {
            for (text, py) in lookup(&reading.replace('\'', "")) {
                if text.chars().count() == count {
                    additions.push((
                        cost,
                        f64::NEG_INFINITY,
                        Candidate::extra(text, raw.len(), py),
                    ));
                }
            }
            let (rows, _, score) = self.pinyin.decode(&reading, opt, true);
            if rows.iter().any(|r| r.text.chars().count() != count) {
                continue;
            }
            for r in rows {
                additions.push((
                    cost,
                    -score,
                    Candidate::extra(r.text, raw.len(), reading.clone()),
                ));
            }
        }
        if additions.is_empty() {
            if opt.use_ime {
                return;
            }
            let Some(path) = split(raw, self.words.syllables).filter(|s| s.len() >= 4) else {
                return;
            };
            let alternatives = self.pinyin.alternatives(&path, items, raw.len());
            if !alternatives.is_empty() {
                let pos = items.len().min(3);
                items.splice(pos..pos, alternatives);
                let mut seen = HashSet::new();
                items.retain(|c| seen.insert(c.text.clone()));
            }
            return;
        }
        additions.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.total_cmp(&b.1))
                .then_with(|| a.2.reading.cmp(&b.2.reading))
        });
        let mut seen = HashSet::new();
        let mut repairs: Vec<_> = additions
            .into_iter()
            .map(|(_, _, r)| r)
            .filter(|r| seen.insert(r.text.clone()))
            .collect();
        let tail = repairs.split_off(repairs.len().min(2));
        items.splice(items.len().min(3)..items.len().min(3), tail);
        items.splice(0..0, repairs);
        seen.clear();
        items.retain(|c| seen.insert(c.text.clone()));
    }
    fn fragment(&mut self, raw: &str, opt: &Options, lookup: &Lookup) -> Vec<Candidate> {
        let input = raw.replace('ü', "v");
        let (mut items, reading) = if opt.use_ime {
            (self.full(&input, opt), String::new())
        } else {
            let (rows, reading, _) = self.pinyin.decode(&input, opt, false);
            (rows, reading)
        };
        if !opt.double {
            self.expand(&input, opt, &mut items, lookup);
        }
        let key = if opt.double { reading } else { input.clone() }.replace('\'', "");
        if !key.is_empty() {
            let personal = lookup(&key);
            if !personal.is_empty() {
                items.retain(|c| !personal.iter().any(|(s, _)| s == &c.text));
                items.splice(
                    0..0,
                    personal
                        .into_iter()
                        .map(|(text, reading)| Candidate::extra(text, input.len(), reading)),
                );
            }
        }
        items.truncate(200);
        items
    }

    fn choices(
        &mut self,
        raw: &str,
        plan: [i32; 6],
        items: &[Candidate],
        opt: &Options,
        lookup: &Lookup,
    ) -> Vec<Row> {
        let n = raw.chars().count();
        let complete = opt.double || plan[0] != 0;
        let mut choices: Vec<_> = items
            .iter()
            .filter(|c| c.sentence)
            .take(5)
            .filter(|c| complete || c.extra)
            .map(|c| c.row(n))
            .collect();
        choices.push(Row::literal(raw));
        if !complete {
            for (i, &cut) in plan[2..].iter().enumerate() {
                if cut == 0 {
                    continue;
                }
                let Some((byte, _)) = raw.char_indices().nth(cut as usize) else {
                    continue;
                };
                let (head, tail) = raw.split_at(byte);
                let piece = if i < 2 { head } else { tail };
                if let Some(item) = self
                    .fragment(piece, opt, lookup)
                    .iter()
                    .find(|c| c.sentence)
                {
                    let mut row = item.row(n);
                    if i < 2 {
                        row.text.push_str(tail)
                    } else {
                        row.text.insert_str(0, head)
                    }
                    choices.push(row);
                }
            }
        }
        choices
    }

    fn embedded(
        &mut self,
        raw: &str,
        input: &CString,
        opt: &Options,
        lookup: &Lookup,
    ) -> Option<Row> {
        if raw.len() < 6 {
            return None;
        }
        let mut ends = [0; MAX_INPUT];
        let n = unsafe {
            embedded::sime_english_pieces_v1(
                input.as_ptr(),
                self.words.lines.as_ptr(),
                3,
                ends.as_mut_ptr(),
            )
        };
        if n < 2 {
            return None;
        }
        let mut row = Row::literal("");
        let mut start = 0;
        for &signed in &ends[..n as usize] {
            let end = signed.unsigned_abs() as usize;
            let piece = &raw[start..end];
            if signed > 0 {
                row.append(&Row::literal(self.words.word(piece)?))
            } else {
                let found = self.fragment(piece, opt, lookup);
                row.append(&found.iter().find(|c| c.sentence)?.row(piece.len()));
            }
            start = end;
        }
        row.end = raw.len();
        Some(row)
    }
    fn english(
        &mut self,
        raw: &str,
        plan: [i32; 6],
        rows: &mut Vec<(Row, bool)>,
        opt: &Options,
        lookup: &Lookup,
    ) {
        if raw.len() < 3 || !raw.bytes().all(|b| b.is_ascii_lowercase()) {
            return;
        }
        if let Some(word) = self.words.word(raw) {
            let place = if plan[0] != 0 {
                if raw.len() < 4 || self.words.syllables.words.contains(raw.as_bytes()) {
                    return;
                }
                opt.page - 1
            } else if plan[1] != 0 || raw.len() == 3 {
                1
            } else {
                0
            };
            rows.insert(place.min(rows.len()), (Row::literal(word), true));
        } else if plan[0] == 0 && plan[1] == 0 && raw.len() >= 4 {
            let input = CString::new(raw).expect("lowercase letters");
            if let Some(row) = self.embedded(raw, &input, opt, lookup) {
                rows.insert(0, (row, true));
            }
            let mut ranks = [0; 2];
            let n = unsafe {
                embedded::sime_english_corrections_v1(input.as_ptr(), 20_000, ranks.as_mut_ptr())
            };
            let places: &[usize] = if raw.len() >= 5 {
                &[1, 2]
            } else {
                &[opt.page - 1]
            };
            for (&place, &rank) in places.iter().zip(ranks.iter().take(n.max(0) as usize)) {
                if let Some(word) = self.words.words.get(rank as usize) {
                    let mut row = Row::literal(word);
                    row.end = raw.len();
                    rows.insert(place.min(rows.len()), (row, true));
                }
            }
        }
    }

    pub fn decode_with(&mut self, raw: &str, settings: &Value, lookup: &Lookup) -> Vec<Row> {
        let len = raw.chars().count();
        if !(1..=MAX_INPUT).contains(&len) || raw.chars().any(char::is_control) {
            return vec![];
        }
        let opt = self.options(settings);
        let parts = spans(raw);
        let mut choices = Vec::with_capacity(parts.len());
        let mut native = vec![];
        let mut first_plan = [0; 6];
        // Reuse repeated spans only for this edit. Neither the callback's
        // private results nor previous input survive in a fragment cache.
        let mut repeated = HashMap::<&str, usize>::new();
        for (i, part) in parts.iter().enumerate() {
            if !part.pinyin {
                choices.push(vec![Row::literal(part.text)]);
                continue;
            }
            if parts.len() > 1 {
                if let Some(&index) = repeated.get(part.text) {
                    choices.push(choices[index].clone());
                    continue;
                }
                repeated.insert(part.text, i);
            }
            let plan = self.words.plan(part.text);
            let items = self.fragment(part.text, &opt, lookup);
            choices.push(self.choices(part.text, plan, &items, &opt, lookup));
            if i == 0 {
                first_plan = plan;
                native = items
                    .into_iter()
                    .map(|c| {
                        let complete = c.sentence && parts.len() == 1;
                        let end = if complete { len } else { c.end };
                        (c.into_row(end), complete)
                    })
                    .collect();
            }
        }
        let combine = |index: usize, alternative: usize| {
            let mut row = Row::literal("");
            for (i, candidates) in choices.iter().enumerate() {
                row.append(&candidates[if i == index { alternative } else { 0 }]);
            }
            (row, true)
        };
        let mut rows = vec![combine(0, 0)];
        'outer: for (i, candidates) in choices.iter().enumerate() {
            for j in 1..candidates.len() {
                rows.push(combine(i, j));
                if rows.len() == 18 {
                    break 'outer;
                }
            }
        }
        if !parts[0].pinyin {
            rows.push((Row::literal(parts[0].text), false));
        } else if parts.len() == 1 {
            rows.splice(0..0, native.drain(..native.len().min(5)));
            rows.extend(native);
            self.english(raw, first_plan, &mut rows, &opt, lookup);
        } else {
            rows.extend(native)
        }
        rows.insert(rows.len().min(opt.page), (Row::literal(raw), true));
        // A local selection and a whole-input commit can have identical text.
        let mut seen = HashSet::with_capacity(rows.len());
        let keep: Vec<_> = rows
            .iter()
            .map(|(row, whole)| seen.insert((row.text.as_str(), *whole)))
            .collect();
        rows.into_iter()
            .zip(keep)
            .filter_map(|((row, _), keep)| keep.then_some(row))
            .take(200)
            .collect()
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use native::legacy_fixture;
