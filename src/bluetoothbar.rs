// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The Bluetooth adapter reading, ported from `modules/bluetooth.c`.
//!
//! The adapter's power state, its discovery mode and the devices it has
//! connected come from bluetoothctl.  A bare primary click powers the adapter
//! on or off, and a right click opens the reading's quick panel: adapter,
//! connected devices, power, and a door to the Bluetooth manager (Blueman,
//! Blueberry or the desktop panel).  A configuration that names `#:on-click` or
//! `#:on-click-right` keeps its own command for that button, and `#:panel? #f`
//! restores the old right-click-to-manager behavior.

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
use crate::radiopanel::{RadioPanel, RadioPanelText};

pub const COMMAND: &str = "bluetoothctl show 2>/dev/null; \
     printf '\\n##devices\\n'; bluetoothctl devices Connected 2>/dev/null";
pub const DEFAULT_INTERVAL_SECONDS: u32 = 10;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BluetoothReading {
    /// A controller answered: `bluetoothctl` and an adapter are both there.
    pub known: bool,
    pub powered: bool,
    pub discovering: bool,
    /// The adapter's alias, or its model name when it has no alias.
    pub name: String,
    pub address: String,
    /// The names of the connected devices, in bluetoothctl's order.
    pub devices: Vec<String>,
}

impl BluetoothReading {
    pub fn connected(&self) -> usize {
        self.devices.len()
    }

    /// The reading's hover text, with the devices it can name.
    pub fn tooltip(&self) -> String {
        if !self.powered {
            return "Bluetooth is off".to_owned();
        }

        let mut lines = Vec::new();

        if self.name.is_empty() {
            if !self.address.is_empty() {
                lines.push(self.address.clone());
            }
        } else if self.address.is_empty() {
            lines.push(self.name.clone());
        } else {
            lines.push(format!("{} · {}", self.name, self.address));
        }

        if self.devices.is_empty() {
            lines.push("No device connected".to_owned());
        } else {
            lines.push(format!(
                "{} connected: {}",
                self.devices.len(),
                self.devices.join(", ")
            ));
        }

        if self.discovering {
            lines.push("Discovering…".to_owned());
        }

        lines.join("\n")
    }
}

/// The click hint for a Bluetooth reading, or `None` when both buttons are the
/// configuration's own commands.  The primary is the radio switch; the
/// secondary opens the quick panel, or the manager when the panel is off.
pub fn click_hint(
    panel: bool,
    primary_custom: bool,
    secondary_custom: bool,
) -> Option<&'static str> {
    match (primary_custom, secondary_custom) {
        (true, true) => None,
        (true, false) => Some(if panel {
            "Right-click: panel"
        } else {
            "Right-click: manager"
        }),
        (false, true) => Some("Click: power"),
        (false, false) => Some(if panel {
            "Click: power · Right-click: panel"
        } else {
            "Click: power · Right-click: manager"
        }),
    }
}

pub fn parse(text: &str) -> BluetoothReading {
    let mut reading = BluetoothReading::default();
    let mut devices_section = false;

    for line in text.lines() {
        let line = line.trim();

        if line == "##devices" {
            devices_section = true;

            continue;
        }

        if devices_section {
            if let Some(device) = line.strip_prefix("Device ")
                && let Some((_address, name)) = device.split_once(' ')
                && !name.trim().is_empty()
            {
                reading.devices.push(name.trim().to_owned());
            }

            continue;
        }

        // `bluetoothctl show` names the adapter on its first line as
        // `Controller 00:1A:7D:DA:71:13 (public)`.
        if let Some(rest) = line.strip_prefix("Controller ")
            && let Some(address) = rest.split_whitespace().next()
        {
            reading.known = true;
            reading.address = address.to_owned();

            continue;
        }

        let Some((key, value)) = line.split_once(':') else {
            continue;
        };

        match key.trim() {
            "Powered" => {
                reading.known = true;
                reading.powered = value.trim() == "yes";
            }
            "Discovering" => {
                reading.known = true;
                reading.discovering = value.trim() == "yes";
            }
            "Alias" => {
                reading.known = true;
                reading.name = value.trim().to_owned();
            }
            "Name" if reading.name.is_empty() => {
                reading.known = true;
                reading.name = value.trim().to_owned();
            }
            "Address" => {
                reading.known = true;
                reading.address = value.trim().to_owned();
            }
            _ => {}
        }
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

    let powered = Rc::new(Cell::new(false));
    let panel = if host.settings().actions.secondary.is_none()
        && module.boolean("panel?").unwrap_or(true)
    {
        let toggle_powered = Rc::clone(&powered);
        let retry_host = host.clone();
        let panel = RadioPanel::new(
            &root,
            RadioPanelText {
                scope: &context.widget_id,
                title: "Bluetooth",
                status: "Checking the adapter…",
                detail: "",
                toggle: "Turn Bluetooth on",
                settings: "Bluetooth Settings…",
            },
            move || {
                command::spawn(if toggle_powered.get() {
                    "bluetoothctl power off"
                } else {
                    "bluetoothctl power on"
                });
            },
            move || retry_host.refresh(),
            actions::open_bluetooth,
        );

        RadioPanel::attach_click(&root, &panel.popover, gtk::gdk::BUTTON_SECONDARY);

        Some(Rc::new(panel))
    } else {
        None
    };

    {
        let powered = Rc::clone(&powered);
        let panel = panel.clone();

        host.start(move |host| update(&module, host, &powered, panel.clone()));
    }

    if let Some(panel) = panel.as_ref() {
        let popover = panel.popover.clone();

        host.on_activate(move || {
            RadioPanel::toggle(&popover);

            true
        });
    }

    attach_defaults(&root, &host, &powered, panel.is_some());

    Some(root)
}

/// The panel's two lines and power label for one reading.
pub fn panel_copy(reading: &BluetoothReading) -> (String, String, String) {
    if !reading.known {
        return (
            "Bluetooth is unavailable".to_owned(),
            "No adapter or bluetoothctl answered".to_owned(),
            "Retry".to_owned(),
        );
    }

    if !reading.powered {
        return (
            "Bluetooth is off".to_owned(),
            "The adapter is off".to_owned(),
            "Turn Bluetooth on".to_owned(),
        );
    }

    let adapter = if reading.name.is_empty() {
        reading.address.clone()
    } else if reading.address.is_empty() {
        reading.name.clone()
    } else {
        format!("{} · {}", reading.name, reading.address)
    };

    let detail = if reading.devices.is_empty() {
        adapter
    } else {
        format!(
            "{adapter}\n{} connected: {}",
            reading.devices.len(),
            reading.devices.join(", ")
        )
    };

    if reading.connected() > 0 {
        (
            "Connected".to_owned(),
            detail,
            "Turn Bluetooth off".to_owned(),
        )
    } else {
        (
            "Bluetooth is on".to_owned(),
            detail,
            "Turn Bluetooth off".to_owned(),
        )
    }
}

/// The adapter is a radio: the first click switches it, the second opens the
/// editor that pairs devices.  A configured command always wins its button.
fn attach_defaults(root: &gtk::Box, host: &ModuleHost, powered: &Rc<Cell<bool>>, panel_open: bool) {
    let actions = &host.settings().actions;

    if actions.primary.is_none() {
        let gesture = gtk::GestureClick::new();
        let powered = Rc::clone(powered);

        gesture.set_button(gtk::gdk::BUTTON_PRIMARY);
        gesture.connect_pressed(move |_, _, _, _| {
            command::spawn(if powered.get() {
                "bluetoothctl power off"
            } else {
                "bluetoothctl power on"
            });
        });
        root.add_controller(gesture);
    }

    if actions.secondary.is_none() && !panel_open {
        let gesture = gtk::GestureClick::new();

        gesture.set_button(gtk::gdk::BUTTON_SECONDARY);
        gesture.connect_pressed(|_, _, _, _| actions::open_bluetooth());
        root.add_controller(gesture);
    }

    root.set_cursor_from_name(Some("pointer"));
}

fn update(
    module: &ModuleSpec,
    host: &ModuleHost,
    powered: &Rc<Cell<bool>>,
    panel: Option<Rc<RadioPanel>>,
) {
    let callback_host = host.clone();
    let module = module.clone();
    let powered = Rc::clone(powered);
    let show_off = module.boolean("show-off?").unwrap_or(false);
    let panel = panel.clone();
    let panel_available = panel.is_some();
    let actions = callback_host.settings().actions.clone();
    let hint = click_hint(
        panel_available,
        actions.primary.is_some(),
        actions.secondary.is_some(),
    );
    let with_hint = move |base: String| match hint {
        Some(hint) => format!("{base}\n{hint}"),
        None => base,
    };

    host.run_command(COMMAND, move |text| {
        let Some(text) = text else {
            if let Some(panel) = panel.as_deref() {
                panel.set_state("Bluetooth is not answering", "", "Retry", true);
            }

            return;
        };
        let reading = parse(&text);

        powered.set(reading.powered);

        if let Some(panel) = panel.as_deref() {
            let (status, detail, toggle) = panel_copy(&reading);

            panel.set_state(&status, &detail, &toggle, false);
        }

        callback_host.remove_class("off");
        callback_host.remove_class("connected");
        callback_host.remove_class("discovering");
        callback_host.remove_class("idle");

        let count = reading.connected().to_string();
        let names = reading.devices.join(", ");
        let state = if reading.powered { "on" } else { "off" };
        let values = [
            ("count", count.as_str()),
            ("names", names.as_str()),
            ("state", state),
            ("name", reading.name.as_str()),
            ("address", reading.address.as_str()),
        ];
        let configured_tooltip = callback_host.settings().tooltip.clone();

        if !reading.known {
            // Quiet without a way to explain the missing reader; visible when
            // a panel or `#:show-off?` gives the user something to do.
            if !show_off && panel.is_none() {
                callback_host.set_visible(false);

                return;
            }

            callback_host.set_visible(true);
            callback_host.add_class("off");
            callback_host.present_with(
                module
                    .text("unavailable-format")
                    .as_deref()
                    .unwrap_or("no bluetooth"),
                icons::BLUETOOTH_OFF,
                configured_tooltip.as_deref(),
                &values,
            );

            if configured_tooltip.is_none() {
                callback_host.set_tooltip("Bluetooth is not available");
            }

            if let Some(panel) = panel.as_deref() {
                panel.set_state(
                    "Bluetooth is unavailable",
                    "No adapter or bluetoothctl answered",
                    "Retry",
                    true,
                );
            }

            return;
        }

        if !reading.powered {
            callback_host.add_class("off");
            callback_host.present_with(
                module.text("disabled-format").as_deref().unwrap_or("off"),
                module
                    .text("disabled-icon")
                    .as_deref()
                    .unwrap_or(icons::BLUETOOTH_OFF),
                configured_tooltip.as_deref(),
                &values,
            );

            if configured_tooltip.is_none() {
                callback_host.set_tooltip(&with_hint(reading.tooltip()));
            }

            return;
        }

        if reading.discovering {
            callback_host.add_class("discovering");
        }

        if reading.connected() > 0 {
            callback_host.add_class("connected");
        } else {
            callback_host.add_class("idle");
        }

        let show_count = module.boolean("show-count?").unwrap_or(false);
        let format = module.text("format").unwrap_or_else(|| {
            if show_count {
                "{icon} {count}".to_owned()
            } else {
                "{icon}".to_owned()
            }
        });

        callback_host.present_with(
            &format,
            callback_host
                .settings()
                .icon
                .as_deref()
                .unwrap_or(icons::BLUETOOTH),
            configured_tooltip.as_deref(),
            &values,
        );

        if configured_tooltip.is_none() {
            callback_host.set_tooltip(&with_hint(reading.tooltip()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_names_the_adapter_and_its_devices() {
        let reading = parse(
            "Controller 00:1A:7D:DA:71:13 (public)\nAlias: Bálkr\nPowered: yes\n\n##devices\nDevice 11:22:33:44:55:66 Headphones\n",
        );
        let (status, detail, toggle) = panel_copy(&reading);

        assert_eq!(status, "Connected");
        assert_eq!(detail, "Bálkr · 00:1A:7D:DA:71:13\n1 connected: Headphones");
        assert_eq!(toggle, "Turn Bluetooth off");
    }

    #[test]
    fn an_off_panel_offers_to_turn_the_adapter_on() {
        let reading = parse("Powered: no\nAlias: Bálkr\n");
        let (status, detail, toggle) = panel_copy(&reading);

        assert_eq!(status, "Bluetooth is off");
        assert_eq!(detail, "The adapter is off");
        assert_eq!(toggle, "Turn Bluetooth on");
    }

    #[test]
    fn a_missing_adapter_is_unavailable() {
        let reading = parse("\n##devices\n");
        let (status, detail, toggle) = panel_copy(&reading);

        assert_eq!(status, "Bluetooth is unavailable");
        assert_eq!(detail, "No adapter or bluetoothctl answered");
        assert_eq!(toggle, "Retry");
    }

    #[test]
    fn a_powered_adapter_with_no_devices_says_so() {
        let reading = parse("Powered: yes\nAlias: Bálkr\n");
        let (status, detail, toggle) = panel_copy(&reading);

        assert_eq!(status, "Bluetooth is on");
        assert_eq!(detail, "Bálkr");
        assert_eq!(toggle, "Turn Bluetooth off");
    }

    #[test]
    fn click_hints_follow_the_configured_buttons() {
        assert_eq!(
            click_hint(true, false, false),
            Some("Click: power · Right-click: panel")
        );
        assert_eq!(
            click_hint(false, false, false),
            Some("Click: power · Right-click: manager")
        );
        assert_eq!(click_hint(true, true, true), None);
        assert_eq!(click_hint(true, true, false), Some("Right-click: panel"));
    }

    #[test]
    fn a_powered_adapter_names_its_devices() {
        let text = "Controller 00:1A:7D:DA:71:13 (public)\n\
                    \tName: workstation\n\
                    \tAlias: Bálkr\n\
                    \tPowered: yes\n\
                    \tDiscoverable: no\n\
                    \tDiscovering: yes\n\
                    \n##devices\n\
                    Device 11:22:33:44:55:66 Headphones\n\
                    Device AA:BB:CC:DD:EE:FF Keyboard\n";

        let reading = parse(text);

        assert!(reading.powered);
        assert!(reading.discovering);
        assert_eq!(reading.name, "Bálkr");
        assert_eq!(reading.address, "00:1A:7D:DA:71:13");
        assert_eq!(reading.devices, vec!["Headphones", "Keyboard"]);
        assert_eq!(
            reading.tooltip(),
            "Bálkr · 00:1A:7D:DA:71:13\n2 connected: Headphones, Keyboard\nDiscovering…"
        );
    }

    #[test]
    fn a_machine_without_the_tool_is_not_a_powered_off_adapter() {
        let reading = parse("\n##devices\n");

        assert!(!reading.known);
        assert!(!reading.powered);
    }

    #[test]
    fn a_powered_adapter_with_nothing_attached_says_so() {
        let reading = parse("Powered: yes\nAlias: hci0\n\n##devices\n");

        assert!(reading.powered);
        assert_eq!(reading.connected(), 0);
        assert!(reading.tooltip().contains("No device connected"));
    }

    #[test]
    fn an_unpowered_adapter_is_off_even_if_it_was_discovering() {
        let reading = parse("Powered: no\nDiscovering: no\n");

        assert!(!reading.powered);
        assert_eq!(reading.tooltip(), "Bluetooth is off");
    }

    #[test]
    fn a_device_name_with_spaces_stays_one_name() {
        let reading = parse("Powered: yes\n\n##devices\nDevice 11:22:33:44:55:66 Bálkr Buds Pro\n");

        assert_eq!(reading.devices, vec!["Bálkr Buds Pro"]);
    }
}
