// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The bar engine split out of [whelk](https://github.com/jjba23/whelk).
//!
//! A host describes bars as typed [`bar::BarSettings`], supplies one widget per
//! configured module and a stylesheet, and gets a presented layer-shell bar
//! back.  The project owns placement, folding, auto-hide, the module host and
//! the keyboard/accessibility path.  The =balkr= program on top of it is a
//! complete bar: it reads its own Scheme configuration and its own menu corpus
//! with libguile, spawns the programs a click asks for (see [`actions`]), and
//! keeps the overflow shelf's state itself (see [`state`]).  No shell process
//! and no control socket are involved.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod a11y;
pub mod actions;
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
pub mod cavabar;
pub mod cffibar;
pub mod chord;
pub mod clockbar;
pub mod command;
pub mod cpubar;
pub mod custombar;
pub mod desktop;
pub mod diskbar;
pub mod display;
pub mod document;
pub mod foreign_toplevel;
pub mod format;
pub mod gamemodebar;
pub mod globalmenu;
pub mod gpsbar;
pub mod guile;
pub mod icons;
pub mod imagebar;
pub mod inhibitbar;
pub mod inhibitors;
pub mod jackbar;
pub mod json;
pub mod keyboardbar;
pub mod kveld;
pub mod languagebar;
pub mod level;
pub mod memorybar;
pub mod menuapps;
pub mod menubar;
pub mod menuprobe;
pub mod menusearch;
pub mod menuwatch;
pub mod modules;
pub mod mpd;
pub mod mpdbar;
pub mod mpris;
pub mod mprisbar;
pub mod nightlightbar;
pub mod nmcli;
pub mod power;
pub mod powerprofilebar;
pub mod privacybar;
pub mod radiopanel;
pub mod riverstatus;
pub mod session;
pub mod settings;
pub mod shortcutmaps;
pub mod sndiobar;
pub mod sources;
pub mod startactions;
pub mod state;
pub mod style;
pub mod surface;
pub mod systemdbar;
pub mod taskbar;
pub mod temperaturebar;
pub mod tray;
pub mod traybar;
pub mod trayicon;
pub mod traymenu;
pub mod upowerbar;
pub mod wifibar;
pub mod windowactions;
pub mod windowbar;
pub mod workspacebar;
pub mod workspaces;
pub mod wwanbar;

/// The version of this crate, for a host's about page.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
