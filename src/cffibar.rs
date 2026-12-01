// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The CFFI reading: a widget from a shared library.
//!
//! Waybar's `cffi` module loads a GTK 3 widget from a `.so`.  Bálkr is a GTK 4
//! bar, so that ABI cannot be reused: a GTK 3 widget cannot be packed into a
//! GTK 4 window.  This is the same idea for this toolkit, and it is deliberately
//! four functions (see `protocol/balkr-module.h`):
//!
//! ```c
//! guint32 balkr_module_abi(void);       /* 1 */
//! GtkWidget *balkr_module_create(void);
//! void balkr_module_update(GtkWidget *);  /* optional */
//! void balkr_module_destroy(GtkWidget *); /* optional */
//! ```
//!
//! The library is loaded with `dlopen`, its ABI is checked before anything is
//! called, and the widget it creates is packed into the reading.  The library
//! is never unloaded: a GTK widget can outlive its tree's last reference in a
//! signal handler, and unloading code that a live object still points at is
//! the one mistake this module cannot recover from.
//!
//! A module that cannot be loaded is left out of the bar with one diagnostic,
//! never a crash and never a blank gap that looks like a reading.

use std::ffi::{CStr, CString, c_void};
use std::mem;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::modules::ModuleContext;

/// The only ABI this build speaks.  A library that says anything else is
/// refused before a single GTK call is made into it.
pub const ABI: u32 = 1;
pub const DEFAULT_INTERVAL_SECONDS: u32 = 1;

type AbiFn = unsafe extern "C" fn() -> u32;
type CreateFn = unsafe extern "C" fn() -> *mut gtk::ffi::GtkWidget;
type UpdateFn = unsafe extern "C" fn(*mut gtk::ffi::GtkWidget);
type DestroyFn = unsafe extern "C" fn(*mut gtk::ffi::GtkWidget);

/// The shared library the module names, if it names one.
pub fn module_path(module: &ModuleSpec) -> Option<PathBuf> {
    module
        .text("module-path")
        .or_else(|| module.text("path"))
        .map(|path| path.trim().to_owned())
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

struct Loaded {
    create: CreateFn,
    update: Option<UpdateFn>,
    destroy: Option<DestroyFn>,
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let path = module_path(module)?;
    let loaded = load(&path)?;
    let interval = module
        .integer("interval")
        .map(|seconds| seconds.clamp(1, 3600) as u32)
        .unwrap_or(DEFAULT_INTERVAL_SECONDS);
    let (root, host) = ModuleHost::new(
        module,
        interval,
        context.spacing,
        context.icon_font.as_deref(),
    );

    let pointer = unsafe { (loaded.create)() };

    if pointer.is_null() {
        eprintln!(
            "balkr: cffi: {} returned no widget; the reading is left out",
            path.display()
        );

        return None;
    }

    let widget: gtk::Widget = unsafe { gtk::glib::translate::from_glib_none(pointer) };

    root.append(&widget);

    let update = loaded.update;
    let shared = Rc::new(pointer);
    let update_shared = Rc::clone(&shared);

    host.start(move |_host| {
        if let Some(update) = update {
            unsafe { update(*update_shared) };
        }
    });

    if let Some(destroy) = loaded.destroy {
        let shared = Rc::clone(&shared);

        root.connect_destroy(move |_| unsafe { destroy(*shared) });
    }

    Some(root)
}

/// Open `path`, find the ABI's symbols and check the version.  Every failure is
/// a diagnostic and `None`.
fn load(path: &Path) -> Option<Loaded> {
    let bytes = path.as_os_str().as_bytes();
    let name = CString::new(bytes).ok()?;

    // SAFETY: `name` is a NUL-terminated path, and the handle is intentionally
    // never closed (see the module docs).
    let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };

    if handle.is_null() {
        eprintln!(
            "balkr: cffi: could not load {}: {}",
            path.display(),
            last_error()
        );

        return None;
    }

    let abi: AbiFn = unsafe { symbol(handle, c"balkr_module_abi")? };
    let create: CreateFn = unsafe { symbol(handle, c"balkr_module_create")? };

    // SAFETY: the plugin promises this function returns the ABI it was built
    // against, and the symbol was found under the documented name.
    let version = unsafe { abi() };

    if version != ABI {
        eprintln!(
            "balkr: cffi: {} speaks ABI {version}; this build speaks ABI {ABI}",
            path.display()
        );

        return None;
    }

    let update = unsafe { optional_symbol(handle, c"balkr_module_update") };
    let destroy = unsafe { optional_symbol(handle, c"balkr_module_destroy") };

    Some(Loaded {
        create,
        update,
        destroy,
    })
}

unsafe fn symbol<T: Copy>(handle: *mut c_void, name: &CStr) -> Option<T> {
    let address = unsafe { libc::dlsym(handle, name.as_ptr()) };

    if address.is_null() {
        eprintln!(
            "balkr: cffi: {} has no {}",
            last_error(),
            name.to_string_lossy()
        );

        return None;
    }

    // SAFETY: the library documents this symbol with this C signature; the ABI
    // version was checked before any of these are called.
    Some(unsafe { mem::transmute_copy(&address) })
}

unsafe fn optional_symbol<T: Copy>(handle: *mut c_void, name: &CStr) -> Option<T> {
    let address = unsafe { libc::dlsym(handle, name.as_ptr()) };

    if address.is_null() {
        return None;
    }

    // SAFETY: as above; the optional symbols share the documented signatures.
    Some(unsafe { mem::transmute_copy(&address) })
}

fn last_error() -> String {
    // SAFETY: dlerror returns either NULL or a NUL-terminated string owned by
    // the loader until the next dlerror call.
    let error = unsafe { libc::dlerror() };

    if error.is_null() {
        return "no diagnostic".to_owned();
    }

    // SAFETY: the pointer above is a valid C string while it is not cleared.
    unsafe { CStr::from_ptr(error) }
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_module_names_its_library() {
        let mut module = ModuleSpec {
            kind: "cffi".to_owned(),
            options: Default::default(),
        };

        module.options.insert(
            "module-path".to_owned(),
            crate::bar::SchemeValue::Text("/opt/plug/wb_example.so".to_owned()),
        );

        assert_eq!(
            module_path(&module),
            Some(PathBuf::from("/opt/plug/wb_example.so"))
        );
    }

    #[test]
    fn a_module_without_a_path_is_left_out() {
        let module = ModuleSpec {
            kind: "cffi".to_owned(),
            options: Default::default(),
        };

        assert_eq!(module_path(&module), None);
    }

    #[test]
    fn a_library_that_is_not_there_is_a_diagnostic_not_a_crash() {
        assert!(load(Path::new("/nonexistent/balkr-plugin.so")).is_none());
    }
}
