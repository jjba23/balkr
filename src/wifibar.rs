// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The Wi-Fi reading, ported from `modules/wifi.c`.
//!
//! The radio's state and the active access point are nmcli's answer.  A bare
//! primary click opens the network connections editor; the shell's Wi-Fi panel
//! is gone with the shell, so the click is one program started by
//! [`crate::actions`].

use gtk::prelude::*;
use gtk4 as gtk;

use crate::actions;
use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::icons;
use crate::modules::ModuleContext;
use crate::nmcli;

pub const COMMAND: &str = "printf 'radio:%s\\n' \"$(nmcli radio wifi 2>/dev/null)\"; \
     nmcli -t -f ACTIVE,SSID,SIGNAL dev wifi 2>/dev/null";
pub const DEFAULT_INTERVAL_SECONDS: u32 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiReading {
    pub enabled: bool,
    pub ssid: Option<String>,
    pub signal: i32,
}

pub fn parse(text: &str) -> WifiReading {
    let mut reading = WifiReading {
        enabled: false,
        ssid: None,
        signal: 0,
    };

    for line in text.lines() {
        if let Some(radio) = line.strip_prefix("radio:") {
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
    host.start(move |host| update(&module, host));

    if host.settings().actions.primary.is_none() {
        attach_panel(&root);
    }

    Some(root)
}

fn attach_panel(root: &gtk::Box) {
    let gesture = gtk::GestureClick::new();

    gesture.set_button(gtk::gdk::BUTTON_PRIMARY);
    gesture.connect_pressed(|_, _, _, _| {
        actions::open_network();
    });
    root.add_controller(gesture);
    root.set_cursor_from_name(Some("pointer"));
}

fn update(module: &ModuleSpec, host: &ModuleHost) {
    let callback_host = host.clone();
    let module = module.clone();

    host.run_command(COMMAND, move |text| {
        let Some(text) = text else {
            return;
        };
        let reading = parse(&text);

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

        if !reading.enabled {
            callback_host.add_class("off");
            callback_host.present_with(
                module.text("disabled-format").as_deref().unwrap_or("off"),
                module
                    .text("disabled-icon")
                    .as_deref()
                    .unwrap_or(icons::WIFI_OFF),
                tooltip.or(Some("Wi-Fi is off")),
                &values,
            );
        } else if reading.ssid.is_none() {
            callback_host.present_with(
                module
                    .text("disconnected-format")
                    .as_deref()
                    .unwrap_or("no network"),
                module
                    .text("disconnected-icon")
                    .as_deref()
                    .unwrap_or(icons::WIFI_OFF),
                tooltip.or(Some("Not connected")),
                &values,
            );
        } else {
            let show_ssid = module.boolean("show-ssid?").unwrap_or(false);
            let format = module
                .text("format")
                .unwrap_or_else(|| nmcli::wifi_format(show_ssid).to_owned());
            let default_tooltip = nmcli::wifi_tooltip(show_ssid);

            callback_host.add_class("connected");
            callback_host.present_with(
                &format,
                callback_host
                    .settings()
                    .icon
                    .as_deref()
                    .unwrap_or_else(|| icons::wifi(reading.signal)),
                tooltip.or(Some(default_tooltip)),
                &values,
            );
        }
    });
}
