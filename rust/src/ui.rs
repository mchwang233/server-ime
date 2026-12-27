// SPDX-License-Identifier: GPL-3.0-or-later
//! GTK and IBus share one GLib main context. Keep only the displayed page,
//! never a history of snapshots. Actions leave the borrow before re-entering IBus.
mod ffi;
mod panel;
mod settings;
mod tray;

use ffi::*;
use panel::Panel;
use serde_json::{json, Value};
use std::cell::RefCell;

thread_local! {
    static UI: RefCell<Option<Panel>> = const { RefCell::new(None) };
}

fn with_ui<T>(f: impl FnOnce(&Panel) -> T) -> Option<T> {
    UI.with(|slot| slot.try_borrow().ok()?.as_ref().map(f))
}

pub fn init() -> Result<(), String> {
    unsafe {
        if gtk_init_check(NIL, NIL) == 0 {
            return Err("无法连接 GTK 显示服务，请检查 DISPLAY 和 XAUTHORITY".into());
        }
        UI.with(|slot| {
            slot.borrow_mut().get_or_insert_with(|| Panel::new());
        });
    }
    Ok(())
}

pub fn render(state: &Value, settings: &Value) {
    UI.with(|slot| {
        if let Some(panel) = slot.borrow_mut().as_mut() {
            unsafe {
                panel.update(state, settings);
            }
        }
    });
}

pub fn geometry() -> Value {
    with_ui(|panel| unsafe { panel.geometry() }).unwrap_or_else(|| json!({"panel":null, "rows":[]}))
}

fn panel_action(action: &str, value: &str) {
    if let Some((id, revision)) = with_ui(|ui| (ui.context.clone(), ui.revision)) {
        if !id.is_empty() {
            crate::panel_action(&id, revision, action, value);
        }
    }
}

pub fn settings(settings: &Value) {
    settings::show(settings);
}

pub fn shutdown() {
    settings::shutdown();
    let ui = UI.with(|slot| slot.borrow_mut().take());
    if let Some(ui) = ui {
        unsafe { ui.close() };
    }
}
