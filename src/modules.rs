// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The modules a bar can build on its own.
//!
//! A host may still supply every widget through [`crate::surface::BarHost`].
//! This table is the other half: the readings that are about the bar's own
//! session (the global menu, windows, workspaces and the clock) and the ones
//! that read the machine (processor, memory, disk, temperature, audio, JACK,
//! sndio, Cava, backlight, battery and UPower, power profile, inhibitors,
//! privacy, GameMode, failed units, Caps Lock, network, Wi-Fi, WWAN, GPS,
//! Bluetooth, MPD and MPRIS players, images, cffi widgets, the keyboard layout
//! and the tray) live here, so a standalone bar gets a useful row
//! without a shell behind it.  A host that wants its own extra modules builds
//! those itself and falls back to this table for the kinds it does not own.

use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;

use crate::appmenu;
use crate::audiobar;
use crate::backlightbar;
use crate::bar::{BarSettings, ModuleSpec};
use crate::batterybar;
use crate::bluetoothbar;
use crate::cavabar;
use crate::cffibar;
use crate::clockbar;
use crate::cpubar;
use crate::custombar;
use crate::diskbar;
use crate::gamemodebar;
use crate::globalmenu;
use crate::gpsbar;
use crate::imagebar;
use crate::inhibitbar;
use crate::jackbar;
use crate::keyboardbar;
use crate::languagebar;
use crate::memorybar;
use crate::menuapps::MenuSources;
use crate::mpdbar;
use crate::mprisbar;
use crate::nightlightbar;
use crate::powerprofilebar;
use crate::privacybar;
use crate::session::Session;
use crate::sndiobar;
use crate::surface::BarHost;
use crate::systemdbar;
use crate::taskbar;
use crate::temperaturebar;
use crate::traybar;
use crate::upowerbar;
use crate::wifibar;
use crate::windowbar;
use crate::workspacebar;
use crate::wwanbar;

/// The session and shared data a built-in bar module may need.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleContext {
    pub session: Session,
    pub spacing: i32,
    pub icon_font: Option<String>,
    /// The CSS id of the bar this module is being built for.  Popovers are
    /// separate toplevels, so they carry this in a class to keep one bar's
    /// stylesheet from painting another bar's panels.
    pub widget_id: String,
    pub bar: BarSettings,
    /// The settings file this run was given.  The start menu's own
    /// "Settings…" row opens it; it is not a second configuration authority.
    pub config: PathBuf,
    /// The dictionary and Orbit corpus the global menu reads.  It is shared,
    /// immutable data, not a second configuration authority.
    pub menu_sources: Rc<MenuSources>,
}

impl ModuleContext {
    pub fn from_bar(bar: &BarSettings, session: Session) -> Self {
        Self {
            session,
            spacing: bar.spacing,
            icon_font: bar.icon_font.clone(),
            widget_id: String::new(),
            bar: bar.clone(),
            config: crate::settings::default_config_path(),
            menu_sources: Rc::new(MenuSources::default()),
        }
    }

    /// Point the start menu's settings row at the file this run was given.
    pub fn with_config(mut self, config: impl Into<PathBuf>) -> Self {
        self.config = config.into();

        self
    }

    /// Give this context the unique CSS id of its bar.
    pub fn with_widget_id(mut self, widget_id: impl Into<String>) -> Self {
        self.widget_id = widget_id.into();

        self
    }
}

pub type ModuleFactory = fn(&ModuleSpec, &ModuleContext) -> Option<gtk::Box>;

/// The kinds this crate owns.  A host's own table is consulted first and this
/// one second, so a host can override any kind it wants.
const FACTORIES: &[(&str, ModuleFactory)] = &[
    ("audio", audiobar::module),
    ("backlight", backlightbar::module),
    ("battery", batterybar::module),
    ("bluetooth", bluetoothbar::module),
    ("cava", cavabar::module),
    ("cffi", cffibar::module),
    ("clock", clockbar::module),
    ("cpu", cpubar::module),
    ("custom", custombar::module),
    ("disk", diskbar::module),
    ("gamemode", gamemodebar::module),
    ("gps", gpsbar::module),
    ("image", imagebar::module),
    ("inhibit", inhibitbar::module),
    ("jack", jackbar::module),
    ("keyboard", keyboardbar::module),
    ("kveld", nightlightbar::module),
    ("language", languagebar::module),
    ("media-controls", mprisbar::controls_module),
    ("memory", memorybar::module),
    ("menu", globalmenu::module),
    ("mpd", mpdbar::module),
    ("mpris", mprisbar::module),
    ("network", wifibar::module),
    ("night-light", nightlightbar::module),
    ("power-profile", powerprofilebar::module),
    ("privacy", privacybar::module),
    ("sndio", sndiobar::module),
    ("start", appmenu::module),
    ("systemd-failed-units", systemdbar::module),
    ("tasks", taskbar::module),
    ("temperature", temperaturebar::module),
    ("tray", traybar::module),
    ("upower", upowerbar::module),
    ("wifi", wifibar::module),
    ("window", windowbar::module),
    ("workspaces", workspacebar::module),
    ("wwan", wwanbar::module),
];

pub fn factory(kind: &str) -> Option<ModuleFactory> {
    FACTORIES
        .iter()
        .find_map(|(candidate, factory)| (*candidate == kind).then_some(*factory))
}

pub fn supports(kind: &str) -> bool {
    factory(kind).is_some()
}

pub fn kinds() -> impl Iterator<Item = &'static str> {
    FACTORIES.iter().map(|(kind, _)| *kind)
}

/// Build one configured module, or leave it out with a diagnostic.
pub fn build(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let Some(factory) = factory(&module.kind) else {
        eprintln!(
            "balkr: module: unknown kind '{}': it is left out of the bar",
            module.kind
        );

        return None;
    };

    factory(module, context)
}

/// A host that builds every module this crate knows and nothing else.
///
/// Embedding a standalone bar is then one value: make a [`ModuleContext`] from
/// the bar and session, hand it to this host, and pass the host to
/// [`crate::surface::build`].  A shell with extra modules still implements
/// [`BarHost`] itself and consults [`factory`] for these kinds.
pub struct StandardHost {
    context: ModuleContext,
}

impl StandardHost {
    pub fn new(bar: &BarSettings, session: Session) -> Self {
        Self {
            context: ModuleContext::from_bar(bar, session),
        }
    }

    pub fn with_menu_sources(mut self, sources: Rc<MenuSources>) -> Self {
        self.context.menu_sources = sources;

        self
    }

    /// Point the start menu's settings row at the file this run was given.
    pub fn with_config(mut self, config: impl Into<PathBuf>) -> Self {
        self.context = self.context.with_config(config);

        self
    }

    /// Give every module this host builds the bar's unique CSS id.
    pub fn with_widget_id(mut self, widget_id: impl Into<String>) -> Self {
        self.context = self.context.with_widget_id(widget_id);

        self
    }
}

impl BarHost for StandardHost {
    fn module(&self, spec: &ModuleSpec) -> Option<gtk::Box> {
        factory(&spec.kind).and_then(|factory| factory(spec, &self.context))
    }

    fn css(&self, bar: &BarSettings, widget_id: &str) -> String {
        crate::style::base_css(widget_id, bar)
    }

    fn save_overflow(&self, _expanded: bool) {}
}
