// whelk-bar -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The bar engine split out of [whelk](https://github.com/jjba23/whelk).
//!
//! A host describes bars as typed [`bar::BarSettings`], supplies one widget per
//! configured module and a stylesheet, and gets a presented layer-shell bar
//! back.  The project owns placement, folding, auto-hide, the module host and
//! the keyboard/accessibility path; it does not depend on WheLK.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod a11y;
pub mod appmenu;
pub mod atspi;
pub mod autohide;
pub mod bar;
pub mod barmodule;
pub mod barmonitors;
pub mod chord;
pub mod clockbar;
pub mod command;
pub mod desktop;
pub mod foreign_toplevel;
pub mod format;
pub mod globalmenu;
pub mod json;
pub mod menuapps;
pub mod menubar;
pub mod menuprobe;
pub mod menusearch;
pub mod menuwatch;
pub mod modules;
pub mod riverstatus;
pub mod session;
pub mod shortcutmaps;
pub mod sources;
pub mod style;
pub mod surface;
pub mod taskbar;
pub mod traymenu;
pub mod windowbar;
pub mod workspacebar;
pub mod workspaces;

/// The version of this crate, for a host's about page.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
