// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The WWAN reading: a modem's registration and signal, from ModemManager.
//!
//! `mmcli -m any` is the daemon's own human answer, and every row of it is a
//! `key: value` line under a section.  The reading is the signal as a
//! percentage, with the operator and the access technology in its tooltip.  No
//! modem is not an error: the module is quiet unless `#:show-off?` asks for a
//! row that says so.

use gtk4 as gtk;

use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::icons;
use crate::modules::ModuleContext;

pub const COMMAND: &str = "mmcli -m any 2>/dev/null";
pub const DEFAULT_INTERVAL_SECONDS: u32 = 10;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reading {
    /// Whether any modem answered at all.
    pub present: bool,
    pub state: String,
    /// `signal quality: 64% (recent)` is 64.
    pub signal: Option<i32>,
    pub access_tech: String,
    pub operator: String,
    pub registration: String,
    pub model: String,
}

impl Reading {
    pub fn connected(&self) -> bool {
        matches!(self.state.as_str(), "connected" | "registered")
    }

    pub fn operator_name(&self) -> &str {
        if self.operator.is_empty() {
            "No operator"
        } else {
            self.operator.as_str()
        }
    }
}

pub fn parse(text: &str) -> Reading {
    let mut reading = Reading::default();

    for line in text.lines() {
        let Some((_, rest)) = line.split_once('|') else {
            continue;
        };
        let Some((key, value)) = rest.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();

        if value.is_empty() {
            continue;
        }

        match key {
            "state" => {
                reading.present = true;
                reading.state = value.to_ascii_lowercase();
            }
            "signal quality" => {
                reading.present = true;
                reading.signal = leading_integer(value);
            }
            "access tech" => {
                reading.present = true;
                reading.access_tech = value.to_ascii_uppercase();
            }
            "operator name" => {
                reading.present = true;
                reading.operator = value.to_owned();
            }
            "registration" => {
                reading.present = true;
                reading.registration = value.to_owned();
            }
            "model" => {
                reading.present = true;
                reading.model = value.to_owned();
            }
            _ => {}
        }
    }

    reading
}

fn leading_integer(value: &str) -> Option<i32> {
    let digits = value
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect::<String>();

    digits.parse().ok()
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

    Some(root)
}

fn update(module: &ModuleSpec, host: &ModuleHost) {
    let callback_host = host.clone();
    let show_off = module.boolean("show-off?").unwrap_or(false);
    let module = module.clone();

    host.run_command(COMMAND, move |text| {
        let Some(text) = text else {
            callback_host.set_visible(false);

            return;
        };
        let reading = parse(&text);

        callback_host.remove_class("connected");
        callback_host.remove_class("registered");
        callback_host.remove_class("off");

        if !reading.present {
            if show_off {
                callback_host.set_visible(true);
                callback_host.add_class("off");
                callback_host.present_icon(
                    module
                        .text("no-modem-format")
                        .as_deref()
                        .unwrap_or("no modem"),
                    icons::WWAN,
                    &[],
                );
            } else {
                callback_host.set_visible(false);
            }

            return;
        }

        callback_host.set_visible(true);

        if reading.connected() {
            callback_host.add_class("connected");
        } else {
            callback_host.add_class("registered");
        }

        let signal = reading
            .signal
            .map(|signal| signal.to_string())
            .unwrap_or_default();
        let state = if reading.state.is_empty() {
            "unknown"
        } else {
            reading.state.as_str()
        };
        let values = [
            ("signal", signal.as_str()),
            ("state", state),
            ("operator", reading.operator.as_str()),
            ("access-tech", reading.access_tech.as_str()),
            ("registration", reading.registration.as_str()),
            ("model", reading.model.as_str()),
        ];
        let format = callback_host
            .settings()
            .format
            .as_deref()
            .unwrap_or(if signal.is_empty() {
                "{icon}"
            } else {
                "{icon} {signal}%"
            });
        let icon = callback_host
            .settings()
            .icon
            .as_deref()
            .unwrap_or(icons::WWAN);
        let tooltip = if callback_host.settings().tooltip.is_some() {
            None
        } else {
            Some(default_tooltip(&reading, &signal))
        };

        callback_host.present_with(format, icon, tooltip.as_deref(), &values);
    });
}

fn default_tooltip(reading: &Reading, signal: &str) -> String {
    let mut lines = Vec::new();

    lines.push(reading.operator_name().to_owned());

    let state = match reading.state.as_str() {
        "connected" => "Connected",
        "registered" => "Registered",
        "searching" => "Searching for a network",
        "enabled" => "Radio on, not registered",
        "disabled" => "Radio off",
        "" => "Modem",
        other => other,
    };

    let mut line = state.to_owned();

    if !reading.access_tech.is_empty() {
        line.push_str(&format!(" · {}", reading.access_tech));
    }

    if !signal.is_empty() {
        line.push_str(&format!(" · {signal}%"));
    }

    lines.push(line);

    if !reading.registration.is_empty() && reading.registration != "unknown" {
        lines.push(format!("Registration: {}", reading.registration));
    }

    if !reading.model.is_empty() {
        lines.push(reading.model.clone());
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MMCLI: &str = "  -------------------------\n\
                          General  |      path: /org/freedesktop/ModemManager1/Modem/0\n\
                          -------------------------\n\
                          Hardware |   manufacturer: Quectel\n\
                                   |          model: EC25\n\
                          -------------------------\n\
                          Status   |           state: connected\n\
                                   |     power state: on\n\
                                   |  signal quality: 64% (recent)\n\
                                   |      access tech: lte\n\
                          -------------------------\n\
                          3GPP     |  operator name: Example Telecom\n\
                                   |    registration: home\n";

    #[test]
    fn a_connected_modem_reports_its_signal_and_operator() {
        let reading = parse(MMCLI);

        assert!(reading.present);
        assert!(reading.connected());
        assert_eq!(reading.signal, Some(64));
        assert_eq!(reading.operator, "Example Telecom");
        assert_eq!(reading.access_tech, "LTE");
        assert_eq!(reading.registration, "home");
        assert_eq!(reading.model, "EC25");
        assert!(default_tooltip(&reading, "64").contains("Example Telecom"));
    }

    #[test]
    fn no_modem_is_not_a_reading() {
        let reading = parse("error: couldn't find modem\n");

        assert!(!reading.present);
        assert!(!reading.connected());
        assert_eq!(reading.signal, None);
    }

    #[test]
    fn a_signal_is_the_leading_percentage() {
        assert_eq!(leading_integer("64% (recent)"), Some(64));
        assert_eq!(leading_integer("unknown"), None);
    }
}
