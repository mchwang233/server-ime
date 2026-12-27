// SPDX-License-Identifier: GPL-3.0-or-later
use super::{ffi::*, panel_action, with_ui};
use std::process::Command;

pub(super) struct Tray {
    icon: Ptr,
    menu: Ptr,
    toggle: Ptr,
    chinese: Option<bool>,
}

impl Tray {
    pub unsafe fn new() -> Option<Self> {
        if std::env::var_os("SERVER_IME_MANAGED_IBUS").is_some() {
            return None;
        }
        let icon = gtk_status_icon_new();
        gtk_status_icon_set_title(icon, c"服务器输入法".as_ptr());
        let menu = g_object_ref_sink(gtk_menu_new());
        let toggle = gtk_menu_item_new_with_label(c"切换到英文".as_ptr());
        let settings = gtk_menu_item_new_with_label(c"输入法设置…".as_ptr());
        let ibus = gtk_menu_item_new_with_label(c"IBus 首选项…".as_ptr());
        for (i, item) in [toggle, settings, ibus].into_iter().enumerate() {
            gtk_menu_shell_append(menu, item);
            connect(item, c"activate", activate as *const (), i as Ptr);
        }
        gtk_widget_show_all(menu);
        connect(icon, c"activate", left_click as *const (), menu);
        connect(icon, c"popup-menu", popup as *const (), menu);
        connect(icon, c"size-changed", resize as *const (), NIL);
        gtk_status_icon_set_visible(icon, 0);
        Some(Self {
            icon,
            menu,
            toggle,
            chinese: None,
        })
    }

    pub unsafe fn update(&mut self, enabled: bool, chinese: bool, allow_toggle: bool) {
        gtk_widget_set_sensitive(self.toggle, allow_toggle as i32);
        if self.chinese != Some(chinese) {
            self.chinese = Some(chinese);
            gtk_menu_item_set_label(
                self.toggle,
                if chinese {
                    c"切换到英文"
                } else {
                    c"切换到中文"
                }
                .as_ptr(),
            );
            draw(self.icon, gtk_status_icon_get_size(self.icon), chinese);
        }
        gtk_status_icon_set_visible(self.icon, enabled as i32);
    }

    pub unsafe fn close(self) {
        gtk_status_icon_set_visible(self.icon, 0);
        g_object_unref(self.icon);
        gtk_widget_destroy(self.menu);
        g_object_unref(self.menu);
    }
}

unsafe extern "C" fn popup(icon: Ptr, button: u32, time: u32, menu: Ptr) {
    gtk_menu_popup(
        menu,
        NIL,
        NIL,
        gtk_status_icon_position_menu as *const (),
        icon,
        button,
        time,
    );
}

unsafe extern "C" fn left_click(icon: Ptr, menu: Ptr) {
    popup(icon, 0, gtk_get_current_event_time(), menu);
}

unsafe extern "C" fn activate(_: Ptr, data: Ptr) {
    match data as usize {
        0 => {
            let target = with_ui(|ui| if ui.chinese { "en" } else { "zh" });
            if let Some(target) = target {
                panel_action("mode", target);
            }
        }
        1 => crate::open_settings(),
        _ => {
            if let Ok(mut child) = Command::new("ibus-setup").spawn() {
                let _ = std::thread::Builder::new().spawn(move || {
                    let _ = child.wait();
                });
            }
        }
    }
}

unsafe extern "C" fn resize(icon: Ptr, size: i32, _: Ptr) -> i32 {
    if let Some(chinese) = with_ui(|ui| ui.chinese) {
        draw(icon, size, chinese);
        return 1;
    }
    0
}

// Use the ink box instead of the font's nominal height to fill small system trays.
unsafe fn draw(icon: Ptr, size: i32, chinese: bool) {
    let size = if size > 0 { size.clamp(16, 128) } else { 22 };
    let surface = cairo_image_surface_create(0, size, size);
    let cr = cairo_create(surface);
    let layout = pango_cairo_create_layout(cr);
    let desc = pango_font_description_from_string(c"Sans Bold".as_ptr());
    pango_font_description_set_absolute_size(desc, (size * 1024) as f64);
    pango_layout_set_font_description(layout, desc);
    pango_font_description_free(desc);
    let symbol = if chinese { c"中" } else { c"英" };
    pango_layout_set_text(layout, symbol.as_ptr(), -1);
    let mut ink = Rect::default();
    pango_layout_get_pixel_extents(layout, &mut ink, std::ptr::null_mut());
    let scale = 0.88 * size as f64 / ink.w.max(ink.h).max(1) as f64;
    cairo_scale(cr, scale, scale);
    let padding = size as f64 / scale;
    cairo_move_to(
        cr,
        (padding - ink.w as f64) / 2.0 - ink.x as f64,
        (padding - ink.h as f64) / 2.0 - ink.y as f64,
    );
    cairo_set_source_rgb(cr, 0.25, 0.31, 0.60);
    pango_cairo_show_layout(cr, layout);
    let pixbuf = gdk_pixbuf_get_from_surface(surface, 0, 0, size, size);
    if !pixbuf.is_null() {
        gtk_status_icon_set_from_pixbuf(icon, pixbuf);
        g_object_unref(pixbuf);
    }
    gtk_status_icon_set_tooltip_text(
        icon,
        if chinese {
            c"服务器输入法 中文"
        } else {
            c"服务器输入法 英文"
        }
        .as_ptr(),
    );
    g_object_unref(layout);
    cairo_destroy(cr);
    cairo_surface_destroy(surface);
}
