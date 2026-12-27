// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared model ABI loader for the conversion engine and dictionary tools.
use std::ffi::{c_char, c_void, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Mutex;

// libpinyin returns static ChewingKey and ChewingKeyRest pointers.
pub(crate) static PINYIN: Mutex<()> = Mutex::new(());

pub(crate) type P = *mut c_void;
pub(crate) type S = *const c_char;
pub(crate) struct Library(pub(crate) P);
impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            libc::dlclose(self.0);
        }
    }
}

pub(crate) fn path_string(path: &Path) -> Result<CString, String> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| "invalid runtime path".into())
}

pub(crate) fn libraries(root: &Path, names: &[&str]) -> Result<Vec<Library>, String> {
    names
        .iter()
        .map(|name| {
            let path = path_string(&root.join(name))?;
            // Dependencies are opened in SONAME order. Keep them local so these
            // models do not replace the application's GTK or IBus dependencies.
            let ptr = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if ptr.is_null() {
                let why = unsafe { string(libc::dlerror()) };
                return Err(format!("loading {name} failed: {why}"));
            }
            Ok(Library(ptr))
        })
        .collect()
}

pub(crate) unsafe fn string(ptr: S) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

// Resolve each symbol with the signature in sime_libime.cpp or pinyin.h.
// Keep the associated handles alive until all native objects are released.
macro_rules! api {
    ($name:ident { $($symbol:ident ($($arg:ty),*) -> $ret:ty;)* }) => {
        struct $name {
            _handles: Vec<$crate::model_ffi::Library>,
            $($symbol: unsafe extern "C" fn($($arg),*) -> $ret,)*
        }
        impl $name {
            fn load(handles: Vec<$crate::model_ffi::Library>) -> std::result::Result<Self,String> {
                let lib = handles.last().ok_or("missing decoder library")?.0;
                $(let $symbol = unsafe {
                    let ptr = libc::dlsym(lib,concat!(stringify!($symbol),"\0").as_ptr().cast());
                    if ptr.is_null() { return Err(format!("missing {}",stringify!($symbol))); }
                    std::mem::transmute::<P,unsafe extern "C" fn($($arg),*) -> $ret>(ptr)
                };)*
                Ok(Self{_handles:handles,$($symbol,)*})
            }
        }
    }
}

pub(crate) use api;

pub(crate) fn validate_data(dir: &Path) -> Result<(), String> {
    for name in [
        "bigram.db",
        "pinyin_index.bin",
        "phrase_index.bin",
        "gb_char.bin",
        "gbk_char.bin",
        "opengram.bin",
        "merged.bin",
        "addon_pinyin_index.bin",
        "addon_phrase_index.bin",
    ] {
        if !dir.join(name).is_file() {
            return Err(format!("missing libpinyin data: {name}"));
        }
    }
    let config = std::fs::read_to_string(dir.join("table.conf")).map_err(|e| e.to_string())?;
    for version in [
        "binary format version:6",
        "model data version:14",
        "database format:BerkeleyDB",
    ] {
        if !config.lines().any(|s| s == version) {
            return Err(format!("incompatible libpinyin data: expected {version}"));
        }
    }
    Ok(())
}
