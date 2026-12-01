// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The GPS reading: where the machine says it is.
//!
//! `gpsd` publishes fixes as JSON on its own socket, and `gpspipe` is its
//! client: one short-lived reader per refresh gives the latest position, the
//! satellites it used and the speed, without the bar owning a socket or a
//! parser for a protocol it does not speak.  The sentences are read with the
//! bar's own small JSON reader.
//!
//! With no fix the module is quiet by default: a position is worth a place on
//! the bar, "no fix" is not.  `#:show-off?` keeps it visible for a machine that
//! is meant to show its search.

use gtk4 as gtk;

use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::command;
use crate::icons;
use crate::json::Json;
use crate::modules::ModuleContext;

pub const DEFAULT_INTERVAL_SECONDS: u32 = 5;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Reading {
    /// gpsd's mode: 0 unknown, 1 no fix, 2 two-dimensional, 3 three-dimensional.
    pub mode: i32,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub speed_mps: f64,
    pub altitude_m: f64,
    pub satellites: i64,
    pub time: String,
}

impl Reading {
    pub fn has_fix(&self) -> bool {
        self.mode >= 2 && self.latitude.is_some() && self.longitude.is_some()
    }

    pub fn latitude(&self) -> String {
        self.latitude
            .map(|value| format!("{value:.5}"))
            .unwrap_or_default()
    }

    pub fn longitude(&self) -> String {
        self.longitude
            .map(|value| format!("{value:.5}"))
            .unwrap_or_default()
    }
}

/// `gpspipe` reading the host and port the configuration named, with the
/// environment libgps already understands.
pub fn command(host: &str, port: Option<i64>) -> String {
    let mut prefix = String::new();

    if !host.trim().is_empty() {
        prefix.push_str(&format!("GPSD_HOST={} ", command::shell_quote(host.trim())));
    }

    if let Some(port) = port {
        prefix.push_str(&format!("GPSD_PORT={} ", port.clamp(1, 65_535)));
    }

    // `-x` bounds the read: gpsd sends a TPV once a second, so a count would
    // either wait past the module's command deadline or return nothing.
    format!("{prefix}gpspipe -w -x 4 2>/dev/null")
}

/// The last position in a run of sentences, and the satellites counted from
/// any SKY sentence in the same run.
pub fn parse(text: &str) -> Option<Reading> {
    let mut reading: Option<Reading> = None;
    let mut satellites = 0;

    for line in text.lines() {
        let Ok(value) = Json::parse(line.trim()) else {
            continue;
        };

        match value.get_str("class") {
            Some("TPV") => {
                let mut tpv = reading.take().unwrap_or_default();

                if let Some(mode) = value.get_integer("mode") {
                    tpv.mode = mode.clamp(0, 3) as i32;
                }

                if let Some(latitude) = value.get("lat").and_then(Json::as_f64) {
                    tpv.latitude = Some(latitude);
                }

                if let Some(longitude) = value.get("lon").and_then(Json::as_f64) {
                    tpv.longitude = Some(longitude);
                }

                if let Some(speed) = value.get("speed").and_then(Json::as_f64) {
                    tpv.speed_mps = speed.max(0.0);
                }

                if let Some(altitude) = value.get("alt").and_then(Json::as_f64) {
                    tpv.altitude_m = altitude;
                }

                if let Some(time) = value.get_str("time").filter(|time| !time.is_empty()) {
                    tpv.time = time.to_owned();
                }

                reading = Some(tpv);
            }
            Some("SKY") => {
                if let Some(used) = value.get("satellites").and_then(Json::array) {
                    satellites = used
                        .iter()
                        .filter(|satellite| satellite.get_bool("used", false))
                        .count() as i64;
                }
            }
            _ => {}
        }
    }

    let mut reading = reading?;

    // A TPV with neither coordinate is a receiver that is still looking; a
    // previous fix, if there was one, is the reading that is still true.
    if reading.latitude.is_none() && reading.longitude.is_none() {
        return None;
    }

    reading.satellites = satellites;

    Some(reading)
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
    let host_name = module.text("host").unwrap_or_default();
    let port = module.integer("port");
    let command_line = command(&host_name, port);
    let callback_host = host.clone();
    let show_off = module.boolean("show-off?").unwrap_or(false);
    let module = module.clone();

    host.run_command(&command_line, move |text| {
        let Some(text) = text else {
            callback_host.set_visible(false);

            return;
        };
        let reading = parse(&text);

        callback_host.remove_class("fix");
        callback_host.remove_class("searching");

        let Some(reading) = reading else {
            if show_off {
                callback_host.set_visible(true);
                callback_host.add_class("searching");
                callback_host.present_icon(
                    module.text("no-fix-format").as_deref().unwrap_or("no fix"),
                    icons::GPS,
                    &[],
                );
            } else {
                callback_host.set_visible(false);
            }

            return;
        };

        if !reading.has_fix() {
            if show_off {
                callback_host.set_visible(true);
                callback_host.add_class("searching");
                callback_host.present_icon(
                    module.text("no-fix-format").as_deref().unwrap_or("no fix"),
                    icons::GPS,
                    &[],
                );
            } else {
                callback_host.set_visible(false);
            }

            return;
        }

        callback_host.set_visible(true);
        callback_host.add_class("fix");

        let latitude = reading.latitude();
        let longitude = reading.longitude();
        let speed = format!("{:.1}", reading.speed_mps * 3.6);
        let altitude = format!("{:.0}", reading.altitude_m);
        let satellites = reading.satellites.to_string();
        let mode = match reading.mode {
            3 => "3D",
            2 => "2D",
            _ => "no",
        };
        let values = [
            ("lat", latitude.as_str()),
            ("lon", longitude.as_str()),
            ("speed", speed.as_str()),
            ("altitude", altitude.as_str()),
            ("satellites", satellites.as_str()),
            ("mode", mode),
            ("time", reading.time.as_str()),
        ];
        let format = callback_host
            .settings()
            .format
            .as_deref()
            .unwrap_or("{icon} {lat}, {lon}");
        let icon = callback_host
            .settings()
            .icon
            .as_deref()
            .unwrap_or(icons::GPS);
        let tooltip = callback_host
            .settings()
            .tooltip
            .as_ref()
            .map(|_| String::new());
        let tooltip = if tooltip.is_none() {
            // A SKY sentence is not guaranteed in a four-second read; the
            // count is only shown when gpsd actually sent one.
            let satellites = if reading.satellites > 0 {
                format!(" · {} satellites", reading.satellites)
            } else {
                String::new()
            };

            Some(format!(
                "{mode} fix{satellites}\n{speed} km/h · {altitude} m\n{}",
                reading.time
            ))
        } else {
            None
        };

        callback_host.present_with(format, icon, tooltip.as_deref(), &values);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENTENCES: &str = concat!(
        r#"{"class":"VERSION","release":"3.25"}"#,
        "\n",
        r#"{"class":"SKY","satellites":[{"PRN":2,"used":true},{"PRN":5,"used":false},{"PRN":9,"used":true}]}"#,
        "\n",
        r#"{"class":"TPV","device":"/dev/ttyUSB0","mode":3,"time":"2026-12-01T08:00:00.000Z","lat":59.3293,"lon":18.0686,"alt":18.4,"speed":1.5}"#,
        "\n",
        r#"{"class":"TPV","device":"/dev/ttyUSB0","mode":1}"#,
        "\n"
    );

    #[test]
    fn a_three_dimensional_fix_carries_position_and_satellites() {
        let reading = parse(SENTENCES).expect("a TPV sentence");

        // The last TPV wins, and it has no fix, so the position it did not
        // repeat is kept from the previous sentence: gpsd sends only what
        // moved, and a lost fix must not erase where the machine is.
        assert_eq!(reading.mode, 1);
        assert_eq!(reading.latitude(), "59.32930");
        assert_eq!(reading.longitude(), "18.06860");
        assert_eq!(reading.satellites, 2);
        assert!(!reading.has_fix());
    }

    #[test]
    fn a_fix_is_two_or_three_dimensions_with_a_position() {
        let text = r#"{"class":"TPV","mode":2,"lat":-33.8688,"lon":151.2093,"speed":0}"#;
        let reading = parse(text).expect("a TPV sentence");

        assert!(reading.has_fix());
        assert_eq!(reading.latitude(), "-33.86880");
        assert_eq!(reading.longitude(), "151.20930");
        assert_eq!(reading.satellites, 0);
    }

    #[test]
    fn junk_and_partial_sentences_are_not_a_reading() {
        assert!(parse("not json\n").is_none());
        assert!(parse(r#"{"class":"TPV","mode":1}"#).is_none());
        assert!(parse(r#"{"class":"VERSION"}"#).is_none());
    }

    #[test]
    fn the_host_and_port_reach_libgps_as_one_environment() {
        assert_eq!(command("", None), "gpspipe -w -x 4 2>/dev/null");
        assert_eq!(
            command("gps.local", Some(2947)),
            "GPSD_HOST=gps.local GPSD_PORT=2947 gpspipe -w -x 4 2>/dev/null"
        );
    }
}
