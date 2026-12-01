// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The Wi-Fi reading, ported from `modules/wifi.c`.
//!
//! The radio's state and the active access point are nmcli's answer.  A bare
//! primary click opens the reading's own quick panel, and its secondary click
//! switches the radio.  The panel can open the desktop's network editor when a
//! real configuration UI is needed; `#:panel? #f` restores the old
//! click-to-editor behavior.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::actions;
use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::command;
use crate::icons;
use crate::modules::ModuleContext;
use crate::nmcli;
use crate::radiopanel::{RadioPanel, RadioPanelText};

pub const COMMAND: &str = "command -v nmcli >/dev/null 2>&1 || \
     { printf '##unavailable\\n'; exit 0; }; \
     radio=$(nmcli radio wifi 2>/dev/null) || { printf '##unavailable\\n'; exit 0; }; \
     printf 'radio:%s\\n' \"$radio\"; \
     nmcli -t -f ACTIVE,SSID,SIGNAL dev wifi 2>/dev/null";
pub const DEFAULT_INTERVAL_SECONDS: u32 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiReading {
    /// nmcli answered and an adapter is there.  A missing program is not the
    /// same as a switched-off radio, and the panel says which one it is.
    pub known: bool,
    pub enabled: bool,
    pub ssid: Option<String>,
    pub signal: i32,
}

pub fn parse(text: &str) -> WifiReading {
    let mut reading = WifiReading {
        known: false,
        enabled: false,
        ssid: None,
        signal: 0,
    };

    for line in text.lines() {
        if line.trim() == "##unavailable" {
            continue;
        }

        if let Some(radio) = line.strip_prefix("radio:") {
            reading.known = true;
            reading.enabled = radio == "enabled";
            continue;
        }

        if line.is_empty() {
            continue;
        }

        let fields = nmcli::split_terse(line);

        if fields.len() < 3 || fields[0] != "yes" {
            continue;
        }

        reading.ssid = Some(fields[1].clone());
        reading.signal = fields[2].trim().parse().unwrap_or(0);
    }

    reading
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

    let enabled = Rc::new(Cell::new(false));
    let panel =
        if host.settings().actions.primary.is_none() && module.boolean("panel?").unwrap_or(true) {
            let toggle_enabled = Rc::clone(&enabled);
            let retry_host = host.clone();
            let panel = RadioPanel::new(
                &root,
                RadioPanelText {
                    scope: &context.widget_id,
                    title: "Wi-Fi",
                    status: "Checking the radio…",
                    detail: "",
                    toggle: "Turn Wi-Fi on",
                    settings: "Network Settings…",
                },
                move || {
                    command::spawn(if toggle_enabled.get() {
                        "nmcli radio wifi off"
                    } else {
                        "nmcli radio wifi on"
                    });
                },
                move || retry_host.refresh(),
                actions::open_network,
            );

            RadioPanel::attach_click(&root, &panel.popover, gtk::gdk::BUTTON_PRIMARY);

            Some(Rc::new(panel))
        } else {
            None
        };

    if panel.is_none() && host.settings().actions.primary.is_none() {
        attach_panel(&root);
    }

    if let Some(panel) = panel.as_ref() {
        let popover = panel.popover.clone();

        host.on_activate(move || {
            RadioPanel::toggle(&popover);

            true
        });
    }

    attach_toggle(&root, &host, &enabled);

    let panel_update = panel.clone();
    let enabled_update = Rc::clone(&enabled);

    host.start(move |host| update(&module, host, panel_update.clone(), &enabled_update));

    Some(root)
}

/// The primary click without a panel: the desktop's network editor, as before.
fn attach_panel(root: &gtk::Box) {
    let gesture = gtk::GestureClick::new();

    gesture.set_button(gtk::gdk::BUTTON_PRIMARY);
    gesture.connect_pressed(|_, _, _, _| {
        actions::open_network();
    });
    root.add_controller(gesture);
    root.set_cursor_from_name(Some("pointer"));
}

/// A right click is the radio's power switch, even when the panel is open.
fn attach_toggle(root: &gtk::Box, host: &ModuleHost, enabled: &Rc<Cell<bool>>) {
    if host.settings().actions.secondary.is_some() {
        return;
    }

    let gesture = gtk::GestureClick::new();
    let enabled = Rc::clone(enabled);

    gesture.set_button(gtk::gdk::BUTTON_SECONDARY);
    gesture.connect_pressed(move |_, _, _, _| {
        command::spawn(if enabled.get() {
            "nmcli radio wifi off"
        } else {
            "nmcli radio wifi on"
        });
    });
    root.add_controller(gesture);
    root.set_cursor_from_name(Some("pointer"));
}

/// The panel's two lines and power label for one reading.  The SSID is shown
/// only when the configuration already allows it; opening a panel is not a
/// reason to publish the network name on a screen someone else can see.
pub fn panel_copy(reading: &WifiReading, show_ssid: bool) -> (String, String, String) {
    if !reading.known {
        return (
            "Wi-Fi is unavailable".to_owned(),
            "nmcli is not installed or not answering".to_owned(),
            "Retry".to_owned(),
        );
    }

    if !reading.enabled {
        return (
            "Wi-Fi is off".to_owned(),
            "The radio is off".to_owned(),
            "Turn Wi-Fi on".to_owned(),
        );
    }

    if let Some(ssid) = reading.ssid.as_deref() {
        let detail = if show_ssid {
            format!("{ssid} · {}% signal", reading.signal)
        } else {
            format!("{}% signal", reading.signal)
        };

        return ("Connected".to_owned(), detail, "Turn Wi-Fi off".to_owned());
    }

    (
        "Wi-Fi is on".to_owned(),
        "No network selected".to_owned(),
        "Turn Wi-Fi off".to_owned(),
    )
}

fn update(
    module: &ModuleSpec,
    host: &ModuleHost,
    panel: Option<Rc<RadioPanel>>,
    enabled: &Rc<Cell<bool>>,
) {
    let callback_host = host.clone();
    let module = module.clone();
    let enabled = Rc::clone(enabled);
    let panel = panel.clone();
    let actions = callback_host.settings().actions.clone();
    let panel_available = panel.is_some();

    host.run_command(COMMAND, move |text| {
        let Some(text) = text else {
            if let Some(panel) = panel.as_deref() {
                panel.set_state("NetworkManager is not answering", "", "Retry", true);
            }

            return;
        };
        let reading = parse(&text);

        if !reading.known {
            // A missing reader is quiet unless there is a panel to explain
            // it.  With a panel, the reading stays visible so its Retry
            // button can actually be reached; without one it hides.
            if panel.is_none() {
                callback_host.set_visible(false);

                return;
            }

            callback_host.set_visible(true);
            callback_host.add_class("off");
            callback_host.present_with(
                module
                    .text("unavailable-format")
                    .as_deref()
                    .unwrap_or("no Wi-Fi"),
                icons::WIFI_OFF,
                Some("Wi-Fi is unavailable"),
                &[],
            );

            if let Some(panel) = panel.as_deref() {
                panel.set_state(
                    "Wi-Fi is unavailable",
                    "nmcli is not installed or not answering",
                    "Retry",
                    true,
                );
            }

            return;
        }

        callback_host.set_visible(true);
        enabled.set(reading.enabled);

        if let Some(panel) = panel.as_deref() {
            let (status, detail, toggle) =
                panel_copy(&reading, module.boolean("show-ssid?").unwrap_or(false));

            panel.set_state(&status, &detail, &toggle, false);
        }

        callback_host.remove_class("off");
        callback_host.remove_class("connected");

        let state = if !reading.enabled {
            "off"
        } else if reading.ssid.is_some() {
            "connected"
        } else {
            "disconnected"
        };
        let signal = reading.signal.to_string();
        let ssid = reading.ssid.as_deref().unwrap_or("");
        let values = [
            ("ssid", ssid),
            ("signal", signal.as_str()),
            ("state", state),
        ];
        let tooltip = callback_host.settings().tooltip.as_deref();
        let hint = nmcli::wifi_click_hint(
            panel_available,
            actions.primary.is_some(),
            actions.secondary.is_some(),
        );
        let with_hint = |base: &str| match hint {
            Some(hint) => format!("{base}\n{hint}"),
            None => base.to_owned(),
        };

        if !reading.enabled {
            let default_tooltip = with_hint("Wi-Fi is off");

            callback_host.add_class("off");
            callback_host.present_with(
                module.text("disabled-format").as_deref().unwrap_or("off"),
                module
                    .text("disabled-icon")
                    .as_deref()
                    .unwrap_or(icons::WIFI_OFF),
                tooltip.or(Some(default_tooltip.as_str())),
                &values,
            );
        } else if reading.ssid.is_none() {
            let default_tooltip = with_hint("Not connected");

            callback_host.present_with(
                module
                    .text("disconnected-format")
                    .as_deref()
                    .unwrap_or("no network"),
                module
                    .text("disconnected-icon")
                    .as_deref()
                    .unwrap_or(icons::WIFI_OFF),
                tooltip.or(Some(default_tooltip.as_str())),
                &values,
            );
        } else {
            let show_ssid = module.boolean("show-ssid?").unwrap_or(false);
            let format = module
                .text("format")
                .unwrap_or_else(|| nmcli::wifi_format(show_ssid).to_owned());
            let default_tooltip = with_hint(nmcli::wifi_tooltip(show_ssid));

            callback_host.add_class("connected");
            callback_host.present_with(
                &format,
                callback_host
                    .settings()
                    .icon
                    .as_deref()
                    .unwrap_or_else(|| icons::wifi(reading.signal)),
                tooltip.or(Some(default_tooltip.as_str())),
                &values,
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connected_panel_names_the_signal() {
        let reading = parse("radio:enabled\nyes:Cafe\\:Guest:72\n");
        let (status, detail, toggle) = panel_copy(&reading, true);

        assert_eq!(status, "Connected");
        assert_eq!(detail, "Cafe:Guest · 72% signal");
        assert_eq!(toggle, "Turn Wi-Fi off");

        let (_, private_detail, _) = panel_copy(&reading, false);

        assert_eq!(private_detail, "72% signal");
    }

    #[test]
    fn an_off_panel_offers_to_turn_the_radio_on() {
        let reading = parse("radio:disabled\n");
        let (status, detail, toggle) = panel_copy(&reading, false);

        assert_eq!(status, "Wi-Fi is off");
        assert_eq!(detail, "The radio is off");
        assert_eq!(toggle, "Turn Wi-Fi on");
    }

    #[test]
    fn a_missing_nmcli_is_not_a_switched_off_radio() {
        let reading = parse("##unavailable\n");

        assert!(!reading.known);
        let (status, detail, toggle) = panel_copy(&reading, false);

        assert_eq!(status, "Wi-Fi is unavailable");
        assert_eq!(detail, "nmcli is not installed or not answering");
        assert_eq!(toggle, "Retry");
    }

    #[test]
    fn a_powered_radio_with_no_network_says_so() {
        let reading = parse("radio:enabled\n");
        let (status, detail, toggle) = panel_copy(&reading, false);

        assert_eq!(status, "Wi-Fi is on");
        assert_eq!(detail, "No network selected");
        assert_eq!(toggle, "Turn Wi-Fi off");
    }
}
