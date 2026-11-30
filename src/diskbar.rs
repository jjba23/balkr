// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The disk usage of one mount point.
//!
//! `statvfs(3)` answers in blocks of a fragment size, so the reading is blocks
//! times fragment size, reported the way `df` reports it: used is total minus
//! free, and "free" is what an unprivileged process may still write -- the
//! blocks reserved for root stay out of it.
//!
//! A mount point that cannot be read paints a dash rather than hiding the
//! module: a bar pinned to `/mnt/usb` that is not mounted yet still has
//! something to say, and saying "there is no answer" is more useful than
//! silently moving the other readings along.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use gtk4 as gtk;

use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::format;
use crate::modules::ModuleContext;

pub const DEFAULT_INTERVAL_SECONDS: u32 = 30;
/// The mount point a `disk` module reads when no `#:path` is configured.
pub const DEFAULT_PATH: &str = "/";
pub const DEFAULT_FORMAT: &str = "{icon} {percentage}%";
pub const DEFAULT_ICON: &str = crate::icons::DISK;
pub const DEFAULT_TOOLTIP: &str = "{used} of {total} used · {free} free";

/// One filesystem's space, in kibibytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    pub total_kb: u64,
    /// Free blocks, including the ones reserved for root.
    pub free_kb: u64,
    /// Free blocks an unprivileged process may still write.
    pub available_kb: u64,
}

impl Usage {
    pub fn used_kb(&self) -> u64 {
        self.total_kb.saturating_sub(self.free_kb)
    }

    /// The used share as a whole percent, rounded half up, the same arithmetic
    /// `memorybar` uses so two percentages on one bar never disagree.
    pub fn percentage(&self) -> i32 {
        if self.total_kb == 0 {
            return 0;
        }

        let used = u128::from(self.used_kb());
        let total = u128::from(self.total_kb);

        ((used * 100 + total / 2) / total) as i32
    }
}

/// The usage of the filesystem `path` lives on, or `None` when it cannot be
/// asked (a missing directory, or a `statvfs` the kernel refuses).
pub fn usage_at(path: &Path) -> Option<Usage> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `statvfs` is a plain C struct for which all-zero is a valid
    // initial value, `path` is NUL-terminated and alive for the call, and the
    // struct is fully written by the kernel on success.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are valid for the duration of the call.
    let result = unsafe { libc::statvfs(path.as_ptr(), &mut stat) };

    if result != 0 {
        return None;
    }

    let fragment: u64 = stat.f_frsize;
    let bytes = |blocks: u64| blocks.saturating_mul(fragment) / 1024;

    Some(Usage {
        total_kb: bytes(stat.f_blocks),
        free_kb: bytes(stat.f_bfree),
        available_kb: bytes(stat.f_bavail),
    })
}

pub fn usage(path: &str) -> Option<Usage> {
    usage_at(Path::new(path))
}

/// The tooltip a mount point that cannot be read carries: the path, and the
/// plain truth about it.  The default tooltip's placeholders have no values to
/// render on this path, and a tooltip full of braces is worse than none.
pub fn unavailable_tooltip(path: &str) -> String {
    format!("{path} · not mounted or unreadable")
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let module = module.clone();
    let path = module
        .text("path")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_PATH.to_owned());
    let (root, host) = ModuleHost::new(
        &module,
        DEFAULT_INTERVAL_SECONDS,
        context.spacing,
        context.icon_font.as_deref(),
    );

    host.add_label();
    host.start(move |host| update(&path, host));

    Some(root)
}

fn update(path: &str, host: &ModuleHost) {
    let Some(usage) = usage(path) else {
        // The dash keeps the module in its place; the tooltip names the mount
        // point instead of leaving placeholders behind, or the last good
        // reading's numbers.
        let tooltip = unavailable_tooltip(path);

        host.present_with("—", DEFAULT_ICON, Some(tooltip.as_str()), &[]);

        return;
    };

    let percentage = usage.percentage().to_string();
    let used = format::str_gib(usage.used_kb());
    let total = format::str_gib(usage.total_kb);
    let free = format::str_gib(usage.free_kb);
    let available = format::str_gib(usage.available_kb);
    let values = [
        ("percentage", percentage.as_str()),
        ("used", used.as_str()),
        ("total", total.as_str()),
        ("free", free.as_str()),
        ("available", available.as_str()),
    ];
    // The mount point belongs in the tooltip, and it is not a reading: it is
    // put in front of the format so the placeholders below still render.
    let tooltip = format!("{path} · {DEFAULT_TOOLTIP}");

    host.present_default(DEFAULT_FORMAT, DEFAULT_ICON, &tooltip, &values);
}
