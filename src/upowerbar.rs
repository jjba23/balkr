// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The UPower reading: the power daemon's own view of the battery.
//!
//! `battery` reads `/sys` directly, which is why it works with no daemon at
//! all.  This module is the other answer for machines that run UPower: the
//! daemon's DisplayDevice already merges the packs, knows the time the
//! firmware predicts, and keeps the health the kernel does not publish in one
//! place.  The reading is `upower -i` over that device, so the module needs no
//! bus proxy of its own and the same numbers `upower` prints are the numbers a
//! tooltip shows.
//!
//! `#:device` names another device: an object path, a UPower device suffix such
//! as `BAT0`, or `DisplayDevice` (the default).

use gtk4 as gtk;

use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::command;
use crate::icons;
use crate::modules::ModuleContext;

pub const DEFAULT_INTERVAL_SECONDS: u32 = 10;
const DISPLAY_DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Reading {
    pub present: bool,
    pub state: String,
    pub percentage: i32,
    /// `time to empty` or `time to full`, as UPower words it.
    pub time: Option<String>,
    pub rate: Option<f64>,
    pub capacity: Option<i32>,
    pub warning: Option<String>,
}

impl Reading {
    pub fn charging(&self) -> bool {
        matches!(self.state.as_str(), "charging" | "pending-charge")
    }

    pub fn discharging(&self) -> bool {
        self.state == "discharging"
    }

    pub fn full(&self) -> bool {
        self.state == "fully-charged"
    }
}

/// The command that asks UPower about `device`.
///
/// A bare name is looked up among the daemon's devices; when nothing matches,
/// the DisplayDevice answers, which is the same battery a bare `upower -d`
/// would put first.
pub fn command(device: &str) -> String {
    let device = device.trim();

    if device.is_empty() || device == "DisplayDevice" {
        return format!("upower -i {DISPLAY_DEVICE} 2>/dev/null");
    }

    if device.starts_with('/') {
        return format!("upower -i {} 2>/dev/null", command::shell_quote(device));
    }

    let pattern = command::shell_quote(&format!("{device}$"));

    format!(
        "p=$(upower -e 2>/dev/null | grep -i -m1 -- {pattern}); \
         [ -n \"$p\" ] || p={DISPLAY_DEVICE}; upower -i \"$p\" 2>/dev/null"
    )
}

pub fn parse(text: &str) -> Reading {
    let mut reading = Reading::default();

    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();

        match key {
            "present" => reading.present = matches!(value, "yes" | "true"),
            "state" => reading.state = value.to_ascii_lowercase(),
            "percentage" => reading.percentage = percent(value).unwrap_or(0),
            "capacity" => reading.capacity = percent(value),
            "time to empty" | "time to full" if !value.is_empty() => {
                reading.time = Some(value.to_owned());
            }
            "energy-rate" => {
                reading.rate = value
                    .replace(',', ".")
                    .split_whitespace()
                    .next()
                    .and_then(|number| number.parse().ok());
            }
            "warning-level" if !value.is_empty() => reading.warning = Some(value.to_owned()),
            _ => {}
        }
    }

    reading
}

/// The leading integer of `71%`, `95 %` or `71`.
fn percent(value: &str) -> Option<i32> {
    let digits = value
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect::<String>();

    digits.parse().ok()
}

/// Whether the daemon answered with a battery that is actually there.
///
/// A desktop's UPower still answers with a DisplayDevice, and some versions
/// print `percentage: 100%` beside `present: no`.  There is no pack behind that
/// answer, so the module stays out of the bar: a battery reading is a present
/// one, whatever percentage an absent device prints.
pub fn is_battery(reading: &Reading, answered: bool) -> bool {
    answered && reading.present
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
    let device = module
        .text("device")
        .unwrap_or_else(|| "DisplayDevice".to_owned());
    let command_line = command(&device);
    let callback_host = host.clone();
    let show_off = module.boolean("show-off?").unwrap_or(false);

    host.run_command(&command_line, move |text| {
        let reading = text.as_deref().map(parse).unwrap_or_default();
        let answered = text.as_deref().is_some_and(|text| !text.trim().is_empty());
        let available = is_battery(&reading, answered);

        // A daemon that stopped is not the reading it last gave: drop the
        // classes and the hover text with it, so a stale "critical" battery
        // cannot outlive the reading that asked for it.
        for class in ["charging", "discharging", "full", "warning", "critical"] {
            callback_host.remove_class(class);
        }

        if !available {
            if show_off {
                callback_host.set_visible(true);
                callback_host.present_icon("no upower", icons::battery(0, false), &[]);

                if callback_host.settings().tooltip.is_none() {
                    callback_host.set_tooltip("UPower is not running");
                }
            } else {
                callback_host.set_visible(false);
                callback_host.clear_tooltip();
            }

            return;
        }

        callback_host.set_visible(true);

        let percentage = reading.percentage.clamp(0, 100);
        let charging = reading.charging();

        if charging {
            callback_host.add_class("charging");
        } else if reading.full() {
            callback_host.add_class("full");
        } else {
            callback_host.add_class("discharging");
        }

        if percentage <= 10 {
            callback_host.add_class("critical");
        } else if percentage <= 20 {
            callback_host.add_class("warning");
        }

        let state = if reading.state.is_empty() {
            "unknown"
        } else {
            reading.state.as_str()
        };
        let time = reading.time.clone().unwrap_or_default();
        let rate = reading
            .rate
            .map(|rate| format!("{rate:.1} W"))
            .unwrap_or_default();
        let capacity = reading.capacity.map(|capacity| format!("{capacity}%"));
        let capacity = capacity.as_deref().unwrap_or_default();
        let percentage_text = percentage.to_string();
        let values = [
            ("percentage", percentage_text.as_str()),
            ("state", state),
            ("time", time.as_str()),
            ("rate", rate.as_str()),
            ("capacity", capacity),
        ];
        let format = callback_host
            .settings()
            .format
            .as_deref()
            .unwrap_or("{icon} {percentage}%");
        let icon = callback_host
            .settings()
            .icon
            .as_deref()
            .unwrap_or_else(|| icons::battery(percentage, charging));
        let tooltip = if callback_host.settings().tooltip.is_some() {
            None
        } else {
            Some(default_tooltip(&reading, &rate))
        };

        callback_host.present_with(format, icon, tooltip.as_deref(), &values);
    });
}

fn default_tooltip(reading: &Reading, rate: &str) -> String {
    let mut lines = Vec::new();
    let state = match reading.state.as_str() {
        "charging" => "Charging",
        "discharging" => "Discharging",
        "fully-charged" => "Fully charged",
        "pending-charge" => "Waiting to charge",
        "empty" => "Empty",
        _ => "On battery",
    };

    lines.push(state.to_owned());

    if let Some(time) = reading.time.as_deref().filter(|time| !time.is_empty()) {
        lines.push(format!("{time} remaining"));
    }

    if !rate.is_empty() {
        lines.push(format!("{rate} draw"));
    }

    if let Some(capacity) = reading.capacity {
        lines.push(format!("{capacity}% healthy"));
    }

    if let Some(warning) = reading
        .warning
        .as_deref()
        .filter(|warning| !warning.is_empty() && *warning != "none")
    {
        lines.push(format!("Warning: {warning}"));
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_discharging_display_device_is_read() {
        let text = "  native-path:          BAT0\n  power supply:         yes\n  updated:              Mon 01 Dec 2026 09:00:00 AM CET (10 seconds ago)\n  has history:          yes\n  has statistics:       yes\n  battery\n    present:             yes\n    state:               discharging\n    warning-level:       none\n    energy:              42.6 Wh\n    energy-rate:         9.83 W\n    time to empty:       4.3 hours\n    percentage:          71%\n    capacity:            95.2%\n";

        let reading = parse(text);

        assert!(reading.present);
        assert!(reading.discharging());
        assert_eq!(reading.percentage, 71);
        assert_eq!(reading.time.as_deref(), Some("4.3 hours"));
        assert_eq!(reading.rate, Some(9.83));
        assert_eq!(reading.capacity, Some(95));
        assert_eq!(reading.warning.as_deref(), Some("none"));
        assert!(default_tooltip(&reading, "9.8 W").contains("Discharging"));
        assert!(default_tooltip(&reading, "9.8 W").contains("4.3 hours remaining"));
    }

    #[test]
    fn a_charging_pack_is_charging_however_upower_spells_it() {
        let reading = parse("present: yes\nstate: pending-charge\npercentage: 55%\n");

        assert!(reading.charging());
        assert!(!reading.discharging());
        assert_eq!(reading.time, None);
    }

    #[test]
    fn a_device_suffix_is_looked_up_and_the_display_device_is_the_default() {
        assert_eq!(
            command(""),
            format!("upower -i {DISPLAY_DEVICE} 2>/dev/null")
        );
        assert_eq!(
            command("DisplayDevice"),
            format!("upower -i {DISPLAY_DEVICE} 2>/dev/null")
        );
        assert!(command("BAT0").contains("grep -i -m1 -- 'BAT0$'"));
        assert!(
            command("/org/freedesktop/UPower/devices/BAT0")
                .starts_with("upower -i /org/freedesktop/UPower/devices/BAT0")
        );
    }

    #[test]
    fn a_comma_decimal_rate_is_the_same_number() {
        let reading = parse("present: yes\nenergy-rate: 2,9414 W\npercentage: 80%\n");

        assert_eq!(reading.rate, Some(2.9414));
    }

    #[test]
    fn a_percentage_is_the_leading_integer() {
        assert_eq!(percent("71%"), Some(71));
        assert_eq!(percent("95.2%"), Some(95));
        assert_eq!(percent("nonsense"), None);
    }

    #[test]
    fn an_absent_display_device_is_not_a_battery() {
        let absent = parse("present: no\nstate: fully-charged\npercentage: 100%\n");

        assert!(!is_battery(&absent, true));
        assert!(!is_battery(&absent, false));
        assert!(is_battery(&parse("present: yes\npercentage: 71%\n"), true));
        assert!(!is_battery(
            &parse("present: yes\npercentage: 71%\n"),
            false
        ));
    }
}
