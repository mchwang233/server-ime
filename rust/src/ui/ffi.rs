// SPDX-License-Identifier: GPL-3.0-or-later
//! GTK 3 public ABI. All widgets belong to the GTK main thread.
use std::ffi::{c_char, c_void, CStr, CString};
pub(super) type Ptr = *mut c_void;
type Str = *const c_char;
pub(super) const NIL: Ptr = std::ptr::null_mut();

pub(super) fn cstr(s: &str) -> CString {
    CString::new(s).unwrap_or_else(|_| CString::new(s.replace('\0', "�")).unwrap())
}

pub(super) unsafe fn connect(widget: Ptr, name: &CStr, function: *const (), data: Ptr) {
    g_signal_connect_data(widget, name.as_ptr(), function as Ptr, data, NIL, 0);
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[link(name = "libgobject-2.0.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    fn g_signal_connect_data(
        obj: Ptr,
        name: Str,
        function: Ptr,
        data: Ptr,
        destroy: Ptr,
        flags: u32,
    ) -> libc::c_ulong;
    pub fn g_object_unref(obj: Ptr);
    pub fn g_object_ref_sink(obj: Ptr) -> Ptr;
}
#[link(name = "libgtk-3.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    pub fn gtk_init_check(argc: Ptr, argv: Ptr) -> i32;
    pub fn gtk_window_new(kind: i32) -> Ptr;
    pub fn gtk_window_set_accept_focus(w: Ptr, accept: i32);
    pub fn gtk_window_set_focus_on_map(w: Ptr, accept: i32);
    pub fn gtk_window_set_resizable(w: Ptr, resizable: i32);
    pub fn gtk_window_set_keep_above(w: Ptr, above: i32);
    pub fn gtk_window_set_title(w: Ptr, title: Str);
    pub fn gtk_window_set_default_size(w: Ptr, width: i32, height: i32);
    pub fn gtk_window_present(w: Ptr);
    pub fn gtk_window_move(w: Ptr, x: i32, y: i32);
    pub fn gtk_window_resize(w: Ptr, width: i32, height: i32);
    pub fn gtk_widget_destroy(w: Ptr);
    pub fn gtk_widget_show_all(w: Ptr);
    pub fn gtk_widget_show(w: Ptr);
    pub fn gtk_widget_hide(w: Ptr);
    pub fn gtk_widget_set_visible(w: Ptr, visible: i32);
    pub fn gtk_widget_set_sensitive(w: Ptr, sensitive: i32);
    pub fn gtk_widget_set_size_request(w: Ptr, width: i32, height: i32);
    pub fn gtk_widget_get_preferred_height(w: Ptr, minimum: *mut i32, natural: *mut i32);
    pub fn gtk_widget_queue_draw(w: Ptr);
    pub fn gtk_widget_add_events(w: Ptr, events: i32);
    pub fn gtk_widget_create_pango_layout(w: Ptr, text: Str) -> Ptr;
    pub fn gtk_widget_get_style_context(w: Ptr) -> Ptr;
    pub fn gtk_style_context_add_class(style: Ptr, name: Str);
    pub fn gtk_container_add(parent: Ptr, child: Ptr);
    pub fn gtk_container_set_border_width(parent: Ptr, width: u32);
    pub fn gtk_box_new(orientation: i32, spacing: i32) -> Ptr;
    pub fn gtk_box_pack_start(parent: Ptr, child: Ptr, expand: i32, fill: i32, padding: u32);
    pub fn gtk_drawing_area_new() -> Ptr;
    pub fn gtk_adjustment_new(
        value: f64,
        lower: f64,
        upper: f64,
        step: f64,
        page: f64,
        size: f64,
    ) -> Ptr;
    pub fn gtk_adjustment_get_value(adj: Ptr) -> f64;
    pub fn gtk_adjustment_configure(
        adj: Ptr,
        value: f64,
        lower: f64,
        upper: f64,
        step: f64,
        page: f64,
        size: f64,
    );
    pub fn gtk_scrollbar_new(orientation: i32, adjustment: Ptr) -> Ptr;
    pub fn gtk_scrolled_window_new(h: Ptr, v: Ptr) -> Ptr;
    pub fn gtk_label_new(text: Str) -> Ptr;
    pub fn gtk_label_set_xalign(w: Ptr, align: f32);
    pub fn gtk_label_set_text(w: Ptr, text: Str);
    pub fn gtk_label_set_line_wrap(w: Ptr, wrap: i32);
    pub fn gtk_label_set_markup(w: Ptr, text: Str);
    pub fn gtk_button_new_with_label(text: Str) -> Ptr;
    pub fn gtk_check_button_new_with_label(text: Str) -> Ptr;
    pub fn gtk_toggle_button_get_active(w: Ptr) -> i32;
    pub fn gtk_toggle_button_set_active(w: Ptr, active: i32);
    pub fn gtk_combo_box_text_new() -> Ptr;
    pub fn gtk_combo_box_text_append_text(w: Ptr, text: Str);
    pub fn gtk_combo_box_set_active(w: Ptr, index: i32);
    pub fn gtk_combo_box_get_active(w: Ptr) -> i32;
    pub fn gtk_spin_button_new_with_range(min: f64, max: f64, step: f64) -> Ptr;
    pub fn gtk_spin_button_set_value(w: Ptr, value: f64);
    pub fn gtk_spin_button_get_value(w: Ptr) -> f64;
    pub fn gtk_grid_new() -> Ptr;
    pub fn gtk_grid_set_column_spacing(grid: Ptr, spacing: u32);
    pub fn gtk_grid_set_row_spacing(grid: Ptr, spacing: u32);
    pub fn gtk_grid_attach(grid: Ptr, child: Ptr, x: i32, y: i32, width: i32, height: i32);
    pub fn gtk_status_icon_new() -> Ptr;
    pub fn gtk_status_icon_set_from_pixbuf(icon: Ptr, pixbuf: Ptr);
    pub fn gtk_status_icon_set_visible(icon: Ptr, visible: i32);
    pub fn gtk_status_icon_set_title(icon: Ptr, title: Str);
    pub fn gtk_status_icon_set_tooltip_text(icon: Ptr, title: Str);
    pub fn gtk_status_icon_get_size(icon: Ptr) -> i32;
    pub fn gtk_status_icon_position_menu(
        menu: Ptr,
        x: *mut i32,
        y: *mut i32,
        push_in: *mut i32,
        icon: Ptr,
    );
    pub fn gtk_menu_new() -> Ptr;
    pub fn gtk_menu_item_new_with_label(label: Str) -> Ptr;
    pub fn gtk_menu_item_set_label(item: Ptr, label: Str);
    pub fn gtk_menu_shell_append(menu: Ptr, item: Ptr);
    pub fn gtk_menu_popup(
        menu: Ptr,
        parent: Ptr,
        item: Ptr,
        position: *const (),
        data: Ptr,
        button: u32,
        time: u32,
    );
    pub fn gtk_get_current_event_time() -> u32;
}
#[link(name = "libgdk-3.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    pub fn gdk_screen_get_default() -> Ptr;
    pub fn gdk_screen_get_monitor_at_point(screen: Ptr, x: i32, y: i32) -> i32;
    pub fn gdk_screen_get_monitor_geometry(screen: Ptr, monitor: i32, rect: *mut Rect);
    pub fn gdk_event_get_coords(event: Ptr, x: *mut f64, y: *mut f64) -> i32;
    pub fn gdk_event_get_button(event: Ptr, button: *mut u32) -> i32;
    pub fn gdk_event_get_scroll_direction(event: Ptr, direction: *mut i32) -> i32;
    pub fn gdk_event_get_scroll_deltas(event: Ptr, x: *mut f64, y: *mut f64) -> i32;
    pub fn gdk_pixbuf_get_from_surface(
        surface: Ptr,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> Ptr;
}
#[link(name = "libcairo.so.2", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    pub fn cairo_image_surface_create(format: i32, w: i32, h: i32) -> Ptr;
    pub fn cairo_create(surface: Ptr) -> Ptr;
    pub fn cairo_destroy(cr: Ptr);
    pub fn cairo_surface_destroy(surface: Ptr);
    pub fn cairo_set_source_rgb(cr: Ptr, r: f64, g: f64, b: f64);
    pub fn cairo_rectangle(cr: Ptr, x: f64, y: f64, w: f64, h: f64);
    pub fn cairo_fill(cr: Ptr);
    pub fn cairo_move_to(cr: Ptr, x: f64, y: f64);
    pub fn cairo_save(cr: Ptr);
    pub fn cairo_restore(cr: Ptr);
    pub fn cairo_clip(cr: Ptr);
    pub fn cairo_scale(cr: Ptr, x: f64, y: f64);
}
#[link(
    name = "libpangocairo-1.0.so.0",
    kind = "dylib",
    modifiers = "+verbatim"
)]
extern "C" {
    pub fn pango_cairo_show_layout(cr: Ptr, layout: Ptr);
    pub fn pango_cairo_create_layout(cr: Ptr) -> Ptr;
}
#[link(name = "libpango-1.0.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    pub fn pango_layout_set_font_description(layout: Ptr, description: Ptr);
    pub fn pango_layout_set_text(layout: Ptr, text: Str, len: i32);
    pub fn pango_layout_set_width(layout: Ptr, width: i32);
    pub fn pango_layout_set_single_paragraph_mode(layout: Ptr, enabled: i32);
    pub fn pango_layout_set_ellipsize(layout: Ptr, mode: i32);
    pub fn pango_layout_get_pixel_size(layout: Ptr, w: *mut i32, h: *mut i32);
    pub fn pango_layout_get_cursor_pos(layout: Ptr, index: i32, strong: *mut Rect, weak: *mut Rect);
    pub fn pango_layout_get_pixel_extents(layout: Ptr, ink: *mut Rect, logical: *mut Rect);
    pub fn pango_font_description_from_string(description: Str) -> Ptr;
    pub fn pango_font_description_free(desc: Ptr);
    pub fn pango_font_description_set_absolute_size(desc: Ptr, size: f64);
}
