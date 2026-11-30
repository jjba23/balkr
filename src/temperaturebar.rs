// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The temperature of one sensor.
//!
//! Two kernel interfaces answer the same question and neither is universal:
//! `hwmon` names its chips (`coretemp`, `k10temp`, `acpitz`, …), while
//! `thermal` names zones by type and is what a machine without a hwmon driver
//! still has.  Both report millidegrees.  This module reads hwmon first, falls
//! back to the thermal zones, and -- unless `#:sensor` names one -- draws the
//! hottest reading it found, because the interesting number on a bar is the
//! one nearest trouble.  A named sensor is looked for on both interfaces: a
//! machine with hwmon chips still has zones, and a settings file may name one
//! of them.
//!
//! A sensor that cannot be found is not another sensor's temperature: an
//! explicitly named sensor that the machine does not have hides the module
//! instead of quietly showing a neighbour.

use std::fs;
use std::path::{Path, PathBuf};

use gtk4 as gtk;

use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::modules::ModuleContext;

pub const DEFAULT_INTERVAL_SECONDS: u32 = 10;
/// Degrees at which the reading is marked critical (the `critical` CSS class).
pub const DEFAULT_CRITICAL: i64 = 90;
pub const DEFAULT_FORMAT: &str = "{icon} {temperature}°C";
pub const DEFAULT_ICON: &str = crate::icons::TEMPERATURE;
pub const DEFAULT_TOOLTIP: &str = "{sensor}: {temperature}°C";
const HWMON_ROOT: &str = "/sys/class/hwmon";
const THERMAL_ROOT: &str = "/sys/class/thermal";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// The hwmon chip name, or the thermal zone's type.
    pub sensor: String,
    pub millidegrees: i64,
}

impl Reading {
    /// Whole degrees Celsius, rounded to the nearest one.
    pub fn celsius(&self) -> i32 {
        celsius(self.millidegrees)
    }
}

/// `millidegrees` as whole degrees, rounded half away from zero.  A sensor may
/// report a negative temperature; it rounds like any other number.
pub fn celsius(millidegrees: i64) -> i32 {
    (millidegrees as f64 / 1000.0).round() as i32
}

/// One `temp*_input` (or `temp`) file, as a signed number of millidegrees.
pub fn parse_millidegrees(text: &str) -> Option<i64> {
    text.trim().parse().ok()
}

fn read_number(path: &Path) -> Option<i64> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| parse_millidegrees(&text))
}

/// The entries of `root`, sorted, so two sensors with the same temperature
/// always answer the same name.  A missing root is simply no entries.
fn entries(root: &Path) -> Vec<PathBuf> {
    let mut paths = match fs::read_dir(root) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .collect::<Vec<PathBuf>>(),
        Err(_) => return Vec::new(),
    };

    paths.sort();
    paths
}

/// Every `temp*_input` under a hwmon root, named after its chip.
fn hwmon_readings(root: &Path) -> Vec<Reading> {
    let mut readings = Vec::new();

    for chip in entries(root) {
        let sensor = match fs::read_to_string(chip.join("name")) {
            Ok(name) => name.trim().to_owned(),
            // A chip directory with no `name` file is still a chip; its
            // directory name is the only handle there is.
            Err(_) => chip
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_owned(),
        };

        for file in entries(&chip) {
            let Some(name) = file.file_name().and_then(|name| name.to_str()) else {
                continue;
            };

            if !(name.starts_with("temp") && name.ends_with("_input")) {
                continue;
            }

            if let Some(millidegrees) = read_number(&file) {
                readings.push(Reading {
                    sensor: sensor.clone(),
                    millidegrees,
                });
            }
        }
    }

    readings
}

/// Every thermal zone under a thermal root, named after its type.
fn thermal_readings(root: &Path) -> Vec<Reading> {
    let mut readings = Vec::new();

    for zone in entries(root) {
        let Ok(sensor) = fs::read_to_string(zone.join("type")) else {
            continue;
        };

        if let Some(millidegrees) = read_number(&zone.join("temp")) {
            readings.push(Reading {
                sensor: sensor.trim().to_owned(),
                millidegrees,
            });
        }
    }

    readings
}

/// The reading to draw.
///
/// `sensor` names a hwmon chip or a thermal zone type: an exact name wins,
/// then a substring (so `coretemp` finds `coretemp-isa-0000`).  A name that is
/// not there answers `None`, because a bug in a settings file must not look
/// like a cool machine.  No name at all answers the hottest sensor.
pub fn choose(readings: Vec<Reading>, sensor: Option<&str>) -> Option<Reading> {
    if readings.is_empty() {
        return None;
    }

    if let Some(wanted) = sensor.filter(|value| !value.is_empty()) {
        let exact = readings.iter().find(|reading| reading.sensor == wanted);

        if let Some(found) = exact {
            return Some(found.clone());
        }

        return readings
            .iter()
            .find(|reading| reading.sensor.contains(wanted))
            .cloned();
    }

    readings
        .into_iter()
        .max_by_key(|reading| reading.millidegrees)
}

/// hwmon first, thermal zones second, both rooted at `hwmon` and `thermal` so
/// a test can supply fixtures instead of the machine's own sensors.
///
/// Without a name, hwmon decides the reading and the zones only answer when no
/// chip reported anything.  With a name, both interfaces are searched: hwmon
/// having a chip or two says nothing about the zone a settings file may ask
/// for, so a zone name must not hide the module on a machine that also has
/// chips.
pub fn reading_at(hwmon: &Path, thermal: &Path, sensor: Option<&str>) -> Option<Reading> {
    let named = sensor.filter(|value| !value.is_empty());
    let readings = hwmon_readings(hwmon);

    choose(readings, named).or_else(|| choose(thermal_readings(thermal), named))
}

pub fn reading(sensor: Option<&str>) -> Option<Reading> {
    reading_at(Path::new(HWMON_ROOT), Path::new(THERMAL_ROOT), sensor)
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let module = module.clone();
    let sensor = module.text("sensor").filter(|value| !value.is_empty());
    let critical = module
        .integer("critical")
        .unwrap_or(DEFAULT_CRITICAL)
        .clamp(-100, 1000) as i32;
    let (root, host) = ModuleHost::new(
        &module,
        DEFAULT_INTERVAL_SECONDS,
        context.spacing,
        context.icon_font.as_deref(),
    );

    host.add_label();
    host.start(move |host| update(sensor.as_deref(), critical, host));

    Some(root)
}

fn update(sensor: Option<&str>, critical: i32, host: &ModuleHost) {
    let Some(reading) = reading(sensor) else {
        host.set_visible(false);
        host.set_text("");

        return;
    };

    host.set_visible(true);

    let degrees = reading.celsius();
    let temperature = degrees.to_string();
    let values = [
        ("temperature", temperature.as_str()),
        ("sensor", reading.sensor.as_str()),
    ];

    if degrees >= critical {
        host.add_class("critical");
    } else {
        host.remove_class("critical");
    }

    host.present_default(DEFAULT_FORMAT, DEFAULT_ICON, DEFAULT_TOOLTIP, &values);
}
