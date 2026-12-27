// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

#[derive(Default)]
pub(super) struct Session {
    id: String,
    nonce: String,
    rev: u64,
    config: Value,
    context: Value,
    private: bool,
    mixed: bool,
    raw: String,
    cursor: usize,
    page: usize,
    offset: usize,
    selected: String,
    units: Vec<Pair>,
    rows: Vec<Row>,
}

fn normalize(s: &str, mixed: bool) -> Reply<String> {
    static NONPRINTABLE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"[\p{C}\p{Z}&&[^ ]]").unwrap());
    let text = if mixed {
        s.to_owned()
    } else {
        s.to_lowercase().replace('ü', "v")
    };
    if text.chars().count() > 128 {
        return Err("input_too_long".into());
    }
    if (mixed && NONPRINTABLE.is_match(&text))
        || (!mixed && text.chars().any(|c| !c.is_ascii_lowercase() && c != '\''))
    {
        return Err("invalid_input".into());
    }
    Ok(text)
}

fn bounded(v: &Value, max: usize) -> Reply<usize> {
    v.as_u64()
        .filter(|&n| n <= max as u64)
        .map(|n| n as usize)
        .ok_or_else(|| ARG.to_owned())
}

impl Session {
    pub(super) fn new(id: String, config: Value) -> Reply<Self> {
        Ok(Self {
            id,
            config,
            nonce: store::uuid()?,
            context: json!({"private":false,"purpose":"text","hints":0}),
            ..Default::default()
        })
    }

    fn size(&self) -> usize {
        self.config["page_size"].as_u64().unwrap() as usize
    }
    fn len(&self) -> usize {
        self.raw.chars().count()
    }
    fn last_page(&self) -> usize {
        self.rows.len().saturating_sub(1) / self.size()
    }
    fn suffix(&self, offset: usize) -> String {
        self.raw.chars().skip(offset).collect()
    }
    fn prefix(&self) -> String {
        format!("{}:{}:", self.nonce, self.rev)
    }
    fn parsed(&self) -> usize {
        let end = self.rows.iter().map(|r| r.end).max().unwrap_or(self.offset);
        if self.mixed || self.suffix(end).trim_matches('\'').is_empty() {
            self.len()
        } else {
            end
        }
    }

    // Decoding may reuse the native instance, but each session owns its
    // complete candidate list and no native pointer crosses a request boundary.
    pub(super) fn refresh(&mut self, model: &mut Model) {
        self.offset = 0;
        self.selected.clear();
        self.units.clear();
        self.decode(model);
    }

    fn decode(&mut self, model: &mut Model) {
        self.rev += 1;
        self.page = 0;
        self.rows.clear();
        model.decoder.reset();
        if let Some(legacy) = model.legacy.as_mut() {
            legacy.reset()
        }
        let remaining = self.suffix(self.offset);
        if remaining.is_empty() {
            return;
        }
        let lookup = |key: &str| {
            let mut items = if self.private {
                vec![]
            } else {
                model
                    .personal
                    .as_ref()
                    .map(|s| s.lookup(key))
                    .unwrap_or_default()
            };
            if let Some(public) = model.domain.get(key) {
                for (pair, _) in public {
                    if items.len() >= 200 {
                        break;
                    }
                    if !items.contains(pair) {
                        items.push(pair.clone());
                    }
                }
            }
            items
        };
        let settings = json!({"input":self.config});
        let decoder = if self.private {
            &mut model.decoder
        } else {
            model.legacy.as_mut().unwrap_or(&mut model.decoder)
        };
        let mut rows = if self.mixed {
            decoder.decode_with(&remaining, &settings, &lookup)
        } else {
            decoder.decode_pinyin(&remaining, &settings, &lookup)
        };
        let len = remaining.chars().count();
        rows.retain_mut(|r| {
            if !(1..=len).contains(&r.end) || r.text.is_empty() {
                return false;
            }
            r.end += self.offset;
            true
        });
        self.rows = rows;
    }

    fn page(&self, number: usize) -> Value {
        let size = self.size();
        let base = number * size;
        let items:Vec<_>=self.rows.iter().enumerate().skip(base).take(size).map(|(index,row)| {
            let full=row.end==self.len() || (!self.mixed && self.suffix(row.end).trim_matches('\'').is_empty());
            let literal=self.mixed && row.units.is_empty();
            let mut item=json!({"id":format!("{}{index}",self.prefix()),"index":index,"text":row.text,
                "kind":if full{"sentence"}else{"phrase"},
                "annotation":if literal{"原文"}else if full{"整句"}else{"词语"}});
            if self.mixed {item["input_end"]=json!(row.end);item["literal"]=json!(literal);}
            item
        }).collect();
        json!({"page":number,"page_size":size,"total":self.rows.len(),"has_previous":number>0,
               "has_next":number<self.last_page(),"items":items})
    }

    fn state(&self, model: &Model, handled: bool, commits: Vec<Value>) -> Value {
        let selected = self.selected.chars().count();
        let preedit = self.selected.clone() + &self.suffix(self.offset);
        let mut segments = vec![];
        if selected > 0 {
            segments.push(json!({"start":0,"end":selected,"kind":"selected"}));
        }
        if self.offset < self.len() {
            segments.push(json!({"start":selected,"end":preedit.chars().count(),"kind":"pinyin"}));
        }
        let preview = self
            .rows
            .first()
            .map(|r| self.selected.clone() + &r.text)
            .unwrap_or_default();
        let parsed = self.parsed();
        let effective =
            !self.private && self.config["learning"] == true && model.status()["enabled"] == true;
        json!({"api_version":"1.0","session_id":self.id,"revision":self.rev,"handled":handled,"config":self.config,
            "input":{"text":self.raw,"cursor":self.cursor,"parsed_length":parsed,"selected_length":self.offset},
            "preedit":{"text":preedit,"cursor":selected+self.cursor.saturating_sub(self.offset),"visible":!preedit.is_empty(),
                "segments":segments,"preview":preview,"unparsed":self.suffix(parsed)},
            "candidates":self.page(self.page),"commits":commits,"context":self.context,
            "composition":{"mode":if self.mixed{"mixed"}else{"pinyin"},
                "spans":if self.mixed{decoder::protocol_spans(&self.raw)}else{vec![]},
                "literal_digits":self.mixed && decoder::literal_digits(&self.raw,self.cursor)},
            "personalization":{"active":!self.private,"learning_effective":effective}})
    }

    fn context(&mut self, args: &Value, model: &mut Model) -> Reply<()> {
        let private = args
            .get("private")
            .unwrap_or(&Value::Bool(false))
            .as_bool()
            .ok_or(ARG)?;
        let hints = args
            .get("hints")
            .map(|v| bounded(v, u32::MAX as usize))
            .transpose()?
            .unwrap_or(0);
        let purpose = args.get("purpose").cloned().unwrap_or(json!("text"));
        let safe = if let Some(v) = purpose.as_str().filter(|v| !v.is_empty()) {
            matches!(
                v.to_lowercase().as_str(),
                "text" | "free_form" | "alpha" | "terminal" | "normal"
            )
        } else {
            matches!(purpose.as_i64().ok_or(ARG)?, 0 | 1 | 10)
        };
        let ctx = json!({"private":private,"purpose":purpose,"hints":hints});
        if ctx != self.context {
            self.context = ctx;
            self.private = private || !safe || hints & (1 << 11) != 0;
            self.clear(model);
        }
        Ok(())
    }

    fn clear(&mut self, model: &mut Model) {
        self.cursor = 0;
        self.raw.clear();
        self.refresh(model);
    }

    fn edit(
        &mut self,
        model: &mut Model,
        start: usize,
        end: usize,
        text: &str,
        mixed: bool,
    ) -> Reply<()> {
        if start > end {
            return Err(ARG.into());
        }
        let replacement = normalize(text, mixed)?;
        let input =
            self.raw.chars().take(start).collect::<String>() + &replacement + &self.suffix(end);
        if input.chars().count() > 128 {
            return Err("input_too_long".into());
        }
        self.cursor = start + replacement.chars().count();
        self.raw = input;
        self.mixed = mixed;
        self.refresh(model);
        Ok(())
    }

    fn learn(&self, model: &mut Model, eligible: bool) -> Value {
        let reason = if self.private {
            "sensitive_context"
        } else if !eligible {
            "not_eligible"
        } else if self.config["learning"] != true {
            "session_learning_disabled"
        } else if model.personal.is_none() {
            "store_unavailable"
        } else if model.status()["enabled"] != true {
            "learning_disabled"
        } else if self.units.is_empty() {
            "incomplete_or_ambiguous_reading"
        } else {
            ""
        };
        if !reason.is_empty() {
            return json!({"recorded":false,"reason":reason});
        }
        let store = model.personal.as_mut().unwrap();
        let units = if self.mixed {
            self.units.clone()
        } else {
            vec![(
                self.selected.clone(),
                self.units
                    .iter()
                    .map(|u| u.1.as_str())
                    .collect::<Vec<_>>()
                    .join("'"),
            )]
        };
        // A single commit has a single on-disk transaction, even for mixed
        // compositions with several independently eligible pinyin fragments.
        let flags = match store.learn_recorded(&units) {
            Ok(flags) => flags,
            Err(e) => {
                return json!({"recorded":false,"reason":"storage_or_reading_error","error":e})
            }
        };
        let recorded = flags.contains(&true);
        let mut segments: Vec<_> = flags.into_iter().map(|learned| {
            json!({"recorded":learned,"reason":if learned{"learned"}else{"storage_or_reading_error"}})
        }).collect();
        if self.mixed {
            json!({"recorded":recorded,"reason":"converted_pinyin_fragments_only","segments":segments})
        } else {
            segments.remove(0)
        }
    }

    fn finish(&mut self, model: &mut Model, index: Option<usize>) -> Value {
        let eligible = index.is_some() && !self.private && (!self.mixed || !self.units.is_empty());
        let event = json!({"text":self.selected.clone()+&self.suffix(self.offset),"input":self.raw,
            "candidate_id":index.map(|i|format!("{}{i}",self.prefix())),
            "source":if index.is_some(){"candidate"}else{"literal"},"learning_eligible":eligible,
            "event_id":format!("{}:commit:{}",self.nonce,self.rev),"learning":self.learn(model,eligible)});
        self.clear(model);
        self.state(model, true, vec![event])
    }

    fn select(&mut self, model: &mut Model, index: usize) -> Reply {
        let row = self.rows.get(index).ok_or("invalid_candidate")?;
        self.selected.push_str(&row.text);
        self.units.extend(row.units.clone());
        self.offset = row.end;
        self.cursor = self.offset;
        if self.offset == self.len()
            || (!self.mixed && self.suffix(self.offset).trim_matches('\'').is_empty())
        {
            self.offset = self.len();
            return Ok(self.finish(model, Some(index)));
        }
        self.decode(model);
        Ok(self.state(model, true, vec![]))
    }

    fn key(&mut self, model: &mut Model, key: &str) -> Reply {
        let mut handled = true;
        let len = self.len();
        let digit = matches!(key.as_bytes(), [b'1'..=b'9']);
        let c = key.chars().next().filter(|_| key.chars().count() == 1);
        if c.is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, 'ü' | 'Ü' | '\''))
            || (self.mixed
                && c.is_some_and(|c| !c.is_control() && c != ' ')
                && (!digit || decoder::literal_digits(&self.raw, self.cursor)))
        {
            self.edit(model, self.cursor, self.cursor, key, self.mixed)?;
        } else if len == 0 {
            handled = false;
        } else {
            match key {
                "Escape" => self.clear(model),
                "BackSpace" => self.edit(
                    model,
                    self.cursor.saturating_sub(1),
                    self.cursor,
                    "",
                    self.mixed,
                )?,
                "Delete" => self.edit(
                    model,
                    self.cursor,
                    (self.cursor + 1).min(len),
                    "",
                    self.mixed,
                )?,
                "Left" | "Right" | "Home" | "End" => {
                    self.cursor = match key {
                        "Left" => self.cursor.saturating_sub(1),
                        "Right" => (self.cursor + 1).min(len),
                        "Home" => 0,
                        _ => len,
                    };
                    self.refresh(model);
                }
                "Page_Up" | "Page_Down" if !self.rows.is_empty() => {
                    self.page = if key == "Page_Up" {
                        self.page.saturating_sub(1)
                    } else {
                        (self.page + 1).min(self.last_page())
                    };
                }
                "Return" => return Ok(self.finish(model, None)),
                "space" | " " if !self.rows.is_empty() => {
                    return self.select(model, self.page * self.size())
                }
                _ if digit => {
                    let slot = (key.as_bytes()[0] - b'1') as usize;
                    let index = self.page * self.size() + slot;
                    if slot < self.size() && index < self.rows.len() {
                        return self.select(model, index);
                    }
                    handled = false;
                }
                _ => handled = false,
            }
        }
        Ok(self.state(model, handled, vec![]))
    }

    pub(super) fn call(&mut self, op: &str, args: &Value, model: &mut Model) -> Reply {
        let text = || args["text"].as_str().ok_or(ARG);
        match op {
            "state" => {}
            "reset" => self.clear(model),
            "set_context" => self.context(args, model)?,
            "configure" => {
                let next = configure(
                    self.config.clone(),
                    args.get("patch").ok_or(ARG)?,
                    &mut model.personal,
                )?;
                if next != self.config {
                    self.config = next;
                    self.refresh(model);
                }
            }
            "set_input" | "set_composition" => {
                let mixed = op == "set_composition";
                let raw = normalize(text()?, mixed)?;
                let length = raw.chars().count();
                self.cursor = if args["cursor"].is_null() {
                    length
                } else {
                    bounded(&args["cursor"], length)?
                };
                self.raw = raw;
                self.mixed = mixed;
                self.refresh(model);
            }
            "input" | "input_text" => self.edit(
                model,
                self.cursor,
                self.cursor,
                text()?,
                self.mixed || op == "input_text",
            )?,
            "edit" => {
                let start = bounded(&args["start"], self.len())?;
                let end = bounded(&args["end"], self.len())?;
                let replacement = if args.get("text").is_none() {
                    ""
                } else {
                    text()?
                };
                self.edit(model, start, end, replacement, self.mixed)?;
            }
            "candidates" => {
                let page = if args["page"].is_null() {
                    self.page
                } else {
                    bounded(&args["page"], self.last_page())?
                };
                return Ok(self.page(page));
            }
            "select" => {
                let id = args
                    .get("candidate_id")
                    .ok_or(ARG)?
                    .as_str()
                    .and_then(|s| s.strip_prefix(&self.prefix()))
                    .ok_or("stale_candidate")?;
                let index = id
                    .parse::<usize>()
                    .ok()
                    .filter(|n| n.to_string() == id)
                    .ok_or("invalid_candidate")?;
                return self.select(model, index);
            }
            "commit" => {
                let mode = match args.get("mode") {
                    None => "best",
                    Some(v) => v.as_str().ok_or(ARG)?,
                };
                if !matches!(mode, "best" | "literal") {
                    return Err(ARG.into());
                }
                if self.raw.is_empty() {
                    return Ok(self.state(model, false, vec![]));
                }
                if mode == "literal" {
                    return Ok(self.finish(model, None));
                }
                if self.rows.is_empty() || self.parsed() != self.len() {
                    return Err("incomplete_input".into());
                }
                return self.select(model, 0);
            }
            "key" => return self.key(model, args["key"].as_str().ok_or(ARG)?),
            _ => return Err("unknown_operation".into()),
        }
        Ok(self.state(model, true, vec![]))
    }
}
