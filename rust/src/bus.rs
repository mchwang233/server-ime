// SPDX-License-Identifier: GPL-3.0-or-later
//! IBus engine factory, State1 and Product1 endpoints on the explicit private bus.
//! All pointers belong to the GLib main thread. GTK callbacks can run reentrantly.
mod ffi;
use crate::{
    control::{Context, Core},
    process::Args,
    store, ui, Result,
};
use ffi::*;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::{CStr, CString},
    path::PathBuf,
};

const NAME: &CStr = c"org.freedesktop.IBus.ServerIME";
const PANEL_NAME: &CStr = c"org.freedesktop.IBus.ServerIME.Panel";
const STATE: &CStr = c"/org/freedesktop/IBus/ServerIME/State";
const PRODUCT: &CStr = c"/org/freedesktop/IBus/ServerIME/Product";
const PANEL: &CStr = c"/org/freedesktop/IBus/ServerIME/Panel";
const STATE_IF: &CStr = c"org.superpartner.ServerIME1";
const PRODUCT_IF: &CStr = c"org.superpartner.ServerIME.Product1";
const PANEL_IF: &CStr = c"org.superpartner.ServerIME.Panel1";
const ENGINE: &CStr = c"server-ime";

struct App {
    conn: P,
    main: P,
    ready: PathBuf,
    failure: Option<String>,
    core: Core,
    contexts: HashMap<usize, Context>,
    sequence: u64,
    nonce: String,
    current: Option<usize>,
    drawing: bool,
}
thread_local! {static APP:RefCell<Option<App>>=const{RefCell::new(None)};}
fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}
fn cs(s: &str) -> CString {
    CString::new(s).unwrap_or_default()
}
unsafe fn string(p: S) -> String {
    CStr::from_ptr(p).to_string_lossy().into_owned()
}
unsafe fn var(s: &str) -> P {
    g_variant_new_string(cs(s).as_ptr())
}
unsafe fn tuple(v: &[P]) -> P {
    g_variant_new_tuple(v.as_ptr(), v.len())
}
unsafe fn read_arg<T>(args: P, index: usize, f: impl FnOnce(P) -> T) -> T {
    let v = g_variant_get_child_value(args, index);
    let value = f(v);
    g_variant_unref(v);
    value
}
unsafe fn arg(args: P, i: usize) -> String {
    read_arg(args, i, |s| string(g_variant_get_string(s, NIL)))
}
unsafe fn signal(conn: P, path: &CStr, iface: &CStr, name: &CStr, values: &[P]) {
    g_dbus_connection_emit_signal(
        conn,
        std::ptr::null(),
        path.as_ptr(),
        iface.as_ptr(),
        name.as_ptr(),
        tuple(values),
        NIL,
    );
}
unsafe fn connect(obj: P, name: &CStr, cb: P) {
    g_signal_connect_data(obj, name.as_ptr(), cb, NIL, NIL, 0);
}
unsafe fn text(s: &str) -> P {
    ibus_text_new_from_string(cs(s).as_ptr())
}
unsafe fn properties(engine: P, c: &Context) {
    ibus_engine_hide_lookup_table(engine);
    ibus_engine_hide_auxiliary_text(engine);
    // register_properties consumes a floating list. Retain the list and
    // its children until the separate icon update has been sent as well.
    let list = g_object_ref_sink(ibus_prop_list_new());
    let label = if c.blocked() {
        "直接输入"
    } else if c.english {
        "英"
    } else {
        "中"
    };
    let mode = ibus_property_new(
        c"InputMode".as_ptr(),
        1,
        text(label),
        c"".as_ptr(),
        text("Ctrl+空格：中英切换"),
        (!c.blocked()) as i32,
        1,
        (!c.english) as u32,
        NIL,
    );
    ibus_property_set_symbol(mode, text(if c.english { "英" } else { "中" }));
    ibus_prop_list_append(list, mode);
    ibus_prop_list_append(
        list,
        ibus_property_new(
            c"Settings".as_ptr(),
            0,
            text("输入法设置…"),
            c"".as_ptr(),
            text("打开服务器输入法设置"),
            1,
            1,
            0,
            NIL,
        ),
    );
    ibus_engine_register_properties(engine, list);
    ibus_engine_update_property(engine, mode);
    g_object_unref(list);
}
impl App {
    fn draw(&mut self) {
        if !self.drawing {
            self.drawing = true;
            unsafe {
                g_idle_add(redraw, NIL);
            }
        }
    }
    fn publish(&mut self, k: usize, caret: bool, props: bool) {
        let Some(c) = self.contexts.get_mut(&k) else {
            return;
        };
        let engine = k as P;
        c.revision += 1;
        c.snapshot(&self.core);
        unsafe {
            for commit in c.commits.drain(..) {
                ibus_engine_commit_text(engine, text(&commit))
            }
            if !caret {
                let pre = &c.state["preedit"];
                let s = pre["text"].as_str().unwrap_or_default();
                let value = text(s);
                if !s.is_empty() {
                    ibus_text_append_attribute(value, 1, 1, 0, s.chars().count() as i32)
                }
                ibus_engine_update_preedit_text_with_mode(
                    engine,
                    value,
                    pre["cursor"].as_u64().unwrap_or_default() as u32,
                    (pre["visible"] == true) as i32,
                    0,
                );
                if props && c.enabled {
                    properties(engine, c);
                }
            }
            signal(
                self.conn,
                STATE,
                STATE_IF,
                c"StateChanged",
                &[var(&c.id), var(&c.state.to_string())],
            );
        }
        if c.focused || self.current.is_none() {
            self.current = Some(k)
        }
        if self.current == Some(k) {
            self.draw()
        }
    }
    fn action(&mut self, id: &str, revision: u64, op: &str, value: &str) -> bool {
        let Some((&k, c)) = self.contexts.iter_mut().find(|(_, c)| c.id == id) else {
            return false;
        };
        let ok = c.action(&mut self.core, revision, op, value);
        if ok {
            self.publish(k, false, op == "mode");
        }
        ok
    }
    fn clear_all(&mut self) {
        for k in self.contexts.keys().copied().collect::<Vec<_>>() {
            if let Some(c) = self.contexts.get_mut(&k) {
                c.reset(&mut self.core)
            }
            self.publish(k, false, true)
        }
    }
    fn apply(&mut self, settings: &Value) -> std::result::Result<(), String> {
        self.core.apply(settings)?;
        self.clear_all();
        unsafe {
            signal(
                self.conn,
                PRODUCT,
                PRODUCT_IF,
                c"SettingsChanged",
                &[var(&self.core.view().to_string())],
            )
        }
        Ok(())
    }
    fn rpc(&mut self, request: &Value) -> std::result::Result<Value, String> {
        match request["op"].as_str().unwrap_or("") {
            "get" => Ok(self.core.view()),
            "apply" => {
                self.apply(&request["settings"])?;
                Ok(self.core.view())
            }
            "reset" => {
                self.apply(&store::defaults())?;
                Ok(self.core.view())
            }
            "settings" => {
                unsafe {
                    g_idle_add(show_settings, NIL);
                }
                Ok(json!({"opened":true}))
            }
            "learning-status" => Ok(self.core.store.status()),
            "reload-lexicon" => {
                self.core.store.reload()?;
                self.clear_all();
                Ok(self.core.store.status())
            }
            _ => Err("Unknown operation".into()),
        }
    }
}
pub fn panel_action(context: &str, revision: u64, action: &str, value: &str) -> bool {
    with(|a| a.action(context, revision, action, value)).unwrap_or(false)
}
pub fn apply_settings(settings: Value) -> std::result::Result<(), String> {
    with(|a| a.apply(&settings)).unwrap_or_else(|| Err("Service busy".into()))
}
pub fn open_settings() {
    if let Some(settings) = with(|a| a.core.settings.clone()) {
        ui::settings(&settings)
    }
}
unsafe extern "C" fn show_settings(_: P) -> i32 {
    open_settings();
    0
}
unsafe extern "C" fn redraw(_: P) -> i32 {
    with(|a| {
        a.drawing = false;
        let state = a
            .current
            .and_then(|k| a.contexts.get(&k))
            .map(|c| &c.state)
            .unwrap_or(&Value::Null);
        ui::render(state, &a.core.settings)
    });
    0
}
unsafe extern "C" fn on_key(engine: P, k: u32, _code: u32, m: u32, _: P) -> i32 {
    with(|a| {
        let id = engine as usize;
        let Some(c) = a.contexts.get_mut(&id) else {
            return 0;
        };
        let mode = c.english;
        let (handled, publish) = c.key(&mut a.core, k, m);
        let changed = c.english != mode;
        if publish {
            a.publish(id, false, changed)
        }
        handled as i32
    })
    .unwrap_or(0)
}
fn update(engine: P, props: bool, mutate: impl FnOnce(&mut Context, &mut Core)) {
    with(|a| {
        let k = engine as usize;
        if let Some(c) = a.contexts.get_mut(&k) {
            mutate(c, &mut a.core);
            a.publish(k, false, props)
        }
    });
}
unsafe extern "C" fn focus_in(e: P, _: P) {
    update(e, true, |c, s| c.focus(s, true))
}
unsafe extern "C" fn focus_out(e: P, _: P) {
    update(e, false, |c, s| c.focus(s, false))
}
unsafe extern "C" fn enable(e: P, _: P) {
    update(e, true, |c, s| {
        c.enabled = true;
        c.reset(s)
    })
}
unsafe extern "C" fn disable(e: P, _: P) {
    update(e, false, |c, s| {
        c.enabled = false;
        c.reset(s)
    })
}
unsafe extern "C" fn reset(e: P, _: P) {
    update(e, false, |c, s| c.reset(s))
}
unsafe extern "C" fn content(e: P, p: u32, h: u32, _: P) {
    update(e, true, |c, s| c.content(s, p, h))
}
unsafe extern "C" fn caret(e: P, x: i32, y: i32, w: i32, h: i32, _: P) {
    with(|a| {
        let k = e as usize;
        if a.contexts.get_mut(&k).is_some_and(|c| c.caret(x, y, w, h)) {
            a.publish(k, true, false)
        }
    });
}
unsafe extern "C" fn activate(e: P, name: S, _state: u32, _: P) {
    match CStr::from_ptr(name).to_bytes() {
        b"Settings" => open_settings(),
        b"InputMode" => update(e, true, |c, s| {
            if !c.blocked() {
                c.reset(s);
                c.english = !c.english
            }
        }),
        _ => {}
    }
}
unsafe extern "C" fn page_up(e: P, _: P) {
    on_key(e, 0xff55, 0, 0, NIL);
}
unsafe extern "C" fn page_down(e: P, _: P) {
    on_key(e, 0xff56, 0, 0, NIL);
}
unsafe extern "C" fn up(e: P, _: P) {
    on_key(e, 0xff52, 0, 0, NIL);
}
unsafe extern "C" fn down(e: P, _: P) {
    on_key(e, 0xff54, 0, 0, NIL);
}
unsafe extern "C" fn destroy(e: P, _: P) {
    with(|a| {
        let k = e as usize;
        if let Some(c) = a.contexts.remove(&k) {
            signal(a.conn, STATE, STATE_IF, c"ContextRemoved", &[var(&c.id)]);
            if a.current == Some(k) {
                a.current = None;
                a.core.decoder.reset();
                a.draw()
            }
        }
    });
}
unsafe extern "C" fn create_engine(_factory: P, name: S, _: P) -> P {
    if CStr::from_ptr(name) != ENGINE {
        return NIL;
    }
    with(|a| {
        a.sequence += 1;
        let path = cs(&format!(
            "/org/freedesktop/IBus/Engine/ServerIME/{}",
            a.sequence
        ));
        let engine = ibus_engine_new(ENGINE.as_ptr(), path.as_ptr(), a.conn);
        if engine.is_null() {
            return NIL;
        }
        let mut c = Context::new(format!("engine-{}-{}", a.nonce, a.sequence));
        c.snapshot(&a.core);
        a.contexts.insert(engine as usize, c);
        for (name, cb) in [
            (c"process-key-event", on_key as P),
            (c"focus-in", focus_in as P),
            (c"focus-out", focus_out as P),
            (c"enable", enable as P),
            (c"disable", disable as P),
            (c"reset", reset as P),
            (c"set-content-type", content as P),
            (c"set-cursor-location", caret as P),
            (c"property-activate", activate as P),
            (c"destroy", destroy as P),
            (c"page-up", page_up as P),
            (c"page-down", page_down as P),
            (c"cursor-up", up as P),
            (c"cursor-down", down as P),
        ] {
            connect(engine, name, cb)
        }
        engine
    })
    .unwrap_or(NIL)
}
unsafe extern "C" fn call(_: P, _: S, _: S, _: S, method: S, args: P, inv: P, _: P) {
    let reply=with(|app|->Option<P>{
        let op=CStr::from_ptr(method).to_bytes();
        Some(match op{
            b"Call"=>{
                let payload=arg(args,0);
                let result=if payload.len()>65536{Err("Request too large".to_owned())}
                    else {serde_json::from_str::<Value>(&payload).map_err(|_|"Invalid JSON".to_string()).and_then(|req|app.rpc(&req))};
                let body=match result{
                    Ok(result)=>json!({"ok":true,"result":result}),
                    Err(e)=>json!({"ok":false,"errors":[{"code":"product-error","path":"","message":e}]}),
                };
                var(&body.to_string())
            }
            b"Geometry"=>{
                let mut geo=ui::geometry();
                if geo.is_object(){geo["settings_revision"]=json!(app.core.version);}
                var(&geo.to_string())
            }
            b"ListContexts"=>{
                let mut ids=app.contexts.values().map(|c|cs(&c.id)).collect::<Vec<_>>();
                ids.sort();
                let list=ids.iter().map(|s|s.as_ptr()).collect::<Vec<_>>();
                g_variant_new_strv(list.as_ptr(),list.len() as isize)
            }
            b"GetState"=>{
                let id=arg(args,0);
                let c=app.contexts.values().find(|c|c.id==id)?;
                var(&c.state.to_string())
            }
            b"SelectCandidate"|b"Page"|b"SetMode"=>{
                let id=arg(args,0);
                let version=read_arg(args,2,|v|g_variant_get_uint64(v));
                let (action,value)=match op{
                    b"SelectCandidate"=>("select",arg(args,1)),
                    b"Page"=>("page",read_arg(args,1,|v|g_variant_get_int32(v)).to_string()),
                    _=>("mode",arg(args,1)),
                };
                g_variant_new_boolean(app.action(&id,version,action,&value) as i32)
            }
            _=>return None,
        })
    }).flatten();
    if let Some(body) = reply {
        g_dbus_method_invocation_return_value(inv, tuple(&[body]))
    } else {
        g_dbus_method_invocation_return_dbus_error(
            inv,
            c"org.superpartner.ServerIME1.UnknownContext".as_ptr(),
            c"Unknown context".as_ptr(),
        )
    }
}
static VTABLE: VTable = VTable {
    method: call,
    unused: [0; 10],
};
unsafe fn register(conn: P, path: &CStr, iface: &CStr, xml: &str) -> Result<()> {
    let node = g_dbus_node_info_new_for_xml(cs(xml).as_ptr(), NIL);
    if node.is_null() {
        return Err("Invalid D-Bus XML".into());
    }
    let info = g_dbus_node_info_lookup_interface(node, iface.as_ptr());
    let registered = !info.is_null()
        && g_dbus_connection_register_object(conn, path.as_ptr(), info, &VTABLE, NIL, NIL, NIL)
            != 0;
    g_dbus_node_info_unref(node);
    if !registered {
        return Err("Cannot register D-Bus interface".into());
    }
    Ok(())
}
unsafe extern "C" fn disconnected(_: P, _: P) {
    with(|a| {
        a.failure = Some("IBus connection lost".into());
        g_main_loop_quit(a.main);
    });
}
unsafe extern "C" fn stop(main: P) -> i32 {
    g_main_loop_quit(main);
    0
}
unsafe extern "C" fn selected(bus: P, res: P, _: P) {
    with(|a| {
        let failure = if ibus_bus_set_global_engine_async_finish(bus, res, NIL) == 0 {
            Some("Cannot select server-ime".to_string())
        } else {
            std::fs::write(&a.ready, format!("{}\n", std::process::id()))
                .err()
                .map(|e| e.to_string())
        };
        if failure.is_some() {
            a.failure = failure;
            g_main_loop_quit(a.main)
        }
    });
}
unsafe fn connection() -> Result<(P, P)> {
    if std::env::var_os("IBUS_ADDRESS").is_none() {
        return Err("Missing explicit IBUS_ADDRESS".into());
    }
    ibus_init();
    let bus = ibus_bus_new();
    if bus.is_null() || ibus_bus_is_connected(bus) == 0 {
        return Err("Cannot connect to IBus".into());
    }
    Ok((bus, ibus_bus_get_connection(bus)))
}
pub fn request(request: Value) -> Result<Value> {
    unsafe {
        let (_, conn) = connection()?;
        let reply = g_dbus_connection_call_sync(
            conn,
            NAME.as_ptr(),
            PRODUCT.as_ptr(),
            PRODUCT_IF.as_ptr(),
            c"Call".as_ptr(),
            tuple(&[var(&request.to_string())]),
            NIL,
            0,
            8000,
            NIL,
            NIL,
        );
        if reply.is_null() {
            return Err("Product service unavailable".into());
        }
        let raw = arg(reply, 0);
        g_variant_unref(reply);
        let mut v: Value = serde_json::from_str(&raw)?;
        if v["ok"] != true {
            return Err(v["errors"].to_string().into());
        }
        Ok(v["result"].take())
    }
}
pub fn run(args: &Args) -> Result<()> {
    std::env::set_var("GTK_IM_MODULE", "simple");
    std::env::remove_var("IBUS_USE_PORTAL");
    let core = Core::new(&args.home, args.config.clone(), args.data.clone())?;
    ui::init()?;
    unsafe {
        let (bus, conn) = connection()?;
        for name in [NAME, PANEL_NAME] {
            if ibus_bus_request_name(bus, name.as_ptr(), 4) != 1 {
                return Err("Server IME is already running".into());
            }
        }
        let main = g_main_loop_new(NIL, 0);
        let icon = cs(&args
            .home
            .join("platform/server_ime/icons/server-ime-zh.svg")
            .to_string_lossy());
        let nonce = std::fs::read_to_string("/proc/sys/kernel/random/uuid")?
            .trim()
            .replace('-', "");
        APP.with(|cell| {
            *cell.borrow_mut() = Some(App {
                core,
                conn,
                main,
                ready: args.file("service.ready"),
                failure: None,
                contexts: HashMap::new(),
                sequence: 0,
                nonce,
                current: None,
                drawing: false,
            })
        });
        register(conn, STATE, STATE_IF, include_str!("bus/state.xml"))?;
        register(conn, PRODUCT, PRODUCT_IF, include_str!("bus/product.xml"))?;
        register(conn, PANEL, PANEL_IF, include_str!("bus/panel.xml"))?;
        let factory = ibus_factory_new(conn);
        connect(factory, c"create-engine", create_engine as P);
        connect(bus, c"disconnected", disconnected as P);
        let empty = c"".as_ptr();
        let license = c"GPL-3.0-or-later".as_ptr();
        let component = ibus_component_new(
            ENGINE.as_ptr(),
            c"Server IME".as_ptr(),
            cs(env!("CARGO_PKG_VERSION")).as_ptr(),
            license,
            c"platform".as_ptr(),
            empty,
            empty,
            empty,
        );
        let desc = ibus_engine_desc_new(
            ENGINE.as_ptr(),
            c"服务器输入法".as_ptr(),
            c"本地中文拼音".as_ptr(),
            c"zh_CN".as_ptr(),
            license,
            c"platform".as_ptr(),
            icon.as_ptr(),
            c"us".as_ptr(),
        );
        ibus_component_add_engine(component, desc);
        if ibus_bus_register_component(bus, component) == 0 {
            return Err("Cannot register IBus component".into());
        }
        for signum in [libc::SIGINT, libc::SIGTERM] {
            g_unix_signal_add(signum, stop, main);
        }
        ibus_bus_set_global_engine_async(bus, ENGINE.as_ptr(), 8000, NIL, selected, NIL);
        g_main_loop_run(main);
        ui::shutdown();
        ibus_object_destroy(factory);
        let mut app = APP.with(|cell| cell.take()).unwrap();
        g_main_loop_unref(main);
        if let Some(e) = app.failure.take() {
            return Err(e.into());
        }
    }
    Ok(())
}
