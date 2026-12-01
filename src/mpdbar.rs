// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The MPD reading on the bar: the track, and the player's three verbs.
//!
//! The socket work lives in [`crate::mpd`] and runs on a worker thread: a
//! refresh that waits for a server which is not there must not wait on the main
//! loop, which is what paints every other reading.  The reading is asked for
//! once when the module starts and then on its interval; the last answer stays
//! on the bar while the next one is in flight.
//!
//! A click toggles play/pause, the middle button is next, the right button is
//! previous, and the wheel moves the volume.  A configured command still wins
//! its own button, exactly as it does on the `mpris` tile.

use std::cell::Cell;
use std::env;
use std::rc::Rc;
use std::sync::mpsc::{self, TryRecvError};
use std::time::Duration;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::bar::ModuleSpec;
use crate::barmodule::{ModuleHost, WeakModuleHost};
use crate::format;
use crate::icons;
use crate::modules::ModuleContext;
use crate::mpd::{self, Control, Reading, State};

pub const DEFAULT_INTERVAL_SECONDS: u32 = 2;
pub const DEFAULT_MAX_LENGTH: i32 = 40;

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let spec = module.clone();
    let (root, host) = ModuleHost::new(
        module,
        DEFAULT_INTERVAL_SECONDS,
        context.spacing,
        context.icon_font.as_deref(),
    );

    if let Some(label) = host.add_label() {
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_xalign(0.0);
    }

    let target = Target::from_module(module);
    let state = Rc::new(Cell::new(State::Stopped));
    let pending = Rc::new(Cell::new(false));

    host.start({
        let target = target.clone();
        let state = Rc::clone(&state);
        let pending = Rc::clone(&pending);
        let weak = host.downgrade();

        move |_host| refresh(&spec, &target, &weak, &state, &pending)
    });

    attach_controls(&root, &host, &target, &state);

    Some(root)
}

/// Where the server is and how to open it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    host: String,
    port: u16,
    password: Option<String>,
}

impl Target {
    fn from_module(module: &ModuleSpec) -> Self {
        let configured = module
            .text("host")
            .or_else(|| env::var("MPD_HOST").ok())
            .unwrap_or_default();
        let (host_password, host) = mpd::split_host(&configured);
        let password = module
            .text("password")
            .filter(|password| !password.is_empty())
            .or(host_password);
        let port = module
            .integer("port")
            .map(|port| port.clamp(1, 65_535) as u16)
            .or_else(|| {
                env::var("MPD_PORT")
                    .ok()
                    .and_then(|port| port.trim().parse().ok())
            })
            .unwrap_or(mpd::DEFAULT_PORT);

        Self {
            host,
            port,
            password,
        }
    }
}

/// Ask for the reading on a thread, then paint it on the main loop.  One
/// request at a time: a server that is slow is not asked twice.
fn refresh(
    module: &ModuleSpec,
    target: &Target,
    weak: &WeakModuleHost,
    state: &Rc<Cell<State>>,
    pending: &Rc<Cell<bool>>,
) {
    if pending.replace(true) {
        return;
    }

    let (sender, receiver) = mpsc::channel();
    let target = target.clone();

    std::thread::spawn(move || {
        let _ = sender.send(mpd::reading(
            &target.host,
            target.port,
            target.password.as_deref(),
        ));
    });

    let weak = weak.clone();
    let module = module.clone();
    let state = Rc::clone(state);
    let pending = Rc::clone(pending);

    gtk::glib::timeout_add_local(Duration::from_millis(50), move || {
        let reading = match receiver.try_recv() {
            Ok(reading) => reading,
            Err(TryRecvError::Empty) => return gtk::glib::ControlFlow::Continue,
            Err(TryRecvError::Disconnected) => {
                pending.set(false);

                return gtk::glib::ControlFlow::Break;
            }
        };

        pending.set(false);

        if let Some(host) = weak.upgrade() {
            paint(&module, &host, reading.as_ref(), &state);
        }

        gtk::glib::ControlFlow::Break
    });
}

fn paint(module: &ModuleSpec, host: &ModuleHost, reading: Option<&Reading>, state: &Cell<State>) {
    let show_off = module.boolean("show-off?").unwrap_or(false);

    for class in ["playing", "paused", "stopped", "off"] {
        host.remove_class(class);
    }

    let Some(reading) = reading.filter(|reading| show_off || !reading.display_title().is_empty())
    else {
        if show_off {
            host.set_visible(true);
            host.add_class("off");
            host.present_icon(
                module.text("off-format").as_deref().unwrap_or("no MPD"),
                icons::MPD,
                &[],
            );
        } else {
            host.set_visible(false);
        }

        return;
    };

    host.set_visible(true);
    state.set(reading.state);
    host.add_class(match reading.state {
        State::Playing => "playing",
        State::Paused => "paused",
        State::Stopped => "stopped",
    });

    let max_length = module
        .integer("max-length")
        .unwrap_or(i64::from(DEFAULT_MAX_LENGTH))
        .clamp(0, i64::from(i32::MAX)) as i32;
    let title = if max_length > 0 {
        format::truncate_utf8(&reading.display_title(), max_length)
    } else {
        reading.display_title()
    };
    let elapsed = reading.elapsed();
    let duration = reading.duration();
    let progress = format!("{}%", reading.progress());
    let volume = reading
        .volume
        .map(|volume| volume.to_string())
        .unwrap_or_default();
    let song = reading
        .song
        .map(|song| song.to_string())
        .unwrap_or_default();
    let playlist = reading
        .playlist_length
        .map(|length| length.to_string())
        .unwrap_or_default();
    let values = [
        ("title", title.as_str()),
        ("artist", reading.artist.as_str()),
        ("album", reading.album.as_str()),
        ("state", reading.state.name()),
        ("elapsed", elapsed.as_str()),
        ("duration", duration.as_str()),
        ("progress", progress.as_str()),
        ("volume", volume.as_str()),
        ("song", song.as_str()),
        ("playlistlength", playlist.as_str()),
    ];
    let format = host
        .settings()
        .format
        .as_deref()
        .unwrap_or("{icon} {title}");
    let icon = host
        .settings()
        .icon
        .as_deref()
        .unwrap_or_else(|| reading.state.icon());

    host.present_with(format, icon, host.settings().tooltip.as_deref(), &values);

    if host.settings().tooltip.is_none() {
        host.set_tooltip(&tooltip(reading, &elapsed, &duration));
    }
}

fn tooltip(reading: &Reading, elapsed: &str, duration: &str) -> String {
    let mut lines = Vec::new();

    lines.push(reading.display_title());

    let artist = reading.artist.trim();
    let album = reading.album.trim();

    match (artist.is_empty(), album.is_empty()) {
        (false, false) => lines.push(format!("{artist} — {album}")),
        (false, true) => lines.push(artist.to_owned()),
        (true, false) => lines.push(album.to_owned()),
        (true, true) => {}
    }

    lines.push(format!("{} · {elapsed} / {duration}", reading.state.name()));

    if let Some(volume) = reading.volume {
        lines.push(format!("Volume {volume}%"));
    }

    lines.join("\n")
}

fn attach_controls(root: &gtk::Box, host: &ModuleHost, target: &Target, state: &Rc<Cell<State>>) {
    let actions = &host.settings().actions;
    let mut pointer = false;

    for (button, configured, control) in [
        (gtk::gdk::BUTTON_PRIMARY, actions.primary.is_some(), None),
        (
            gtk::gdk::BUTTON_MIDDLE,
            actions.middle.is_some(),
            Some(Control::Next),
        ),
        (
            gtk::gdk::BUTTON_SECONDARY,
            actions.secondary.is_some(),
            Some(Control::Previous),
        ),
    ] {
        if configured {
            continue;
        }

        let gesture = gtk::GestureClick::new();
        let target = target.clone();
        let state = Rc::clone(state);

        gesture.set_button(button);
        gesture.connect_pressed(move |_, _, _, _| {
            let control = control.unwrap_or(Control::Toggle {
                playing: state.get() == State::Playing,
            });

            send(&target, control);
        });
        root.add_controller(gesture);
        pointer = true;
    }

    if !actions.has_scroll() {
        let controller = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let target = target.clone();

        controller.connect_scroll(move |_, _, dy| {
            if dy < 0.0 {
                send(&target, Control::VolumeUp);
            } else if dy > 0.0 {
                send(&target, Control::VolumeDown);
            }

            gtk::glib::Propagation::Stop
        });
        root.add_controller(controller);
        pointer = true;
    }

    if pointer {
        root.set_cursor_from_name(Some("pointer"));
    }
}

/// A control is one short write; it still gets its own thread so a server that
/// stopped answering cannot hold the bar's turn.
fn send(target: &Target, control: Control) {
    let target = target.clone();

    std::thread::spawn(move || {
        let _ = mpd::control(
            &target.host,
            target.port,
            target.password.as_deref(),
            control,
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_reads_the_environment_and_the_configuration() {
        let mut module = ModuleSpec {
            kind: "mpd".to_owned(),
            options: Default::default(),
        };

        module.options.insert(
            "host".to_owned(),
            crate::bar::SchemeValue::Text("secret@music".to_owned()),
        );
        module
            .options
            .insert("port".to_owned(), crate::bar::SchemeValue::Integer(6602));

        let target = Target::from_module(&module);

        assert_eq!(target.host, "music");
        assert_eq!(target.port, 6602);
        assert_eq!(target.password.as_deref(), Some("secret"));
    }
}
