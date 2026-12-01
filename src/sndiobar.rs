// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The sndio reading: the default output level, from `sndioctl`.
//!
//! sndio is the audio system OpenBSD ships and the rest of the world can run
//! beside PulseAudio.  `sndioctl` publishes the level as a fraction and the mute
//! switch as a flag; this module draws the same speaker the audio reading uses,
//! with the waves the level has.  A click mutes and unmutes, the wheel moves the
//! level five percent, and a configured command still wins its own button.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::command;
use crate::icons;
use crate::modules::ModuleContext;

pub const COMMAND: &str = "printf 'level:%s\\n' \"$(sndioctl -n output.level 2>/dev/null)\"; \
     printf 'mute:%s\\n' \"$(sndioctl -n output.mute 2>/dev/null)\"";
pub const DEFAULT_INTERVAL_SECONDS: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reading {
    /// 0…100.
    pub volume: i32,
    pub muted: bool,
    pub known: bool,
}

pub fn parse(text: &str) -> Reading {
    let mut level: Option<f64> = None;
    let mut muted = false;
    let mut known = false;

    for line in text.lines() {
        if let Some(value) = line.strip_prefix("level:") {
            let value = value.trim();

            if !value.is_empty() {
                level = value.parse::<f64>().ok();
                known = true;
            }
        } else if let Some(value) = line.strip_prefix("mute:") {
            let value = value.trim();

            if !value.is_empty() {
                muted = matches!(value, "1" | "true" | "on" | "yes");
                known = true;
            }
        }
    }

    let volume = level
        .map(|level| (level.clamp(0.0, 1.0) * 100.0 + 0.5) as i32)
        .unwrap_or(0);

    Reading {
        volume,
        muted,
        known,
    }
}

/// The line that moves the level by `delta` fractions, clamped to 0…1.  sndio
/// has no relative set, so the current level is read and the answer written.
pub fn level_command(delta: f64) -> String {
    format!(
        "l=$(sndioctl -n output.level 2>/dev/null); \
         [ -n \"$l\" ] || exit 0; \
         n=$(awk \"BEGIN{{v=$l+({delta}); if(v<0)v=0; if(v>1)v=1; printf \\\"%.3f\\\", v}}\"); \
         sndioctl output.level=$n"
    )
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let module = module.clone();
    let (root, host) = ModuleHost::new(
        &module,
        DEFAULT_INTERVAL_SECONDS,
        context.spacing,
        context.icon_font.as_deref(),
    );

    host.add_label();

    let reading = Rc::new(Cell::new(Reading::default()));

    host.start({
        let reading = Rc::clone(&reading);

        move |host| update(&module, host, &reading)
    });

    attach_defaults(&root, &host, &reading);

    Some(root)
}

fn attach_defaults(root: &gtk::Box, host: &ModuleHost, reading: &Rc<Cell<Reading>>) {
    let actions = &host.settings().actions;

    if actions.primary.is_none() {
        let gesture = gtk::GestureClick::new();

        gesture.set_button(gtk::gdk::BUTTON_PRIMARY);
        gesture.connect_pressed(|_, _, _, _| command::spawn("sndioctl output.mute=!"));
        root.add_controller(gesture);
    }

    if !actions.has_scroll() {
        let controller = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let state = Rc::clone(reading);

        controller.connect_scroll(move |_, _, dy| {
            if dy < 0.0 {
                command::spawn(&level_command(0.05));
                state.set(Reading {
                    volume: (state.get().volume + 5).min(100),
                    ..state.get()
                });
            } else if dy > 0.0 {
                command::spawn(&level_command(-0.05));
                state.set(Reading {
                    volume: (state.get().volume - 5).max(0),
                    ..state.get()
                });
            }

            gtk::glib::Propagation::Stop
        });
        root.add_controller(controller);
    }

    root.set_cursor_from_name(Some("pointer"));
}

fn update(module: &ModuleSpec, host: &ModuleHost, state: &Rc<Cell<Reading>>) {
    let callback_host = host.clone();
    let module = module.clone();
    let state = Rc::clone(state);
    let show_off = module.boolean("show-off?").unwrap_or(false);

    host.run_command(COMMAND, move |text| {
        let Some(text) = text else {
            return;
        };
        let reading = parse(&text);

        state.set(reading);
        callback_host.remove_class("off");
        callback_host.remove_class("muted");

        if !reading.known {
            if show_off {
                callback_host.set_visible(true);
                callback_host.add_class("off");
                callback_host.present_icon(
                    module
                        .text("unavailable-format")
                        .as_deref()
                        .unwrap_or("no sndio"),
                    icons::AUDIO_MUTED,
                    &[],
                );
            } else {
                callback_host.set_visible(false);
            }

            return;
        }

        callback_host.set_visible(true);

        let mut format = callback_host
            .settings()
            .format
            .clone()
            .unwrap_or_else(|| "{icon}".to_owned());
        let mut icon = callback_host
            .settings()
            .icon
            .clone()
            .unwrap_or_else(|| icons::audio(reading.volume, reading.muted).to_owned());

        if reading.muted {
            callback_host.add_class("muted");

            if let Some(muted) = module.text("muted-format") {
                format = muted;
            }

            if let Some(muted) = module.text("muted-icon") {
                icon = muted;
            }
        }

        let volume = reading.volume.to_string();
        let values = [("volume", volume.as_str())];
        let tooltip = if callback_host.settings().tooltip.is_some() {
            None
        } else if reading.muted {
            Some(format!("Muted · volume {volume}%"))
        } else {
            Some(format!("Volume {volume}%"))
        };

        callback_host.present_with(&format, &icon, tooltip.as_deref(), &values);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sndio_level_is_a_fraction_of_one() {
        let reading = parse("level:0.700000\nmute:0\n");

        assert!(reading.known);
        assert_eq!(reading.volume, 70);
        assert!(!reading.muted);
    }

    #[test]
    fn a_muted_output_keeps_its_level() {
        let reading = parse("level:0.250000\nmute:1\n");

        assert!(reading.known);
        assert_eq!(reading.volume, 25);
        assert!(reading.muted);
    }

    #[test]
    fn no_sndio_output_is_not_a_reading() {
        assert!(!parse("level:\nmute:\n").known);
    }

    #[test]
    fn a_wheel_step_is_bounded_and_computed_not_guessed() {
        assert!(level_command(0.05).contains("v>1"));
        assert!(level_command(-0.05).contains("v<0"));
        assert!(level_command(0.05).contains("0.05"));
    }
}
