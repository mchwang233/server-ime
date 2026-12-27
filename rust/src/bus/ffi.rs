// SPDX-License-Identifier: GPL-3.0-or-later
//! Small subset of libibus and GIO, linked against their EL9 runtime SONAMEs.
use std::ffi::{c_char, c_void};
pub type P = *mut c_void;
pub type S = *const c_char;
pub const NIL: P = std::ptr::null_mut();
#[repr(C)]
pub struct VTable {
    pub method: unsafe extern "C" fn(P, S, S, S, S, P, P, P),
    pub unused: [usize; 10],
}
#[link(name = "libgio-2.0.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    pub fn g_dbus_node_info_new_for_xml(xml: S, error: P) -> P;
    pub fn g_dbus_node_info_lookup_interface(node: P, interface: S) -> P;
    pub fn g_dbus_node_info_unref(node: P);
    pub fn g_dbus_connection_register_object(
        conn: P,
        path: S,
        info: P,
        table: *const VTable,
        data: P,
        destroy: P,
        error: P,
    ) -> u32;
    pub fn g_dbus_connection_emit_signal(
        conn: P,
        destination: S,
        path: S,
        interface: S,
        name: S,
        params: P,
        error: P,
    ) -> i32;
    pub fn g_dbus_method_invocation_return_value(inv: P, parameters: P);
    pub fn g_dbus_method_invocation_return_dbus_error(inv: P, name: S, message: S);
    pub fn g_dbus_connection_call_sync(
        conn: P,
        dest: S,
        path: S,
        interface: S,
        method: S,
        params: P,
        reply: P,
        flags: u32,
        timeout: i32,
        cancel: P,
        error: P,
    ) -> P;
}
#[link(name = "libglib-2.0.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    pub fn g_main_loop_new(context: P, running: i32) -> P;
    pub fn g_main_loop_run(main: P);
    pub fn g_main_loop_quit(main: P);
    pub fn g_main_loop_unref(main: P);
    pub fn g_unix_signal_add(sig: i32, callback: unsafe extern "C" fn(P) -> i32, data: P) -> u32;
    pub fn g_idle_add(callback: unsafe extern "C" fn(P) -> i32, data: P) -> u32;
    pub fn g_variant_new_boolean(value: i32) -> P;
    pub fn g_variant_new_string(s: S) -> P;
    pub fn g_variant_new_strv(strv: *const S, n: isize) -> P;
    pub fn g_variant_new_tuple(list: *const P, n: usize) -> P;
    pub fn g_variant_get_child_value(v: P, n: usize) -> P;
    pub fn g_variant_get_string(v: P, n: P) -> S;
    pub fn g_variant_get_uint64(v: P) -> u64;
    pub fn g_variant_get_int32(v: P) -> i32;
    pub fn g_variant_unref(v: P);
}
#[link(name = "libgobject-2.0.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    pub fn g_signal_connect_data(
        obj: P,
        signal: S,
        cb: P,
        data: P,
        destroy: P,
        flags: u32,
    ) -> libc::c_ulong;
    pub fn g_object_ref_sink(obj: P) -> P;
    pub fn g_object_unref(obj: P);
}
#[link(name = "libibus-1.0.so.5", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    pub fn ibus_init();
    pub fn ibus_bus_new() -> P;
    pub fn ibus_bus_is_connected(bus: P) -> i32;
    pub fn ibus_bus_get_connection(bus: P) -> P;
    pub fn ibus_bus_request_name(bus: P, name: S, flags: u32) -> u32;
    pub fn ibus_factory_new(conn: P) -> P;
    pub fn ibus_component_new(
        name: S,
        desc: S,
        ver: S,
        license: S,
        author: S,
        home: S,
        cmd: S,
        domain: S,
    ) -> P;
    pub fn ibus_engine_desc_new(
        name: S,
        longname: S,
        desc: S,
        lang: S,
        license: S,
        author: S,
        icon: S,
        layout: S,
    ) -> P;
    pub fn ibus_component_add_engine(component: P, desc: P);
    pub fn ibus_bus_register_component(bus: P, component: P) -> i32;
    pub fn ibus_bus_set_global_engine_async(
        bus: P,
        engine: S,
        timeout: i32,
        cancel: P,
        cb: unsafe extern "C" fn(P, P, P),
        data: P,
    );
    pub fn ibus_bus_set_global_engine_async_finish(bus: P, result: P, error: P) -> i32;
    pub fn ibus_engine_new(name: S, path: S, connection: P) -> P;
    pub fn ibus_engine_commit_text(engine: P, text: P);
    pub fn ibus_text_new_from_string(text: S) -> P;
    pub fn ibus_text_append_attribute(text: P, kind: u32, value: u32, start: u32, end: i32);
    pub fn ibus_engine_update_preedit_text_with_mode(
        engine: P,
        text: P,
        cursor: u32,
        visible: i32,
        mode: u32,
    );
    pub fn ibus_engine_hide_lookup_table(engine: P);
    pub fn ibus_engine_hide_auxiliary_text(engine: P);
    pub fn ibus_prop_list_new() -> P;
    pub fn ibus_prop_list_append(list: P, prop: P);
    pub fn ibus_property_new(
        key: S,
        kind: u32,
        label: P,
        icon: S,
        tip: P,
        sensitive: i32,
        visible: i32,
        state: u32,
        list: P,
    ) -> P;
    pub fn ibus_property_set_symbol(prop: P, text: P);
    pub fn ibus_engine_register_properties(engine: P, list: P);
    pub fn ibus_engine_update_property(engine: P, prop: P);
    pub fn ibus_object_destroy(obj: P);
}
