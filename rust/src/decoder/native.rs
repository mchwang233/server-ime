// SPDX-License-Identifier: GPL-3.0-or-later
//! Boundaries of the two locally installed, pinned decoder ABIs.
//! All candidate strings are copied before the next model call.
use super::{Candidate, Options};
use crate::model_ffi::{api, libraries, path_string, string, P, PINYIN, S};
use serde_json::Value;
use std::ffi::CString;
use std::path::Path;
use std::ptr::{null, null_mut};

api! { ImeApi {
    sime_open(S,S,S,i32)->P;
    sime_close(P)->();
    sime_tune(P,i32,i32,i32)->();
    sime_ctx_new(P)->P;
    sime_ctx_free(P)->();
    sime_decode(P,S,i32,u32)->i32;
    sime_text(P,i32)->S;
    sime_end(P,i32)->i32;
    sime_pinyin(P,i32)->S;
    sime_known(P,S)->i32;
    sime_predict(P,S,i32)->S;
}}

pub(super) struct Ime {
    api: ImeApi,
    model: P,
    ctx: P,
}
impl Ime {
    pub fn new(root: &Path) -> Result<Self, String> {
        let root = root.join("engine/vendor/libime");
        let api = ImeApi::load(libraries(
            &root.join("lib"),
            &[
                "libFcitx5Utils.so.2",
                "libIMECore.so.0",
                "libIMEPinyin.so.0",
                "libsime_libime.so",
            ],
        )?)?;
        let data = root.join("data");
        for name in ["sc.dict", "extb.dict", "zh_CN.lm", "zh_CN.lm.predict"] {
            if !data.join(name).is_file() {
                return Err(format!("missing libime data: {name}"));
            }
        }
        let dict = path_string(&data.join("sc.dict"))?;
        let extra = path_string(&data.join("extb.dict"))?;
        let lm = path_string(&data.join("zh_CN.lm"))?;
        let model = unsafe { (api.sime_open)(dict.as_ptr(), extra.as_ptr(), lm.as_ptr(), 2) };
        if model.is_null() {
            return Err("libime could not open dictionary or language model".into());
        }
        unsafe {
            (api.sime_tune)(model, 2, 5, 10);
        }
        Ok(Self {
            api,
            model,
            ctx: null_mut(),
        })
    }
    pub fn reset(&mut self) {
        if !self.ctx.is_null() {
            unsafe {
                (self.api.sime_ctx_free)(self.ctx);
            }
            self.ctx = null_mut();
        }
    }
    pub fn decode(&mut self, raw: &str, flags: u32) -> Vec<Candidate> {
        let Ok(input) = CString::new(raw) else {
            return vec![];
        };
        let f = &self.api;
        unsafe {
            if self.ctx.is_null() {
                self.ctx = (f.sime_ctx_new)(self.model);
            }
            if self.ctx.is_null() {
                return vec![];
            }
            let n = (f.sime_decode)(self.ctx, input.as_ptr(), 0, flags).clamp(0, 200);
            let mut rows = Vec::with_capacity(n as usize);
            for i in 0..n {
                let end = (f.sime_end)(self.ctx, i) as usize;
                if end == 0 || end > raw.len() {
                    continue;
                }
                let text = string((f.sime_text)(self.ctx, i));
                if text.is_empty() {
                    continue;
                }
                let reading = string((f.sime_pinyin)(self.ctx, i));
                rows.push(Candidate::new(text, end, reading, false));
            }
            rows
        }
    }
    fn known_suffixes<'a>(&self, text: &'a str) -> Vec<&'a str> {
        let mut result = vec![];
        for (start, _) in text.char_indices().rev().take(4) {
            let suffix = &text[start..];
            if let Ok(word) = CString::new(suffix) {
                if unsafe { (self.api.sime_known)(self.model, word.as_ptr()) } != 0 {
                    result.push(suffix);
                }
            }
        }
        result.reverse();
        result
    }
    pub fn predict(&mut self, history: &[String], limit: usize) -> Vec<String> {
        let Some((last, prior)) = history.split_last() else {
            return vec![];
        };
        if limit == 0 {
            return vec![];
        }
        let limit = limit.min(50);
        let before = prior
            .last()
            .and_then(|s| self.known_suffixes(s).first().copied());
        let skip = "，。、！？；：“”‘’（）《》…—,.!?;:\"'()";
        for (i, part) in self.known_suffixes(last).into_iter().enumerate() {
            let key = match (i, before) {
                (0, Some(w)) => format!("{w}\t{part}"),
                _ => part.to_owned(),
            };
            let Ok(key) = CString::new(key) else { continue };
            let answer = unsafe {
                string((self.api.sime_predict)(
                    self.model,
                    key.as_ptr(),
                    (limit * 2) as i32,
                ))
            };
            let items: Vec<_> = answer
                .split('\t')
                .filter(|s| !s.is_empty() && !s.chars().any(|c| skip.contains(c)))
                .take(limit)
                .map(str::to_owned)
                .collect();
            if !items.is_empty() {
                return items;
            }
        }
        vec![]
    }
}
impl Drop for Ime {
    fn drop(&mut self) {
        self.reset();
        unsafe {
            (self.api.sime_close)(self.model);
        }
    }
}

api! { PinyinApi {
    pinyin_init(S,S)->P;
    pinyin_fini(P)->();
    pinyin_alloc_instance(P)->P;
    pinyin_free_instance(P)->();
    pinyin_reset(P)->bool;
    pinyin_begin_add_phrases(P,u8)->P;
    pinyin_iterator_add_phrase(P,S,S,i32)->bool;
    pinyin_end_add_phrases(P)->();
    pinyin_set_options(P,u32)->bool;
    pinyin_set_double_pinyin_scheme(P,i32)->bool;
    pinyin_parse_more_double_pinyins(P,S)->usize;
    pinyin_parse_more_full_pinyins(P,S)->usize;
    pinyin_guess_sentence(P)->bool;
    pinyin_get_sentence(P,u8,*mut P)->bool;
    pinyin_guess_candidates(P,usize,i32)->bool;
    pinyin_choose_candidate(P,usize,P)->i32;
    pinyin_clear_constraint(P,usize)->bool;
    pinyin_get_n_candidate(P,*mut u32)->bool;
    pinyin_get_candidate(P,u32,*mut P)->bool;
    pinyin_get_candidate_type(P,P,*mut i32)->bool;
    pinyin_get_candidate_string(P,P,*mut S)->bool;
    pinyin_get_pinyin_key(P,usize,*mut P)->bool;
    pinyin_get_pinyin_key_rest(P,usize,*mut P)->bool;
    pinyin_get_pinyin_key_rest_positions(P,P,*mut u16,*mut u16)->bool;
    pinyin_get_pinyin_string(P,P,*mut P)->bool;
    pinyin_get_pinyin_is_incomplete(P,P)->bool;
    pinyin_phrase_segment(P,S)->bool;
    pinyin_get_n_phrase(P,*mut u32)->bool;
    pinyin_get_phrase_token(P,u32,*mut u32)->bool;
    pinyin_token_get_unigram_frequency(P,u32,*mut u32)->bool;
    g_free(P)->();
}}

pub(super) struct Pinyin {
    api: PinyinApi,
    model: P,
    instance: P,
    prefix: P,
    _snapshot: Option<super::snapshot::Snapshot>,
}
impl Pinyin {
    pub fn new(
        root: &Path,
        runtime: &Path,
        dir: &Path,
        base_jsonl: Option<String>,
        snapshot: Option<super::snapshot::Snapshot>,
    ) -> Result<Self, String> {
        let api = PinyinApi::load(libraries(
            &runtime.join("lib"),
            &[
                "libpcre.so.1",
                "libdb-5.3.so",
                "libglib-2.0.so.0",
                "libpinyin.so.13.0.0",
            ],
        )?)?;
        crate::model_ffi::validate_data(dir)?;
        let data = path_string(dir)?;
        let base = match base_jsonl {
            Some(checked) => checked,
            None => std::fs::read_to_string(root.join("lexicon/data/base/lexicon-v1.jsonl"))
                .or_else(|_| {
                    std::fs::read_to_string(root.join("engine/data/lexicon/lexicon-v1.jsonl"))
                })
                .map_err(|e| format!("base lexicon: {e}"))?,
        };
        let _guard = PINYIN.lock().unwrap_or_else(|e| e.into_inner());
        let user = snapshot
            .as_ref()
            .map(|copy| path_string(copy.path()))
            .transpose()?;
        let model = unsafe {
            (api.pinyin_init)(data.as_ptr(), user.as_ref().map_or(null(), |s| s.as_ptr()))
        };
        if model.is_null() {
            return Err("libpinyin model initialization failed".into());
        }
        let mut me = Self {
            api,
            model,
            instance: null_mut(),
            prefix: null_mut(),
            _snapshot: snapshot,
        };
        let iter = unsafe { (me.api.pinyin_begin_add_phrases)(model, 7) };
        if iter.is_null() {
            return Err("cannot import base vocabulary".into());
        }
        let result = me.import(iter, &base);
        unsafe {
            (me.api.pinyin_end_add_phrases)(iter);
        }
        result?;
        me.instance = unsafe { (me.api.pinyin_alloc_instance)(model) };
        if me.instance.is_null() {
            return Err("libpinyin instance initialization failed".into());
        }
        Ok(me)
    }
    fn import(&self, iter: P, base: &str) -> Result<(), String> {
        for line in base.lines().filter(|s| !s.is_empty()) {
            let entry: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
            let field = |key: &str| {
                CString::new(entry[key].as_str().ok_or("missing lexicon field")?)
                    .map_err(|_| "invalid lexicon field")
            };
            let text = field("text")?;
            if entry["text"]
                .as_str()
                .is_some_and(|s| s.chars().count() >= 16)
            {
                continue;
            }
            let py = field("pinyin")?;
            let weight = entry["count"]
                .as_i64()
                .and_then(|x| i32::try_from(x).ok())
                .ok_or("bad phrase count")?;
            if !unsafe {
                (self.api.pinyin_iterator_add_phrase)(iter, text.as_ptr(), py.as_ptr(), weight)
            } {
                return Err("libpinyin rejected a base entry".into());
            }
        }
        Ok(())
    }
    pub fn reset(&mut self) {
        unsafe {
            (self.api.pinyin_reset)(self.instance);
            if !self.prefix.is_null() {
                (self.api.pinyin_reset)(self.prefix);
            }
        }
    }
    // Traverse the *raw* matrix offsets, including separators. Skipping an
    // apostrophe by hand can land on a zero-key and trip a native assertion.
    fn syllables(&self, raw: &str, parsed: usize) -> Vec<(usize, String)> {
        let f = &self.api;
        let p = self.instance;
        let mut result = vec![];
        let mut offset = 0;
        let mut reading = String::new();
        let mut complete = true;
        while offset < parsed && !raw[offset..parsed].trim_matches('\'').is_empty() {
            let (mut key, mut rest, mut value) = (null_mut(), null_mut(), null_mut());
            let mut end = 0u16;
            unsafe {
                if !(f.pinyin_get_pinyin_key)(p, offset, &mut key)
                    || !(f.pinyin_get_pinyin_key_rest)(p, offset, &mut rest)
                    || !(f.pinyin_get_pinyin_key_rest_positions)(p, rest, null_mut(), &mut end)
                    || end as usize <= offset
                    || end as usize > parsed
                {
                    break;
                }
                complete &= !(f.pinyin_get_pinyin_is_incomplete)(p, key);
                if complete && (f.pinyin_get_pinyin_string)(p, key, &mut value) && !value.is_null()
                {
                    if !reading.is_empty() {
                        reading.push('\'');
                    }
                    reading.push_str(&string(value.cast()));
                    (f.g_free)(value);
                } else {
                    complete = false;
                    reading.clear();
                }
            }
            offset = end as usize;
            result.push((offset, reading.clone()));
        }
        result
    }
    pub fn decode(
        &mut self,
        raw: &str,
        opt: &Options,
        repair: bool,
    ) -> (Vec<Candidate>, String, f64) {
        let _guard = PINYIN.lock().unwrap_or_else(|e| e.into_inner());
        let (mut rows, mut reading, mut score) = (vec![], String::new(), f64::NEG_INFINITY);
        let Ok(input) = CString::new(raw) else {
            return (rows, reading, score);
        };
        let f = &self.api;
        let p = self.instance;
        unsafe {
            (f.pinyin_reset)(p);
            (f.pinyin_set_options)(self.model, opt.pinyin);
            (f.pinyin_set_double_pinyin_scheme)(self.model, 1);
            let parse = if opt.double {
                f.pinyin_parse_more_double_pinyins
            } else {
                f.pinyin_parse_more_full_pinyins
            };
            let parsed = parse(p, input.as_ptr());
            if parsed == 0
                || parsed > raw.len()
                || (repair && parsed != raw.len())
                || !(f.pinyin_guess_sentence)(p)
            {
                return (rows, reading, score);
            }
            let keys = self.syllables(raw, parsed);
            if parsed == raw.len() {
                reading = keys.last().map(|v| v.1.clone()).unwrap_or_default();
            }
            // Long input: preserve whole-sentence N-best, bound local phrase
            // enumeration to the first 24 letters on a real key boundary.
            let window = parsed > 24 && !repair;
            let end = if repair {
                parsed
            } else if window {
                raw[..parsed].trim_end_matches('\'').len()
            } else {
                0
            };
            if (f.pinyin_guess_candidates)(p, end, 1) {
                rows = self.rows(parsed, raw.len(), &keys, repair);
            }
            if window {
                let cut = keys
                    .iter()
                    .map(|v| v.0)
                    .take_while(|n| *n <= 24)
                    .last()
                    .unwrap_or(24);
                let prefix = CString::new(&raw[..cut]).expect("validated pinyin");
                (f.pinyin_reset)(p);
                let n = parse(p, prefix.as_ptr());
                if n > 0 && (f.pinyin_guess_sentence)(p) && (f.pinyin_guess_candidates)(p, 0, 1) {
                    rows.extend(
                        self.rows(n, raw.len(), &keys, false)
                            .into_iter()
                            .filter(|c| !c.native_sentence),
                    );
                }
            }
            if repair {
                if let Some(top) = rows.first() {
                    score = self.score(&top.text);
                }
            }
        }
        (rows, reading, score)
    }
    fn rows(
        &self,
        parsed: usize,
        n: usize,
        keys: &[(usize, String)],
        repair: bool,
    ) -> Vec<Candidate> {
        let f = &self.api;
        let p = self.instance;
        let mut result = vec![];
        let mut count = 0;
        unsafe {
            (f.pinyin_get_n_candidate)(p, &mut count);
            for i in 0..count.min(if repair { 3 } else { 200 }) {
                let mut ptr = null_mut();
                let mut item = null();
                let mut kind = 0;
                if !(f.pinyin_get_candidate)(p, i, &mut ptr)
                    || ptr.is_null()
                    || !(f.pinyin_get_candidate_type)(p, ptr, &mut kind)
                    || !(f.pinyin_get_candidate_string)(p, ptr, &mut item)
                    || item.is_null()
                    || repair && kind != 1
                {
                    continue;
                }
                let text = string(item);
                if text.is_empty() {
                    continue;
                }
                // Ask the parser for each normal candidate's raw end. The
                // number of Han characters is unreliable for alternate splits.
                // Do not choose add-on candidates: that mutates the model.
                let end = match kind {
                    1 => parsed,
                    2 => (f.pinyin_choose_candidate)(p, 0, ptr) as usize,
                    5 => keys.get(text.chars().count() - 1).map_or(0, |k| k.0),
                    _ => continue,
                };
                if end == 0 || end > parsed {
                    continue;
                }
                let key = if kind == 1 {
                    keys.last()
                } else {
                    keys.iter().find(|k| k.0 == end)
                };
                let py = key.map(|k| k.1.clone()).unwrap_or_default();
                let mut row = Candidate::new(text, end, py, kind == 1 && parsed == n);
                row.native_sentence = kind == 1;
                result.push(row);
            }
        }
        result
    }
    // The g_k fuzzy rule uses libpinyin. Its N-best sentences often differ
    // only in the suffix. Diversify with up to two other initial characters,
    // using a separate instance to keep candidate pointers alive.
    pub fn alternatives(
        &mut self,
        path: &[&str],
        original: &[Candidate],
        length: usize,
    ) -> Vec<Candidate> {
        let _guard = PINYIN.lock().unwrap_or_else(|e| e.into_inner());
        let f = &self.api;
        let p = self.instance;
        let mut result = vec![];
        let first = CString::new(path[..2].join("'")).expect("pinyin word");
        let reading = path.join("'");
        let full = CString::new(reading.as_bytes()).expect("pinyin sentence");
        unsafe {
            if self.prefix.is_null() {
                self.prefix = (f.pinyin_alloc_instance)(self.model);
            }
            let prefix = self.prefix;
            if prefix.is_null() {
                return result;
            }
            (f.pinyin_reset)(prefix);
            (f.pinyin_reset)(p);
            if (f.pinyin_parse_more_full_pinyins)(prefix, first.as_ptr()) != first.as_bytes().len()
                || !(f.pinyin_guess_sentence)(prefix)
                || !(f.pinyin_guess_candidates)(prefix, 0, 1)
                || (f.pinyin_parse_more_full_pinyins)(p, full.as_ptr()) != reading.len()
                || !(f.pinyin_guess_sentence)(p)
            {
                return result;
            }
            let mut count = 0;
            (f.pinyin_get_n_candidate)(prefix, &mut count);
            let mut used = vec![];
            for i in 0..count.min(128) {
                let (mut ptr, mut kind, mut item) = (null_mut(), 0, null());
                if !(f.pinyin_get_candidate)(prefix, i, &mut ptr)
                    || ptr.is_null()
                    || !(f.pinyin_get_candidate_type)(prefix, ptr, &mut kind)
                    || kind != 2
                    || !(f.pinyin_get_candidate_string)(prefix, ptr, &mut item)
                {
                    continue;
                }
                let head = string(item);
                if head.chars().count() != 1
                    || used.contains(&head)
                    || original.iter().take(3).any(|r| r.text.starts_with(&head))
                {
                    continue;
                }
                if used.len() == 2 {
                    break;
                }
                used.push(head.clone());
                (f.pinyin_clear_constraint)(p, 0);
                if (f.pinyin_choose_candidate)(p, 0, ptr) <= 0 || !(f.pinyin_guess_sentence)(p) {
                    continue;
                }
                let mut value = null_mut();
                let ok = (f.pinyin_get_sentence)(p, 0, &mut value);
                if value.is_null() {
                    continue;
                }
                let text = string(value.cast());
                (f.g_free)(value);
                if ok && text.starts_with(&head) && text.chars().count() == path.len() {
                    result.push(Candidate::new(text, length, reading.clone(), true));
                }
            }
        }
        result
    }
    fn score(&self, word: &str) -> f64 {
        let Ok(key) = CString::new(word) else {
            return f64::NEG_INFINITY;
        };
        let f = &self.api;
        let p = self.instance;
        let mut count = 0;
        let mut sum = 0.;
        unsafe {
            if !(f.pinyin_phrase_segment)(p, key.as_ptr())
                || !(f.pinyin_get_n_phrase)(p, &mut count)
            {
                return f64::NEG_INFINITY;
            }
            for i in 0..count {
                let (mut token, mut freq) = (0, 0);
                (f.pinyin_get_phrase_token)(p, i, &mut token);
                if token != 0 {
                    if !(f.pinyin_token_get_unigram_frequency)(p, token, &mut freq) {
                        return f64::NEG_INFINITY;
                    }
                    sum += ((freq as f64 + 1.) / 1e9).ln();
                }
            }
        }
        sum / word.chars().count().max(1) as f64
    }
}
impl Drop for Pinyin {
    fn drop(&mut self) {
        unsafe {
            if !self.prefix.is_null() {
                (self.api.pinyin_free_instance)(self.prefix);
            }
            if !self.instance.is_null() {
                (self.api.pinyin_free_instance)(self.instance);
            }
            (self.api.pinyin_fini)(self.model);
        }
    }
}

// Build a known, disposable legacy table. Never accept an existing directory.
#[cfg(test)]
pub(crate) fn legacy_fixture(root: &Path, dir: &Path) {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(dir).unwrap();
    let _guard = PINYIN.lock().unwrap_or_else(|e| e.into_inner());
    let runtime = root.join("engine/vendor/runtime");
    let api = PinyinApi::load(
        libraries(
            &runtime.join("lib"),
            &[
                "libpcre.so.1",
                "libdb-5.3.so",
                "libglib-2.0.so.0",
                "libpinyin.so.13.0.0",
            ],
        )
        .unwrap(),
    )
    .unwrap();
    let data = path_string(&runtime.join("data")).unwrap();
    let user = path_string(dir).unwrap();
    unsafe {
        let save = libc::dlsym(api._handles.last().unwrap().0, c"pinyin_save".as_ptr());
        assert!(!save.is_null());
        let save = std::mem::transmute::<P, unsafe extern "C" fn(P) -> bool>(save);
        let model = (api.pinyin_init)(data.as_ptr(), user.as_ptr());
        assert!(!model.is_null());
        let iter = (api.pinyin_begin_add_phrases)(model, 7);
        assert!(!iter.is_null());
        assert!((api.pinyin_iterator_add_phrase)(
            iter,
            c"醒禾试研栈".as_ptr(),
            c"xing'he'shi'yan'zhan".as_ptr(),
            100_000
        ));
        (api.pinyin_end_add_phrases)(iter);
        assert!(save(model));
        (api.pinyin_fini)(model);
    }
}
