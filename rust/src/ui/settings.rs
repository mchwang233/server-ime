// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings are a draft until the service accepts and persists the full object.
//! Keep unknown fields intact. Closing this window must leave IBus running.
use super::ffi::*;
use crate::store;
use serde_json::{json, Value};
use std::cell::RefCell;

thread_local! {
    static FORM: RefCell<Option<Form>> = const { RefCell::new(None) };
}

struct Form {
    window: Ptr,
    status: Ptr,
    draft: Value,
    fields: Vec<(&'static str, Field)>,
    punctuation: Ptr,
    pairs: Ptr,
    preview: Ptr,
}

enum Field {
    Check(Ptr),
    Number(Ptr, bool),
    Choice(Ptr, &'static str, &'static str),
    Rules(Vec<(String, Ptr)>),
}

impl Field {
    unsafe fn read(&self) -> Value {
        match self {
            Self::Check(w) => json!(gtk_toggle_button_get_active(*w) != 0),
            Self::Number(w, decimal) => {
                let n = gtk_spin_button_get_value(*w);
                if *decimal {
                    json!((10. * n).round() / 10.)
                } else {
                    json!(n.round() as i64)
                }
            }
            Self::Choice(w, a, b) => json!(if gtk_combo_box_get_active(*w) == 1 {
                b
            } else {
                a
            }),
            Self::Rules(items) => items
                .iter()
                .filter(|(_, w)| gtk_toggle_button_get_active(*w) != 0)
                .map(|(name, _)| Value::String(name.clone()))
                .collect(),
        }
    }

    unsafe fn set(&self, value: &Value) {
        match self {
            Self::Check(w) => gtk_toggle_button_set_active(*w, (value == true) as i32),
            Self::Number(w, _) => gtk_spin_button_set_value(*w, value.as_f64().unwrap_or(0.)),
            Self::Choice(w, _, b) => gtk_combo_box_set_active(*w, (value == *b) as i32),
            Self::Rules(items) => {
                for (name, w) in items {
                    let selected = value
                        .as_array()
                        .is_some_and(|list| list.iter().any(|item| item == name));
                    gtk_toggle_button_set_active(*w, selected as i32);
                }
            }
        }
    }
}

unsafe fn add(box_: Ptr, child: Ptr) {
    gtk_box_pack_start(box_, child, 0, 1, 0);
}

unsafe fn label(parent: Ptr, text: &str) -> Ptr {
    let w = gtk_label_new(cstr(text).as_ptr());
    gtk_label_set_xalign(w, 0.);
    gtk_label_set_line_wrap(w, 1);
    add(parent, w);
    w
}

unsafe fn heading(parent: Ptr, text: &str) {
    let w = label(parent, "");
    gtk_label_set_markup(
        w,
        cstr(&format!(
            "<span size=\"large\" weight=\"bold\">{text}</span>"
        ))
        .as_ptr(),
    );
}

unsafe fn row(parent: Ptr, name: &str, control: Ptr) {
    let line = gtk_box_new(0, 12);
    let caption = label(line, name);
    gtk_widget_set_size_request(caption, 176, -1);
    add(line, control);
    add(parent, line);
}

impl Form {
    unsafe fn check(&mut self, parent: Ptr, key: &'static str, caption: &str) -> Ptr {
        let w = gtk_check_button_new_with_label(cstr(caption).as_ptr());
        add(parent, w);
        self.fields.push((key, Field::Check(w)));
        w
    }

    unsafe fn number(
        &mut self,
        parent: Ptr,
        key: &'static str,
        caption: &str,
        low: f64,
        high: f64,
        step: f64,
    ) {
        let w = gtk_spin_button_new_with_range(low, high, step);
        row(parent, caption, w);
        self.fields.push((key, Field::Number(w, step < 1.)));
    }

    unsafe fn choice(
        &mut self,
        parent: Ptr,
        key: &'static str,
        caption: &str,
        labels: [&str; 2],
        values: [&'static str; 2],
    ) {
        let w = gtk_combo_box_text_new();
        for text in labels {
            gtk_combo_box_text_append_text(w, cstr(text).as_ptr());
        }
        row(parent, caption, w);
        self.fields
            .push((key, Field::Choice(w, values[0], values[1])));
    }

    unsafe fn rules(&mut self, parent: Ptr, key: &'static str, catalog: &Value, fuzzy: bool) {
        let grid = gtk_grid_new();
        gtk_grid_set_column_spacing(grid, 18);
        gtk_grid_set_row_spacing(grid, 4);
        let mut rules = Vec::new();
        for (i, name) in catalog
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .enumerate()
        {
            let text = match name {
                "transpose" => "相邻字母错位".to_owned(),
                "delete" => "多打字母".to_owned(),
                "insert" => "漏打字母".to_owned(),
                "substitute" => "错打字母".to_owned(),
                _ => name.replace('_', if fuzzy { " ↔ " } else { " → " }),
            };
            let w = gtk_check_button_new_with_label(cstr(&text).as_ptr());
            gtk_grid_attach(grid, w, (i % 4) as i32, (i / 4) as i32, 1, 1);
            rules.push((name.to_owned(), w));
        }
        add(parent, grid);
        self.fields.push((key, Field::Rules(rules)));
    }

    unsafe fn new() -> Self {
        let window = gtk_window_new(0);
        gtk_window_set_title(window, c"服务器输入法设置".as_ptr());
        let mut screen = Rect::default();
        gdk_screen_get_monitor_geometry(gdk_screen_get_default(), 0, &mut screen);
        gtk_window_set_default_size(
            window,
            (screen.w - 32).clamp(320, 720),
            (screen.h - 56).clamp(300, 760),
        );
        connect(window, c"destroy", destroyed as *const (), NIL);
        let outer = gtk_box_new(1, 8);
        gtk_container_add(window, outer);
        gtk_container_set_border_width(outer, 14);
        heading(outer, "服务器输入法设置");
        let scroll = gtk_scrolled_window_new(NIL, NIL);
        gtk_box_pack_start(outer, scroll, 1, 1, 0);
        let body = gtk_box_new(1, 8);
        gtk_container_set_border_width(body, 10);
        gtk_container_add(scroll, body);

        let status = label(outer, "");
        let footer = gtk_box_new(0, 8);
        add(outer, footer);
        for (i, text) in [c"恢复默认", c"保存", c"关闭"].into_iter().enumerate() {
            let button = gtk_button_new_with_label(text.as_ptr());
            if i == 1 {
                gtk_style_context_add_class(
                    gtk_widget_get_style_context(button),
                    c"suggested-action".as_ptr(),
                );
            }
            connect(button, c"clicked", clicked as *const (), i as Ptr);
            add(footer, button);
        }
        let mut form = Self {
            window,
            status,
            draft: Value::Null,
            fields: Vec::new(),
            punctuation: NIL,
            pairs: NIL,
            preview: NIL,
        };
        let caps = store::capabilities();

        heading(body, "输入");
        form.choice(
            body,
            "/input/schema",
            "输入方案",
            ["全拼", "自然码双拼"],
            ["full_pinyin", "double_pinyin"],
        );
        form.number(body, "/input/page_size", "每页候选数", 1., 9., 1.);
        form.check(body, "/input/incomplete", "允许只输入声母查找候选词");
        form.check(
            body,
            "/input/shift_toggle",
            "单按 Shift 切换中英文，输入中的拼音会原样上屏",
        );
        form.check(body, "/input/prediction", "上屏后联想下一个词");
        form.check(
            body,
            "/input/learning",
            "学习个人输入习惯，保存在本机个人词库",
        );

        heading(body, "候选面板");
        form.choice(
            body,
            "/panel/layout",
            "候选排列",
            ["横排", "竖排"],
            ["horizontal", "vertical"],
        );
        form.number(body, "/panel/font_scale", "字号缩放倍数", 0.8, 3., 0.1);
        form.number(body, "/panel/max_visible", "横排可见候选数", 1., 9., 1.);
        form.number(body, "/panel/edge_margin", "屏幕边距（像素）", 0., 64., 1.);
        form.check(body, "/panel/show_page_info", "显示页码");
        form.check(body, "/panel/show_hints", "显示快捷键提示");

        heading(body, "标点");
        form.punctuation = form.check(body, "/punctuation/chinese", "使用中文标点");
        form.pairs = form.check(
            body,
            "/punctuation/use_full_width_pairs",
            "自动配对引号、括号和书名号",
        );
        form.preview = label(body, "");
        for w in [form.punctuation, form.pairs] {
            connect(w, c"toggled", preview as *const (), NIL);
        }

        heading(body, "模糊音和拼音纠错");
        label(
            body,
            "启用后可勾选需要的规则。留空时，该组所有规则都会生效。",
        );
        form.check(body, "/input/fuzzy/enabled", "启用模糊音");
        form.rules(body, "/input/fuzzy/rules", &caps["fuzzy_rules"], true);
        form.check(body, "/input/correction/enabled", "启用拼音纠错");
        form.rules(
            body,
            "/input/correction/rules",
            &caps["correction_rules"],
            false,
        );

        heading(body, "快捷键");
        form.choice(
            body,
            "/shortcuts/commit_raw",
            "提交原始拼音",
            ["回车", "小键盘回车"],
            ["Return", "KP_Enter"],
        );
        label(
            body,
            "Ctrl + 空格 切换中英文　　数字 1–9 选词　　↑ ↓ 移动高亮",
        );
        label(
            body,
            "Page Up / Page Down 翻页　　Esc 取消输入　　Tab 切换焦点",
        );
        let engine = caps["backend"].as_str().unwrap_or_default();
        let version = caps["backend_version"].as_str().unwrap_or_default();
        label(
            body,
            &format!("输入引擎　{engine} {version}　　保存后立即应用设置"),
        );
        form
    }

    unsafe fn fill(&mut self, settings: &Value) {
        self.draft = settings.clone();
        for (key, field) in &self.fields {
            if let Some(value) = settings.pointer(key) {
                field.set(value);
            }
        }
        self.update_preview();
    }

    unsafe fn collect(&self) -> Value {
        let mut value = self.draft.clone();
        for (key, field) in &self.fields {
            if let Some(slot) = value.pointer_mut(key) {
                *slot = field.read();
            }
        }
        if value["input"]["schema"] == "double_pinyin" {
            value["input"]["double_pinyin_scheme"] = json!("ziranma");
        }
        value
    }

    unsafe fn update_preview(&self) {
        let chinese = gtk_toggle_button_get_active(self.punctuation) != 0;
        let pair = gtk_toggle_button_get_active(self.pairs) != 0;
        gtk_widget_set_sensitive(self.pairs, chinese as i32);
        let sample = if !chinese {
            c"示例　\"你好, 世界!\""
        } else if pair {
            c"示例　“你好，世界！”"
        } else {
            c"示例　“你好，世界！“"
        };
        gtk_label_set_text(self.preview, sample.as_ptr());
    }
}

unsafe extern "C" fn preview(_: Ptr, _: Ptr) {
    FORM.with(|form| {
        // fill() fires toggled while holding the draft and refreshes once itself.
        if let Ok(slot) = form.try_borrow() {
            if let Some(f) = slot.as_ref() {
                f.update_preview();
            }
        }
    });
}

unsafe extern "C" fn clicked(_: Ptr, action: Ptr) {
    if action as usize == 2 {
        shutdown();
        return;
    }
    let reset = action.is_null();
    let Some(settings) = FORM.with(|slot| {
        slot.borrow().as_ref().map(|f| {
            if reset {
                store::defaults()
            } else {
                f.collect()
            }
        })
    }) else {
        return;
    };
    let result = crate::apply_settings(settings.clone());
    FORM.with(|slot| {
        if let Some(form) = slot.borrow_mut().as_mut() {
            let message = match result {
                Ok(()) => {
                    form.fill(&settings);
                    if reset {
                        "已恢复默认设置".to_owned()
                    } else {
                        "已保存并应用设置".to_owned()
                    }
                }
                Err(error) => format!("保存失败　{error}"),
            };
            gtk_label_set_text(form.status, cstr(&message).as_ptr());
        }
    });
}

unsafe extern "C" fn destroyed(_: Ptr, _: Ptr) {
    FORM.with(|slot| {
        slot.borrow_mut().take();
    });
}

pub(super) fn show(settings: &Value) {
    unsafe {
        let window = FORM.with(|slot| {
            let mut form = slot.borrow_mut();
            form.get_or_insert_with(|| {
                let mut f = Form::new();
                f.fill(settings);
                f
            })
            .window
        });
        gtk_widget_show_all(window);
        gtk_window_present(window);
    }
}

pub(super) fn shutdown() {
    if let Some(window) = FORM.with(|slot| slot.borrow().as_ref().map(|f| f.window)) {
        unsafe {
            gtk_widget_destroy(window);
        }
    }
}
