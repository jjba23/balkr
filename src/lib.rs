// sill -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The bar engine split out of [whelk](https://github.com/jjba23/whelk).
//!
//! A host describes bars as typed [`bar::BarSettings`], supplies one widget per
//! configured module and a stylesheet, and gets a presented layer-shell bar
//! back.  The project owns placement, folding, auto-hide, the module host and
//! the keyboard/accessibility path; it does not depend on WheLK.
//!
//! Two of the modules here describe how a standalone bar finds its
//! configuration and reaches the shell it belongs to: [`document`] decodes the
//! `bar.json` snapshot the shell writes, and [`client`] talks to the shell's
//! control socket.  Neither is needed by an embedded host, which already has
//! both.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod a11y;
pub mod applets;
pub mod appmenu;
pub mod atspi;
pub mod audiobar;
pub mod autohide;
pub mod backlightbar;
pub mod bar;
pub mod barmodule;
pub mod barmonitors;
pub mod batterybar;
pub mod bluetoothbar;
pub mod chord;
pub mod client;
pub mod clockbar;
pub mod command;
pub mod cpubar;
pub mod custombar;
pub mod desktop;
pub mod document;
pub mod foreign_toplevel;
pub mod format;
pub mod globalmenu;
pub mod guile;
pub mod inhibitbar;
pub mod inhibitors;
pub mod json;
pub mod keyboardbar;
pub mod languagebar;
pub mod level;
pub mod memorybar;
pub mod menuapps;
pub mod menubar;
pub mod menuprobe;
pub mod menusearch;
pub mod menuwatch;
pub mod modules;
pub mod mpris;
pub mod mprisbar;
pub mod nmcli;
pub mod power;
pub mod powerprofilebar;
pub mod riverstatus;
pub mod session;
pub mod settings;
pub mod shortcutmaps;
pub mod sources;
pub mod style;
pub mod surface;
pub mod taskbar;
pub mod tray;
pub mod traybar;
pub mod trayicon;
pub mod traymenu;
pub mod wifibar;
pub mod windowbar;
pub mod workspacebar;
pub mod workspaces;

/// The version of this crate, for a host's about page.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
