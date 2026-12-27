// SPDX-License-Identifier: GPL-3.0-or-later
//! Input state is scoped to one IBus context. The main loop serializes all events.
use crate::{
    decoder::{self, Decoder, Row},
    keys,
    store::{self, Store},
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const SHIFT: u32 = 1;
const CONTROL: u32 = 4;
const RELEASE: u32 = 1 << 30;
const SHORTCUT: u32 = CONTROL | 8 | 32 | 64 | 128 | (15 << 26);
pub struct Core {
    pub settings: Value,
    pub config_path: PathBuf,
    pub data_dir: PathBuf,
    pub version: u64,
    pub decoder: Decoder,
    pub store: Store,
}
impl Core {
    pub fn new(root: &Path, config_path: PathBuf, data_dir: PathBuf) -> Result<Self, String> {
        let settings = store::load_settings(&config_path)?;
        let decoder = Decoder::new(root)?;
        let mut store = Store::new(&data_dir);
        if store
            .set_learning(settings["input"]["learning"] == true)
            .is_err()
        {
            eprintln!("Personal store unavailable, using base vocabulary");
        }
        Ok(Self {
            settings,
            decoder,
            store,
            version: 1,
            config_path,
            data_dir,
        })
    }
    pub fn view(&self) -> Value {
        let mut config = self.settings["input"].clone();
        if let Some(input) = config.as_object_mut() {
            input.remove("prediction");
            input.remove("shift_toggle");
        }
        json!({"settings":self.settings,"revision":self.version,"engine_config":config,
          "capabilities":store::capabilities(),"config_path":self.config_path,
          "data_dir":self.data_dir,"backend":"rust-libime","deterministic":false,"candidate_presentation":"custom"})
    }
    pub fn apply(&mut self, input: &Value) -> Result<(), String> {
        let next = store::save_settings(&self.config_path, input)?;
        let enable = next["input"]["learning"] == true;
        if enable != (self.settings["input"]["learning"] == true) {
            if let Err(error) = self.store.set_learning(enable) {
                store::save_settings(&self.config_path, &self.settings)?;
                return Err(error);
            }
        }
        self.settings = next;
        self.decoder.reset();
        self.version += 1;
        Ok(())
    }
    fn page_size(&self) -> usize {
        self.settings["input"]["page_size"]
            .as_u64()
            .unwrap_or(5)
            .clamp(1, 9) as usize
    }
}
#[derive(Default)]
pub struct Context {
    pub id: String,
    pub revision: u64,
    pub enabled: bool,
    pub focused: bool,
    pub english: bool,
    purpose: u32,
    hints: u32,
    raw: String,
    cursor: usize,
    rows: Vec<Row>,
    serial: u64,
    selected: usize,
    literal: bool,
    rect: Value,
    predicting: bool,
    history: Vec<String>,
    shift_tap: bool,
    pairs: HashSet<char>,
    error: &'static str,
    pub commits: Vec<String>,
    pub state: Value,
}
impl Context {
    pub fn new(id: String) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }
    pub fn blocked(&self) -> bool {
        matches!(self.purpose, 2..=4 | 8 | 9)
    }
    fn personal(&self) -> bool {
        matches!(self.purpose, 0 | 1 | 10) && self.hints & 2048 == 0
    }
    fn available(&self) -> bool {
        self.enabled && self.focused && !self.blocked()
    }
    fn clear(&mut self) {
        self.raw.clear();
        self.rows.clear();
        self.cursor = 0;
        self.selected = 0;
        self.predicting = false;
        self.literal = false;
        self.error = "";
    }
    pub fn reset(&mut self, core: &mut Core) {
        self.clear();
        self.shift_tap = false;
        self.history.clear();
        self.pairs.clear();
        core.decoder.reset();
    }
    pub fn focus(&mut self, core: &mut Core, on: bool) {
        self.focused = on;
        if !on {
            self.rect = Value::Null;
        }
        self.reset(core)
    }
    pub fn content(&mut self, core: &mut Core, purpose: u32, hints: u32) {
        if (self.purpose, self.hints) != (purpose, hints) {
            self.reset(core);
            self.purpose = purpose;
            self.hints = hints;
        }
    }
    pub fn caret(&mut self, x: i32, y: i32, w: i32, h: i32) -> bool {
        let next =
            json!({"x":x,"y":y,"width":w.max(0),"height":h.max(0),"coordinate_space":"screen"});
        if next == self.rect {
            return false;
        }
        self.rect = next;
        true
    }
    fn prefix(&self) -> String {
        format!("{}:{}:", self.id, self.serial)
    }
    pub fn snapshot(&mut self, core: &Core) {
        let visible = self.available() && !self.english;
        let size = core.page_size();
        let preedit = if visible { self.raw.as_str() } else { "" };
        let prefix = self.prefix();
        let rows = if !visible {
            vec![]
        } else if self.state["candidates"]
            .as_array()
            .and_then(|r| r.first())
            .and_then(|r| r["id"].as_str())
            .is_some_and(|s| s.starts_with(&prefix))
            && !self.rows.is_empty()
        {
            match self.state["candidates"].take() {
                Value::Array(v) => v,
                _ => vec![],
            }
        } else {
            self.rows
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    json!({"id":format!("{prefix}{i}"),
                "index":i,"text":r.text,"annotation":""})
                })
                .collect()
        };
        self.state = json!({"schema_version":1,"context_id":self.id,"revision":self.revision,
            "configuration_revision":core.version,"candidate_presentation":"custom",
            "focused":self.focused,"enabled":self.enabled,"mode":if self.english {"en"}else{"zh"},
            "purpose":self.purpose,"hints":self.hints,"private":matches!(self.purpose,8|9),
            "direct_input":self.blocked(),"backend":"rust-libime","deterministic":false,"error":self.error,
            "cursor_rect":self.rect,"preedit":{"text":preedit,"cursor":if visible{self.cursor}else{0},"visible":!preedit.is_empty()},
            "candidate_visible":!rows.is_empty(),"literal_digits":visible&&self.literal,
            "selected_index":self.selected,"page_start":self.selected/size*size,"page_size":size,
            "page_count":rows.len().div_ceil(size),"status":"中文输入"});
        self.state["candidates"] = Value::Array(rows);
    }
    fn convert(&mut self, core: &mut Core) {
        if self.raw.is_empty() {
            self.clear();
            core.decoder.reset();
            return;
        }
        self.serial += 1;
        self.selected = 0;
        self.error = "";
        self.predicting = false;
        self.literal = decoder::literal_digits(&self.raw, self.cursor);
        let personal = self.personal();
        core.decoder.reuse_fragments(personal);
        let store = &core.store;
        self.rows = core.decoder.decode_with(&self.raw, &core.settings, &|key| {
            if personal {
                store.lookup(key)
            } else {
                vec![]
            }
        });
        let length = self.raw.chars().count();
        self.rows.retain(|r| {
            !r.text.is_empty() && !r.text.contains('\0') && r.end > 0 && r.end <= length
        });
        self.rows.truncate(200);
    }
    fn commit_raw(&mut self, core: &mut Core) {
        if !self.raw.is_empty() {
            self.commits.push(std::mem::take(&mut self.raw));
        }
        self.clear();
        core.decoder.reset();
    }
    fn select(&mut self, core: &mut Core, i: usize, suggest: bool) -> bool {
        if !self.available() || i >= self.rows.len() {
            return false;
        }
        let Row { text, end, units } = self.rows.swap_remove(i);
        if self.personal()
            && core.settings["input"]["learning"] == true
            && !units.is_empty()
            && core.store.learn(&units).is_err()
        {
            eprintln!("Personal learning skipped");
        }
        self.commits.push(text.clone());
        self.raw = self.raw.chars().skip(end).collect();
        self.cursor = 0;
        self.convert(core);
        if suggest
            && self.raw.is_empty()
            && self.personal()
            && core.settings["input"]["prediction"] == true
        {
            if self.history.len() == 2 {
                self.history.remove(0);
            }
            self.history.push(text);
            self.rows = core
                .decoder
                .predict(&self.history, 10)
                .into_iter()
                .filter(|s| !s.is_empty() && !s.contains('\0'))
                .take(10)
                .map(|text| Row {
                    text,
                    end: 0,
                    units: vec![],
                })
                .collect();
            self.serial += 1;
            self.predicting = !self.rows.is_empty();
        }
        true
    }
    pub fn action(&mut self, core: &mut Core, rev: u64, op: &str, arg: &str) -> bool {
        if !self.available() || rev != self.revision {
            return false;
        }
        match op {
            "select" => {
                let Some(index) = arg
                    .strip_prefix(&self.prefix())
                    .and_then(|s| s.parse::<usize>().ok())
                else {
                    return false;
                };
                if self.state["candidates"]
                    .get(index)
                    .and_then(|row| row["id"].as_str())
                    != Some(arg)
                {
                    return false;
                }
                self.select(core, index, true)
            }
            "page" if !self.rows.is_empty() && matches!(arg, "-1" | "1" | "+1") => {
                let n = core.page_size();
                self.selected = if arg == "-1" {
                    self.selected.saturating_sub(n)
                } else {
                    (self.selected + n).min(self.rows.len() - 1)
                };
                true
            }
            "mode" if matches!(arg, "zh" | "en") => {
                self.reset(core);
                self.english = arg == "en";
                true
            }
            _ => false,
        }
    }
    fn punctuation(&mut self, core: &Core, key: char) -> Option<&'static str> {
        if core.settings["punctuation"]["chinese"] != true {
            return None;
        }
        let pair = match key {
            '"' => ("“", "”"),
            '\'' => ("‘", "’"),
            '(' => ("（", "）"),
            '[' => ("【", "】"),
            '{' => ("｛", "｝"),
            '<' => ("《", "》"),
            _ => {
                return Some(match key {
                    ')' => "）",
                    ']' => "】",
                    '}' => "｝",
                    '>' => "》",
                    ',' => "，",
                    '.' => "。",
                    '?' => "？",
                    '!' => "！",
                    ':' => "：",
                    ';' => "；",
                    '\\' | '/' => "、",
                    '-' => "－",
                    '_' => "——",
                    '~' => "～",
                    '@' => "＠",
                    '#' => "＃",
                    '$' => "￥",
                    '%' => "％",
                    '^' => "……",
                    '&' => "＆",
                    '*' => "＊",
                    '+' => "＋",
                    '=' => "＝",
                    '|' => "｜",
                    '\x60' => "｀",
                    _ => return None,
                })
            }
        };
        if core.settings["punctuation"]["use_full_width_pairs"] == true && !self.pairs.insert(key) {
            self.pairs.remove(&key);
            Some(pair.1)
        } else {
            Some(pair.0)
        }
    }
    // Product key events are printable ASCII. Text offsets are still Unicode
    // character positions, including the suffix after a partial selection.
    fn offset(&self) -> usize {
        self.raw
            .char_indices()
            .nth(self.cursor)
            .map_or(self.raw.len(), |(n, _)| n)
    }
    pub fn insert(&mut self, core: &mut Core, c: char) {
        if self.raw.chars().count() >= 128 {
            self.error = "composition-limit-128";
            return;
        }
        self.raw.insert(self.offset(), c);
        self.cursor += 1;
        self.convert(core)
    }
    /// (consumed by IME, publish a new revision). A key may cancel preedit
    /// and still have to reach the application.
    pub fn key(&mut self, core: &mut Core, k: u32, m: u32) -> (bool, bool) {
        if !self.available() {
            return (false, false);
        }
        let release = m & RELEASE != 0;
        let shift = matches!(k, 0xffe1 | 0xffe2);
        if core.settings["input"]["shift_toggle"] != false {
            let tap = shift && m & SHORTCUT == 0 && (release || m & SHIFT == 0);
            let switch = release && tap && self.shift_tap;
            self.shift_tap = !release && tap;
            if switch {
                self.commit_raw(core);
                self.reset(core);
                self.english = !self.english;
                return (false, true);
            }
        }
        if release {
            return (false, false);
        }
        let dismissed = self.predicting;
        if self.predicting && m & (SHIFT | SHORTCUT) == 0 {
            if k == 0xff1b {
                self.clear();
                return (true, true);
            }
            if (49..=57).contains(&k) {
                let size = core.page_size();
                let pos = k as usize - 49;
                if pos < size && self.select(core, self.selected / size * size + pos, true) {
                    return (true, true);
                }
            }
        }
        if self.predicting
            && (!matches!(k, 0xff52 | 0xff54 | 0xff55 | 0xff56) || m & (SHIFT | SHORTCUT) != 0)
        {
            self.clear();
            if !(97..=122).contains(&k) {
                self.history.clear()
            }
        }
        if k == 32 && m & (SHORTCUT | SHIFT) == CONTROL {
            self.reset(core);
            self.english = !self.english;
            return (true, true);
        }
        if m & SHORTCUT != 0 {
            let dirty = !self.raw.is_empty();
            if dirty {
                self.reset(core)
            }
            return (false, dirty || dismissed);
        }
        if self.english {
            return (false, dismissed);
        }
        if matches!(k, 0xff51 | 0xff53 | 0xff50 | 0xff57 | 0xff09) {
            self.pairs.clear();
        }
        let composing = !self.raw.is_empty();
        let literal = self.literal
            || ((49..=57).contains(&k) && self.rows.iter().all(|r| r.text == self.raw));
        let commit = if core.settings["shortcuts"]["commit_raw"] == "KP_Enter" {
            0xff8d
        } else {
            0xff0d
        };
        let decision = keys::sime_route_key_v2(
            k,
            m & SHIFT != 0,
            commit,
            composing || self.predicting,
            literal,
            self.selected as u32,
            core.page_size() as u32,
            self.rows.len() as u32,
        );
        match decision {
            1 => self.commit_raw(core),
            2 => {
                self.reset(core);
                return (false, true);
            }
            n if n < 0 => {
                let accepted = self.select(core, (-1 - n) as usize, true);
                return (accepted, accepted);
            }
            n if n >= 256 => self.selected = (n - 256) as usize,
            0 if !composing => return (false, dismissed),
            0 => {
                let len = self.raw.chars().count();
                match k {
                    0xff1b => self.reset(core),
                    32 => {
                        if !self.select(core, self.selected, true) {
                            self.commit_raw(core)
                        }
                    }
                    0xff09 => {
                        self.reset(core);
                        return (false, true);
                    }
                    0xff08 | 0xffff => {
                        if k == 0xff08 && self.cursor > 0 {
                            self.cursor -= 1;
                            self.raw.remove(self.offset());
                        } else if k == 0xffff && self.cursor < len {
                            self.raw.remove(self.offset());
                        }
                        self.convert(core);
                    }
                    0xff50 | 0xff51 | 0xff53 | 0xff57 => {
                        self.cursor = match k {
                            0xff50 => 0,
                            0xff51 => self.cursor.saturating_sub(1),
                            0xff53 => (self.cursor + 1).min(len),
                            _ => len,
                        };
                        self.literal = decoder::literal_digits(&self.raw, self.cursor);
                    }
                    _ => return (false, dismissed),
                }
            }
            n => {
                let ch = n as u8 as char;
                if k != 0xffae
                    && ".,?!".contains(ch)
                    && self.cursor == self.raw.len()
                    && self.raw.bytes().all(|x| x.is_ascii_lowercase() || x == 39)
                    && self.rows.iter().any(|r| r.text != self.raw)
                {
                    while !self.raw.is_empty() {
                        if !self.select(core, self.selected, false) {
                            self.commit_raw(core);
                            break;
                        }
                    }
                    let suffix = self
                        .punctuation(core, ch)
                        .map(str::to_owned)
                        .unwrap_or_else(|| ch.to_string());
                    self.commits.push(suffix);
                    self.history.clear()
                } else if !composing && ch.is_ascii_punctuation() {
                    if let Some(text) = self.punctuation(core, ch) {
                        self.commits.push(text.into());
                    } else {
                        return (false, dismissed);
                    }
                } else {
                    self.insert(core, ch)
                }
            }
        }
        (true, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn setup() -> (Temp, Core, Context) {
        let uid = std::fs::read_to_string("/proc/sys/kernel/random/uuid").unwrap();
        let t = Temp(std::env::temp_dir().join(uid.trim()));
        std::fs::create_dir(&t.0).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut core = Core::new(root, t.0.join("config.json"), t.0.join("data")).unwrap();
        let mut c = Context::new("test".into());
        c.enabled = true;
        c.focus(&mut core, true);
        (t, core, c)
    }
    fn key(c: &mut Context, core: &mut Core, key: u32, mask: u32) -> bool {
        let (handled, changed) = c.key(core, key, mask);
        if changed {
            c.revision += 1;
            c.snapshot(core)
        }
        handled
    }
    fn type_text(c: &mut Context, core: &mut Core, text: &str) {
        for b in text.bytes() {
            assert!(key(c, core, b as u32, 0));
        }
    }
    #[test]
    fn revisions_paging_and_partial_commits() {
        let (_tmp, mut core, mut c) = setup();
        type_text(&mut c, &mut core, "ni");
        let old = c.state["candidates"][0]["id"].as_str().unwrap().to_owned();
        let rev = c.revision;
        assert!(key(&mut c, &mut core, 0xff56, 0));
        assert_eq!(c.state["page_start"], 5);
        assert_eq!(c.state["candidates"][0]["id"], old);
        assert!(!c.action(&mut core, rev, "select", &old));
        let wanted = c.state["candidates"][6]["text"].clone();
        type_text(&mut c, &mut core, "2");
        assert_eq!(c.commits.pop().unwrap(), wanted);
        type_text(&mut c, &mut core, "nihaoAPI2shijie");
        assert!(!c.action(&mut core, c.revision, "select", &old));
        let first = c.state["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["text"] == "你好")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(c.action(&mut core, c.revision, "select", &first));
        assert_eq!(c.raw, "API2shijie");
        type_text(&mut c, &mut core, " ");
        assert_eq!(c.commits, ["你好", "API2世界"]);
    }
    #[test]
    fn privacy_and_personalization() {
        let (_tmp, mut core, mut c) = setup();
        let mut settings = core.settings.clone();
        settings["input"]["learning"] = json!(true);
        core.apply(&settings).unwrap();
        for purpose in [8, 9, 2, 3, 4] {
            type_text(&mut c, &mut core, "nihao");
            c.content(&mut core, purpose, 0);
            c.snapshot(&core);
            assert_eq!(c.state["candidates"], json!([]));
            assert_eq!(c.state["preedit"]["text"], "");
            assert!(!key(&mut c, &mut core, 110, 0));
            c.content(&mut core, 0, 0);
        }
        c.content(&mut core, 0, 2048);
        type_text(&mut c, &mut core, "nihao ");
        assert_eq!(core.store.status()["entries"], 0);
        c.content(&mut core, 0, 0);
        type_text(&mut c, &mut core, "nihao ");
        assert!(core.store.status()["entries"].as_u64().unwrap() > 0);
        c.focus(&mut core, false);
        assert!(!key(&mut c, &mut core, 110, 0));
        assert!(c.history.is_empty() && c.rows.is_empty());
    }
    #[test]
    fn editing_shortcuts_and_chinese_punctuation() {
        let (_tmp, mut core, mut c) = setup();
        type_text(&mut c, &mut core, "nihao,");
        assert_eq!(c.commits, ["你好", "，"]);
        type_text(&mut c, &mut core, "niho");
        assert!(key(&mut c, &mut core, 0xff51, 0));
        type_text(&mut c, &mut core, "a");
        assert_eq!(c.raw, "nihao");
        assert!(key(&mut c, &mut core, 0xff0d, 0));
        assert_eq!(c.commits.last().unwrap(), "nihao");
        assert!(key(&mut c, &mut core, 32, CONTROL));
        assert!(!key(&mut c, &mut core, 110, 0));
        assert!(!key(&mut c, &mut core, 0xffe1, 0));
        assert!(!key(&mut c, &mut core, 0xffe1, SHIFT | RELEASE));
        assert!(!c.english);
        type_text(&mut c, &mut core, "woyongdockerbushu ");
        assert_eq!(c.commits.last().unwrap(), "我用Docker部署");
    }
}
