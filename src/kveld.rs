// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! Client for `kveld`'s runtime control socket.
//!
//! `kveld` listens on `$XDG_RUNTIME_DIR/kveld/control.sock` (or a per-user
//! directory under `$TMPDIR`) and speaks one line per request:
//!
//! - `status` -> `ok enabled=true mode=scheduled temperature=3400 active=false strength=0.00 start=19:00 end=07:00 transition=30`
//! - `toggle` -> `ok enabled` | `ok disabled`
//! - `enable` / `disable` -> `ok enabled` | `ok disabled`
//! - `temperature <K>` -> `ok temperature=<K>`
//! - `mode scheduled|always` -> `ok mode=scheduled|always`
//!
//! An older `kveld` that only knows `toggle` answers `error unknown request`
//! to `status`; [`query_status`] recognizes that and marks
//! `supports_extended = false` so the bar still toggles it cleanly.

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

pub const MIN_TEMPERATURE: i32 = 1_000;
pub const MAX_TEMPERATURE: i32 = 6_500;
pub const DEFAULT_TEMPERATURE: i32 = 3_400;
pub const TEMPERATURE_STEP: i32 = 100;

const SOCKET_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub running: bool,
    pub supports_extended: bool,
    pub enabled: bool,
    pub mode: String,
    pub temperature: i32,
    pub active: bool,
    pub strength: f64,
    pub start: String,
    pub end: String,
    pub transition: i32,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            running: false,
            supports_extended: false,
            enabled: false,
            mode: "scheduled".to_owned(),
            temperature: DEFAULT_TEMPERATURE,
            active: false,
            strength: 0.0,
            start: "19:00".to_owned(),
            end: "07:00".to_owned(),
            transition: 30,
        }
    }
}

impl Status {
    pub fn state_label(&self) -> &'static str {
        if !self.running {
            "not running"
        } else if !self.supports_extended {
            "running"
        } else if self.active {
            "active"
        } else if self.enabled && self.mode == "scheduled" {
            "scheduled"
        } else if self.enabled {
            "on"
        } else {
            "off"
        }
    }
}

/// `$XDG_RUNTIME_DIR/kveld/control.sock`, matching `kveld::control::socket_path`.
pub fn socket_path() -> PathBuf {
    if let Some(directory) = std::env::var_os("XDG_RUNTIME_DIR").filter(|value| !value.is_empty()) {
        return PathBuf::from(directory).join("kveld/control.sock");
    }

    let temporary = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));

    // SAFETY: `geteuid` takes no arguments and cannot fail.
    let uid = unsafe { libc::geteuid() };

    temporary.join(format!("kveld-{uid}/control.sock"))
}

pub fn send_verb(verb: &str) -> Result<String, String> {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path).map_err(|error| match error.kind() {
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => {
            "no kveld daemon is running".to_owned()
        }
        _ => format!("could not reach kveld: {error}"),
    })?;

    stream
        .set_read_timeout(Some(SOCKET_TIMEOUT))
        .and_then(|()| stream.set_write_timeout(Some(SOCKET_TIMEOUT)))
        .map_err(|error| format!("could not prepare kveld socket: {error}"))?;

    writeln!(stream, "{verb}").map_err(|error| format!("could not write to kveld: {error}"))?;

    let mut line = String::new();

    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(|error| format!("kveld did not answer: {error}"))?;

    let answer = line.trim().to_owned();

    if let Some(reason) = answer.strip_prefix("error ") {
        Err(reason.to_owned())
    } else if answer.is_empty() {
        Err("kveld closed the connection without an answer".to_owned())
    } else {
        Ok(answer)
    }
}

pub fn query_status() -> Status {
    match send_verb("status") {
        Ok(line) => parse_status(&line).unwrap_or_else(|| Status {
            running: true,
            supports_extended: false,
            ..Status::default()
        }),
        Err(reason) if reason.contains("unknown request") => Status {
            running: true,
            supports_extended: false,
            enabled: true,
            ..Status::default()
        },
        Err(_) => Status::default(),
    }
}

pub fn set_enabled(enabled: bool) -> Result<bool, String> {
    let verb = if enabled { "enable" } else { "disable" };

    match send_verb(verb) {
        Ok(answer) => Ok(answer.strip_prefix("ok ").unwrap_or(&answer) == "enabled"),
        Err(reason) if reason.contains("unknown request") => toggle(),
        Err(error) => Err(error),
    }
}

pub fn toggle() -> Result<bool, String> {
    let answer = send_verb("toggle")?;

    Ok(answer.strip_prefix("ok ").unwrap_or(&answer) == "enabled")
}

pub fn set_temperature(kelvin: i32) -> Result<i32, String> {
    let clamped = kelvin.clamp(MIN_TEMPERATURE, MAX_TEMPERATURE);
    let answer = send_verb(&format!("temperature {clamped}"))?;
    let body = answer.strip_prefix("ok ").unwrap_or(&answer);

    Ok(body
        .strip_prefix("temperature=")
        .and_then(|value| value.parse::<i32>().ok())
        .unwrap_or(clamped)
        .clamp(MIN_TEMPERATURE, MAX_TEMPERATURE))
}

pub fn set_mode(mode: &str) -> Result<String, String> {
    let normalized = match mode {
        "always" => "always",
        _ => "scheduled",
    };
    let answer = send_verb(&format!("mode {normalized}"))?;
    let body = answer.strip_prefix("ok ").unwrap_or(&answer);

    Ok(body.strip_prefix("mode=").unwrap_or(normalized).to_owned())
}

/// Parse `ok enabled=true mode=scheduled temperature=3400 active=false strength=0.00 start=19:00 end=07:00 transition=30`.
pub fn parse_status(line: &str) -> Option<Status> {
    let body = line.trim().strip_prefix("ok ").unwrap_or(line.trim());

    if body.is_empty() {
        return None;
    }

    let mut status = Status {
        running: true,
        supports_extended: true,
        ..Status::default()
    };
    let mut saw_field = false;

    for token in body.split_whitespace() {
        let Some((key, value)) = token.split_once('=') else {
            continue;
        };

        saw_field = true;

        match key {
            "enabled" => status.enabled = value == "true",
            "mode" => status.mode = value.to_owned(),
            "temperature" => {
                if let Ok(kelvin) = value.parse::<i32>() {
                    status.temperature = kelvin.clamp(MIN_TEMPERATURE, MAX_TEMPERATURE);
                }
            }
            "active" => status.active = value == "true",
            "strength" => {
                if let Ok(strength) = value.parse::<f64>() {
                    status.strength = strength.clamp(0.0, 1.0);
                }
            }
            "start" => status.start = value.to_owned(),
            "end" => status.end = value.to_owned(),
            "transition" => {
                if let Ok(minutes) = value.parse::<i32>() {
                    status.transition = minutes.max(0);
                }
            }
            _ => {}
        }
    }

    saw_field.then_some(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_line_parses_all_fields() {
        let status = parse_status(
            "ok enabled=true mode=scheduled temperature=2900 active=true strength=0.75 start=19:30 end=06:45 transition=20",
        )
        .expect("status parses");

        assert!(status.running);
        assert!(status.supports_extended);
        assert!(status.enabled);
        assert_eq!(status.mode, "scheduled");
        assert_eq!(status.temperature, 2900);
        assert!(status.active);
        assert!((status.strength - 0.75).abs() < 1e-6);
        assert_eq!(status.start, "19:30");
        assert_eq!(status.end, "06:45");
        assert_eq!(status.transition, 20);
        assert_eq!(status.state_label(), "active");
    }

    #[test]
    fn out_of_range_temperature_is_clamped() {
        let status = parse_status("ok enabled=false temperature=99000").expect("status parses");

        assert!(!status.enabled);
        assert_eq!(status.temperature, MAX_TEMPERATURE);
        assert_eq!(status.state_label(), "off");
    }

    #[test]
    fn empty_or_non_kv_status_is_rejected() {
        assert_eq!(parse_status(""), None);
        assert_eq!(parse_status("ok enabled"), None);
    }
}
