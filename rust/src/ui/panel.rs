// SPDX-License-Identifier: GPL-3.0-or-later
//! One non-focusable popup. The same cell rectangles drive drawing, hit
//! testing, scrolling, and the public Panel1.Geometry response.
use super::{ffi::*, panel_action, tray::Tray, with_ui};
use serde_json::{json, Value};

const BLUE: u32 = 0x005fb8;
const INK: u32 = 0x202020;
const SECONDARY: u32 = 0x666666;
const PAD: i32 = 6;
const ARROW: i32 = 26;

struct Layout(Ptr);

impl Layout {
    unsafe fn new(widget: Ptr, size: f64) -> Self {
        let ptr = gtk_widget_create_pango_layout(widget, std::ptr::null());
        let desc = pango_font_description_from_string(
            c"Microsoft YaHei UI, Noto Sans CJK SC, Source Han Sans SC, Sans".as_ptr(),
        );
        pango_font_description_set_absolute_size(desc, size * 1024.);
        pango_layout_set_font_description(ptr, desc);
        pango_font_description_free(desc);
        pango_layout_set_single_paragraph_mode(ptr, 1);
        Self(ptr)
    }

    unsafe fn size(&self, text: &str) -> (i32, i32) {
        if text.is_empty() {
            return (0, 0);
        }
        let (mut w, mut h) = (0, 0);
        pango_layout_set_width(self.0, -1);
        pango_layout_set_text(self.0, text.as_ptr().cast(), text.len() as i32);
        pango_layout_get_pixel_size(self.0, &mut w, &mut h);
        (w, h)
    }

    unsafe fn paint(&self, cr: Ptr, text: &str, rect: Rect, color: u32) {
        if rect.w <= 0 || text.is_empty() {
            return;
        }
        pango_layout_set_width(self.0, rect.w * 1024);
        pango_layout_set_ellipsize(self.0, 3);
        pango_layout_set_text(self.0, text.as_ptr().cast(), text.len() as i32);
        let mut h = 0;
        pango_layout_get_pixel_size(self.0, std::ptr::null_mut(), &mut h);
        rgb(cr, color);
        cairo_move_to(cr, rect.x as f64, (rect.y + (rect.h - h) / 2) as f64);
        pango_cairo_show_layout(cr, self.0);
    }

    // Keep the insertion point on screen even when editing the middle of a
    // long address. Passing text directly to Pango avoids interpreting markup.
    unsafe fn preedit(&self, cr: Ptr, text: &str, cursor: usize, rect: Rect) {
        if text.is_empty() {
            return;
        }
        let (width, h) = self.size(text);
        let mut caret = Rect::default();
        pango_layout_get_cursor_pos(self.0, cursor as i32, &mut caret, std::ptr::null_mut());
        let x = caret.x / 1024;
        let offset = (x - rect.w / 2).clamp(0, (width + 2 - rect.w).max(0));
        cairo_save(cr);
        cairo_rectangle(
            cr,
            rect.x as f64,
            rect.y as f64,
            rect.w as f64,
            rect.h as f64,
        );
        cairo_clip(cr);
        rgb(cr, SECONDARY);
        cairo_move_to(
            cr,
            (rect.x - offset) as f64,
            (rect.y + (rect.h - h) / 2) as f64,
        );
        pango_cairo_show_layout(cr, self.0);
        fill(
            cr,
            Rect {
                x: rect.x + x - offset,
                y: rect.y + 4,
                w: 2,
                h: rect.h - 8,
            },
            BLUE,
        );
        cairo_restore(cr);
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        unsafe { g_object_unref(self.0) }
    }
}

unsafe fn rgb(cr: Ptr, color: u32) {
    cairo_set_source_rgb(
        cr,
        (color >> 16) as f64 / 255.,
        ((color >> 8) & 255) as f64 / 255.,
        (color & 255) as f64 / 255.,
    );
}
unsafe fn fill(cr: Ptr, r: Rect, color: u32) {
    rgb(cr, color);
    cairo_rectangle(cr, r.x as f64, r.y as f64, r.w as f64, r.h as f64);
    cairo_fill(cr);
}

impl Rect {
    fn json(self) -> Value {
        json!({"x":self.x,"y":self.y,"w":self.w,"h":self.h})
    }
    fn at(self, x: i32, y: i32) -> Self {
        Self {
            x: self.x + x,
            y: self.y + y,
            ..self
        }
    }
    fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

#[derive(Default, PartialEq)]
struct Options {
    vertical: bool,
    scale: f64,
    maximum: usize,
    margin: i32,
    hints: bool,
    page_info: bool,
    keypad: bool,
}

impl Options {
    fn read(settings: &Value) -> Self {
        let panel = &settings["panel"];
        Self {
            vertical: panel["layout"] == "vertical",
            scale: panel["font_scale"].as_f64().unwrap_or(1.).clamp(0.8, 3.),
            maximum: panel["max_visible"].as_u64().unwrap_or(9).clamp(1, 9) as usize,
            margin: panel["edge_margin"].as_i64().unwrap_or(8).clamp(0, 64) as i32,
            hints: panel["show_hints"] == true,
            page_info: panel["show_page_info"] == true,
            keypad: settings["shortcuts"]["commit_raw"] == "KP_Enter",
        }
    }
}

#[derive(Default)]
struct Row {
    id: String,
    text: String,
    index: usize,
    rect: Rect,
    needed: i32,
}

/// Move the viewport only as far as needed to contain the current row.
fn reveal(value: i32, width: i32, view: i32, selected: Option<Rect>) -> i32 {
    let current = value.clamp(0, width - view);
    match selected {
        None => current,
        Some(row) => current.clamp((row.x + row.w - view).max(0).min(row.x), row.x),
    }
}

/// Let short entries donate unused width to longer ones before ellipsizing.
/// Below the two-character minimum, keep all cells and enable scrolling.
fn text_cap(rows: &[Row], available: i32, minimum: i32) -> i32 {
    let mut low = minimum;
    let mut high = rows.iter().map(|r| r.needed).max().unwrap_or(0).max(low);
    if rows.iter().map(|r| r.needed).sum::<i32>() <= available {
        return high;
    }
    while low < high {
        let mid = low + (high - low + 1) / 2;
        if rows.iter().map(|r| r.needed.min(mid)).sum::<i32>() <= available {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    low
}

pub(super) struct Panel {
    window: Ptr,
    canvas: Ptr,
    scrollbar: Ptr,
    adjustment: Ptr,
    tray: Option<Tray>,
    font: Layout,
    meta: Layout,
    font_pixels: f64,
    pub context: String,
    pub revision: u64,
    pub chinese: bool,
    settings_revision: u64,
    anchor: Value,
    options: Options,
    monitor: Rect,
    visible: bool,
    preedit: String,
    cursor: usize,
    hint: String,
    rows: Vec<Row>,
    selected: usize,
    start: usize,
    size: usize,
    pages: usize,
    page_label: String,
    // Cell coordinates are relative to the unscrolled viewport.
    bounds: Rect,
    viewport: Rect,
    content_width: i32,
    number_width: i32,
    bar_height: i32,
}

impl Panel {
    pub unsafe fn new() -> Self {
        let window = gtk_window_new(1); // GTK_WINDOW_POPUP
        gtk_window_set_accept_focus(window, 0);
        gtk_window_set_focus_on_map(window, 0);
        gtk_window_set_resizable(window, 0);
        gtk_window_set_keep_above(window, 1);
        let column = gtk_box_new(1, 0);
        gtk_container_add(window, column);
        let canvas = gtk_drawing_area_new();
        gtk_widget_add_events(canvas, (1 << 8) | (1 << 21) | (1 << 23));
        connect(canvas, c"draw", draw as *const (), NIL);
        connect(canvas, c"button-press-event", click as *const (), NIL);
        connect(canvas, c"scroll-event", scroll as *const (), NIL);
        gtk_box_pack_start(column, canvas, 0, 0, 0);
        let adjustment = gtk_adjustment_new(0., 0., 1., 1., 1., 1.);
        let scrollbar = gtk_scrollbar_new(0, adjustment);
        connect(adjustment, c"value-changed", changed as *const (), canvas);
        gtk_box_pack_start(column, scrollbar, 0, 0, 0);
        gtk_widget_show(column);
        gtk_widget_show(canvas);
        Self {
            window,
            canvas,
            scrollbar,
            adjustment,
            tray: Tray::new(),
            font: Layout::new(canvas, 15.),
            meta: Layout::new(canvas, 11.),
            font_pixels: 15.,
            context: String::new(),
            revision: 0,
            settings_revision: 0,
            chinese: true,
            visible: false,
            anchor: Value::Null,
            options: Options::default(),
            preedit: String::new(),
            cursor: 0,
            hint: String::new(),
            rows: Vec::with_capacity(9),
            selected: 0,
            start: 0,
            size: 5,
            pages: 0,
            page_label: String::new(),
            monitor: Rect::default(),
            bounds: Rect::default(),
            viewport: Rect::default(),
            content_width: 0,
            number_width: 0,
            bar_height: 0,
        }
    }

    pub unsafe fn close(self) {
        if let Some(tray) = self.tray {
            tray.close();
        }
        gtk_widget_destroy(self.window);
    }

    unsafe fn hide(&mut self) {
        if self.visible {
            gtk_widget_hide(self.window);
            self.visible = false;
            self.rows.clear();
            self.preedit.clear();
            self.cursor = 0;
            self.page_label.clear();
            self.hint.clear();
            // Pango retains the last measured string until replaced.
            for layout in [&self.font, &self.meta] {
                pango_layout_set_text(layout.0, c"".as_ptr(), 0);
            }
        }
        self.content_width = 0;
        self.bar_height = 0;
        self.viewport = Rect::default();
    }

    pub unsafe fn update(&mut self, state: &Value, settings: &Value) {
        let context = state["context_id"].as_str().unwrap_or("");
        let focused = state["focused"] == true && state["enabled"] == true;
        let new_context = self.context != context;
        if new_context {
            context.clone_into(&mut self.context);
        }
        self.revision = state["revision"].as_u64().unwrap_or(0);
        self.settings_revision = state["configuration_revision"].as_u64().unwrap_or(1);
        let moved = self.anchor != state["cursor_rect"];
        if moved {
            self.anchor = state["cursor_rect"].clone();
        }
        let direct = state["private"] == true || state["direct_input"] == true;
        self.chinese = state["mode"] == "zh" && !direct;
        if let Some(tray) = &mut self.tray {
            tray.update(state["enabled"] == true, self.chinese, focused && !direct);
        }
        let start = state["page_start"].as_u64().unwrap_or(0) as usize;
        let size = state["page_size"].as_u64().unwrap_or(5).clamp(1, 9) as usize;
        let selected = state["selected_index"].as_u64().unwrap_or(0) as usize;
        let pages = state["page_count"].as_u64().unwrap_or(0) as usize;
        let options = Options::read(settings);
        let changed = new_context
            || !self.visible
            || self.options != options
            || (self.start, self.size, self.pages) != (start, size, pages);
        let selection_changed = self.selected != selected;
        self.start = start;
        self.size = size;
        self.pages = pages;
        self.selected = selected;
        let rows = state["candidates"]
            .as_array()
            .and_then(|rows| rows.get(start..rows.len().min(start.saturating_add(size))))
            .unwrap_or(&[]);
        let error = !state["error"].as_str().unwrap_or("").is_empty();
        if !focused
            || !self.chinese
            || (!error && (state["candidate_visible"] != true || rows.is_empty()))
        {
            self.options = options;
            self.hide();
            return;
        }
        let screen = gdk_screen_get_default();
        let (x, y) = self.caret();
        let monitor = gdk_screen_get_monitor_at_point(screen, x, y).max(0);
        let old_size = (self.monitor.w, self.monitor.h);
        gdk_screen_get_monitor_geometry(screen, monitor, &mut self.monitor);
        let raw = state["preedit"]["text"].as_str().unwrap_or("");
        let cursor = state["preedit"]["cursor"].as_u64().unwrap_or(0) as usize;
        let byte = raw
            .char_indices()
            .nth(cursor)
            .map(|(i, _)| i)
            .unwrap_or(raw.len());
        let cursor_changed = self.cursor != byte;
        self.cursor = byte;
        let hint = if error {
            if raw.is_empty() {
                "输入服务暂不可用".to_owned()
            } else {
                "输入异常，可回车提交原文".to_owned()
            }
        } else if options.hints {
            let digit = if state["literal_digits"] == true {
                "数字输入 · ↑↓/单击选词"
            } else {
                "数字/单击选词"
            };
            let enter = if options.keypad {
                "小键盘回车"
            } else {
                "回车"
            };
            format!("{digit} · {enter} 原文 · Control+空格 中英")
        } else {
            String::new()
        };
        // Changes in caret position alone need no Pango work.
        if !changed
            && (self.monitor.w, self.monitor.h) == old_size
            && self.preedit == raw
            && self.hint == hint
            && rows.len() == self.rows.len()
            && rows
                .iter()
                .zip(&self.rows)
                .all(|(a, b)| a["id"] == b.id && a["text"] == b.text)
        {
            if moved {
                self.place();
            }
            // Keep manual scrolling across caret moves. Arrow keys at the
            // page boundary should reveal even an unchanged selection.
            if selection_changed || cursor_changed || !moved {
                self.reveal_selection();
                gtk_widget_queue_draw(self.canvas);
            }
            return;
        }
        let pixels = (options.scale * 15.).round();
        if pixels != self.font_pixels {
            self.font_pixels = pixels;
            self.font = Layout::new(self.canvas, pixels);
            self.meta = Layout::new(self.canvas, (pixels * 0.75).round().clamp(10., 20.));
        }
        self.options = options;
        self.preedit.clear();
        self.preedit.push_str(raw);
        self.hint = hint;
        self.page_label = if self.options.page_info && pages > 1 {
            format!("{}/{}", start / size + 1, pages)
        } else {
            String::new()
        };
        self.rows.resize_with(rows.len(), Row::default);
        for (i, (candidate, row)) in rows.iter().zip(&mut self.rows).enumerate() {
            candidate["id"]
                .as_str()
                .unwrap_or("")
                .clone_into(&mut row.id);
            candidate["text"]
                .as_str()
                .unwrap_or("")
                .clone_into(&mut row.text);
            row.index = start + i;
        }
        self.visible = true;
        self.fit();
        self.place();
        gtk_widget_show(self.window);
        gtk_widget_queue_draw(self.canvas);
    }

    fn caret(&self) -> (i32, i32) {
        (
            self.anchor["x"].as_i64().unwrap_or(0) as i32,
            self.anchor["y"].as_i64().unwrap_or(0) as i32,
        )
    }

    unsafe fn place(&mut self) {
        let area = self.monitor;
        let gap = self.options.margin;
        let (mut x, top) = self.caret();
        let mut y = top
            .saturating_add(self.anchor["height"].as_i64().unwrap_or(0) as i32)
            .saturating_add(4);
        if self.anchor.is_null() {
            x = area.x + gap;
            y = area.y + gap;
        } else if y.saturating_add(self.bounds.h + gap) > area.y + area.h {
            y = top.saturating_sub(self.bounds.h + 4);
        }
        self.bounds.x = x
            .min(area.x + area.w - self.bounds.w - gap)
            .max(area.x + gap);
        self.bounds.y = y
            .min(area.y + area.h - self.bounds.h - gap)
            .max(area.y + gap);
        gtk_window_move(self.window, self.bounds.x, self.bounds.y);
    }

    fn limit(&self) -> i32 {
        (self.monitor.w - 2 * self.options.margin).max(120)
    }

    unsafe fn fit(&mut self) {
        let limit = self.limit();
        let arrows = if self.pages > 1 { ARROW * 2 } else { 0 };
        let page_label = self.meta.size(&self.page_label).0.min(limit / 4);
        let room = (limit - 2 * PAD - arrows - page_label).max(40);
        let (number_width, meta_height) = self.meta.size("9");
        self.number_width = number_width + 20;
        let mut height = self.font.size("拼").1 + 8;
        let mut width = 0;
        let mut left = 0;
        let horizontal = !self.options.vertical;
        let count = self.rows.len() as i32;
        for row in &mut self.rows {
            let (w, h) = self.font.size(&row.text);
            row.needed = w;
            height = height.max(h + 8);
        }
        let available = room - count * (self.number_width + PAD + 2) + 2;
        let max_text = if horizontal {
            text_cap(&self.rows, available, (self.font_pixels * 2.) as i32)
        } else {
            room
        };
        for row in &mut self.rows {
            let cell = (self.number_width + row.needed.min(max_text) + PAD).min(room);
            row.rect = Rect {
                x: left,
                y: 0,
                w: cell,
                h: 0,
            };
            if horizontal {
                left += cell + 2;
                width = left - 2;
            } else {
                width = width.max(cell);
            }
        }
        let header = if self.preedit.is_empty() {
            0
        } else {
            meta_height + 4
        };
        let footer = if self.hint.is_empty() {
            0
        } else {
            meta_height + 4
        };
        let lines = if horizontal { 1 } else { count.max(1) };
        height = height
            .min((self.monitor.h - 2 * self.options.margin - header - footer - 2 * PAD) / lines)
            .max(8);
        for (i, row) in self.rows.iter_mut().enumerate() {
            row.rect.h = height;
            if !horizontal {
                row.rect.y = i as i32 * height;
                row.rect.w = width;
            }
        }
        let budget = if horizontal && self.rows.len() > self.options.maximum {
            let last = &self.rows[self.options.maximum - 1].rect;
            (last.x + last.w)
                .max(160)
                .max(self.rows.iter().map(|r| r.rect.w).max().unwrap_or(0))
                .min(room)
        } else {
            room
        };
        let view = width.min(budget);
        self.content_width = width;
        self.viewport = Rect {
            x: PAD,
            y: PAD + header,
            w: view,
            h: height * lines,
        };
        let mut needed = view + arrows + page_label;
        if !self.hint.is_empty() {
            needed = needed.max(self.meta.size(&self.hint).0 + 8);
        }
        if !self.preedit.is_empty() {
            needed = needed.max(self.meta.size(&self.preedit).0 + 8);
        }
        self.bounds.w = (needed + 2 * PAD).min(limit).max(60);
        let scroll = width > view;
        gtk_widget_set_visible(self.scrollbar, scroll as i32);
        self.bar_height = 0;
        if scroll {
            let mut minimum = 0;
            gtk_widget_get_preferred_height(self.scrollbar, &mut minimum, &mut self.bar_height);
        }
        self.bounds.h = self.viewport.h + header + footer + 2 * PAD + self.bar_height;
        self.reveal_selection();
        gtk_widget_set_size_request(self.canvas, self.bounds.w, self.bounds.h - self.bar_height);
        gtk_window_resize(self.window, self.bounds.w, self.bounds.h);
    }

    unsafe fn reveal_selection(&self) {
        let selected = self
            .rows
            .iter()
            .find(|r| r.index == self.selected)
            .map(|r| r.rect);
        let width = self.content_width;
        let view = self.viewport.w;
        let offset = reveal(self.offset(), width, view, selected);
        gtk_adjustment_configure(
            self.adjustment,
            offset as f64,
            0.,
            width as f64,
            16.,
            view as f64 * 0.8,
            view as f64,
        );
    }

    unsafe fn offset(&self) -> i32 {
        if !self.visible {
            return 0;
        }
        gtk_adjustment_get_value(self.adjustment).round() as i32
    }

    fn arrows(&self) -> [Rect; 2] {
        let v = self.viewport;
        let prev = Rect {
            x: v.x + v.w,
            y: v.y,
            w: ARROW,
            h: v.h,
        };
        [prev, prev.at(ARROW, 0)]
    }

    unsafe fn paint(&self, cr: Ptr) {
        let v = self.viewport;
        let w = self.bounds.w;
        let h = self.bounds.h - self.bar_height;
        fill(cr, Rect { x: 0, y: 0, w, h }, 0xd5d5d5);
        fill(
            cr,
            Rect {
                x: 1,
                y: 1,
                w: w - 2,
                h: h - 2,
            },
            0xf9f9f9,
        );
        let line = Rect {
            x: PAD + 4,
            y: PAD,
            w: w - 2 * PAD - 8,
            h: v.y - PAD,
        };
        self.meta.preedit(cr, &self.preedit, self.cursor, line);
        let hint = Rect {
            y: v.y + v.h,
            h: h - PAD - v.y - v.h,
            ..line
        };
        self.meta.paint(cr, &self.hint, hint, SECONDARY);

        cairo_save(cr);
        cairo_rectangle(cr, v.x as f64, v.y as f64, v.w as f64, v.h as f64);
        cairo_clip(cr);
        let offset = self.offset();
        for row in &self.rows {
            let r = row.rect.at(v.x - offset, v.y);
            if r.x >= v.x + v.w || r.x + r.w <= v.x {
                continue;
            }
            let selected = row.index == self.selected;
            if selected {
                fill(cr, r, 0xeaeaea);
                fill(
                    cr,
                    Rect {
                        y: r.y + r.h / 4,
                        w: 3,
                        h: r.h / 2,
                        ..r
                    },
                    BLUE,
                );
            }
            let number = Rect {
                x: r.x + 10,
                w: self.number_width - 20,
                ..r
            };
            self.meta.paint(
                cr,
                &(row.index - self.start + 1).to_string(),
                number,
                if selected { BLUE } else { SECONDARY },
            );
            let label = Rect {
                x: r.x + self.number_width,
                w: r.w - self.number_width - PAD,
                ..r
            };
            self.font.paint(cr, &row.text, label, INK);
        }
        cairo_restore(cr);
        if self.pages > 1 {
            let [prev, next] = self.arrows();
            for (rect, glyph, enabled) in [
                (prev, "‹", self.start > 0),
                (next, "›", self.start / self.size + 1 < self.pages),
            ] {
                let x = rect.x + (ARROW - self.meta.size(glyph).0) / 2;
                self.meta.paint(
                    cr,
                    glyph,
                    Rect { x, ..rect },
                    if enabled { INK } else { 0xc4c4c4 },
                );
            }
            let x = next.x + ARROW;
            self.meta.paint(
                cr,
                &self.page_label,
                Rect {
                    x,
                    w: w - PAD - x,
                    ..next
                },
                SECONDARY,
            );
        }
    }

    unsafe fn hit(&self, x: i32, y: i32) -> Option<(&'static str, String)> {
        if !self.visible {
            return None;
        }
        let v = self.viewport;
        if v.contains(x, y) {
            let offset = self.offset();
            return self
                .rows
                .iter()
                .find(|r| r.rect.contains(x - v.x + offset, y - v.y))
                .map(|r| ("select", r.id.clone()));
        }
        if self.pages > 1 {
            let [prev, next] = self.arrows();
            if self.start > 0 && prev.contains(x, y) {
                return Some(("page", "-1".into()));
            }
            if self.start / self.size + 1 < self.pages && next.contains(x, y) {
                return Some(("page", "1".into()));
            }
        }
        None
    }

    pub unsafe fn geometry(&self) -> Value {
        let v = self.viewport.at(self.bounds.x, self.bounds.y);
        let offset = self.offset();
        let scroll = self.visible && self.content_width > v.w;
        let bar = Rect {
            y: self.bounds.y + self.bounds.h - self.bar_height,
            h: self.bar_height,
            ..self.bounds
        };
        let mut rows = Vec::with_capacity(self.rows.len());
        let mut shown = Vec::new();
        for row in &self.rows {
            let r = row.rect.at(v.x - offset, v.y);
            let in_view = r.x >= v.x - 1 && r.x + r.w <= v.x + v.w + 1;
            if in_view {
                shown.push(&row.id);
            }
            let text_w = r.w - self.number_width - PAD;
            rows.push(json!({
                "id": row.id,"index":row.index,"x":r.x,"y":r.y,"w":r.w,"h":r.h,
                "text_w":text_w,"text_needed":row.needed,"ellipsized":row.needed>text_w+1,
                "selected":row.index == self.selected,"in_view":in_view
            }));
        }
        json!({
            "context_id":self.context,"revision":self.revision,"settings_revision":self.settings_revision,
            "cursor_rect":self.anchor,"anchored":self.anchor["x"].is_number() && self.anchor["y"].is_number(),
            "page_start":self.start,"page_size":self.size,"candidate_presentation":"custom",
            "panel":self.visible.then(|| self.bounds.json()),"rows":rows,
            "metrics":{
                "layout":if self.options.vertical {"vertical"} else {"horizontal"},
                "font_scale":self.options.scale,"screen":[self.monitor.w,self.monitor.h],
                "width_limit":self.limit(),"content_width":if self.visible {self.bounds.w} else {0},
                "content_natural_width":self.content_width,"max_visible":self.options.maximum,
                "viewport_cap":v.w,"page_start":self.start,"page_size":self.size,"visible":self.rows.len(),
                "dropped_for_width":[],"ids":self.rows.iter().map(|r| &r.id).collect::<Vec<_>>(),
                "in_view":shown,"viewport":self.visible.then(|| v.json()),"scrollbar":scroll.then(|| bar.json()),
                "scroll":{"value":offset,"page_size":v.w,"upper":self.content_width,
                          "scrollable":scroll,"scrollbar_visible":scroll}
            }
        })
    }
}

unsafe extern "C" fn draw(_: Ptr, cr: Ptr, _: Ptr) -> i32 {
    with_ui(|ui| {
        if ui.visible {
            ui.paint(cr);
        }
    });
    1
}

unsafe extern "C" fn changed(_: Ptr, canvas: Ptr) {
    gtk_widget_queue_draw(canvas);
}

unsafe extern "C" fn click(_: Ptr, event: Ptr, _: Ptr) -> i32 {
    let mut button = 0;
    let (mut x, mut y) = (0., 0.);
    if gdk_event_get_button(event, &mut button) == 0
        || button != 1
        || gdk_event_get_coords(event, &mut x, &mut y) == 0
    {
        return 0;
    }
    if let Some((action, value)) = with_ui(|ui| ui.hit(x as i32, y as i32)).flatten() {
        panel_action(action, &value);
        return 1;
    }
    0
}

unsafe extern "C" fn scroll(_: Ptr, event: Ptr, _: Ptr) -> i32 {
    let mut direction = 0;
    if gdk_event_get_scroll_direction(event, &mut direction) == 0 {
        let (mut dx, mut dy) = (0., 0.);
        if gdk_event_get_scroll_deltas(event, &mut dx, &mut dy) == 0 || dy == 0. {
            return 0;
        }
        direction = (dy > 0.) as i32;
    }
    match direction {
        0 => panel_action("page", "-1"),
        1 => panel_action("page", "1"),
        _ => return 0,
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_space_goes_to_long_candidates_before_ellipsizing() {
        let rows = [15, 15, 180, 75].map(|needed| Row {
            needed,
            ..Row::default()
        });
        assert_eq!(text_cap(&rows, 300, 30), 180);
        assert_eq!(text_cap(&rows, 200, 30), 95);
        assert_eq!(text_cap(&rows, 1, 30), 30);
    }

    #[test]
    fn selection_reveals_rows_in_both_directions_and_on_shorter_pages() {
        let at = |x| {
            Some(Rect {
                x,
                w: 90,
                ..Rect::default()
            })
        };
        assert_eq!(reveal(0, 480, 180, at(70)), 0);
        assert_eq!(reveal(0, 480, 180, at(390)), 300);
        assert_eq!(reveal(300, 480, 180, at(80)), 80);
        assert_eq!(reveal(300, 480, 180, at(0)), 0);
        assert_eq!(reveal(300, 130, 130, at(40)), 0);
        assert_eq!(reveal(300, 0, 0, None), 0);
    }

    #[test]
    fn hit_bounds_exclude_the_next_cell() {
        let row = Rect {
            x: 0,
            y: 0,
            w: 60,
            h: 30,
        }
        .at(-15, 20);
        assert!(row.contains(-15, 20));
        assert!(row.contains(44, 49));
        assert!(!row.contains(45, 49));
        assert!(!row.contains(44, 50));
    }
}
