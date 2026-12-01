// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The failed-unit reading: how many systemd units are in `failed`.  This is an
//! optional systemd integration, not a dependency of the bar: the command
//! checks for `systemctl` and reports itself unavailable when there is none.
//!
//! `systemctl list-units --state=failed` is the same list `systemctl --failed`
//! prints, without the bullet and the legend, so one line is one unit and the
//! first field is its name.  A healthy machine is quiet: the module hides at
//! zero unless `#:show-off?` asks for the row, and its tooltip names the units
//! that are not.

use gtk4 as gtk;

use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::icons;
use crate::modules::ModuleContext;

pub const COMMAND: &str = "command -v systemctl >/dev/null 2>&1 || \
     { printf '##unavailable\\n'; exit 0; }; \
     systemctl list-units --state=failed --no-legend --plain --no-pager 2>/dev/null || \
     printf '##unavailable\\n'";
pub const DEFAULT_INTERVAL_SECONDS: u32 = 10;
const TOOLTIP_UNITS: usize = 8;

/// Whether the command found no `systemctl` at all instead of no failures.
pub fn unavailable(text: &str) -> bool {
    text.lines().any(|line| line.trim() == "##unavailable")
}

/// The failed units in `systemctl`'s order.
pub fn parse(text: &str) -> Vec<String> {
    let mut units: Vec<String> = Vec::new();

    for line in text.lines() {
        let line = line.trim().trim_start_matches(['●', '*', ' ']).trim();
        let Some(unit) = line.split_whitespace().next() else {
            continue;
        };

        if !unit.contains('.') || unit.starts_with('(') || unit.ends_with('.') {
            continue;
        }

        if !units.iter().any(|seen| seen == unit) {
            units.push(unit.to_owned());
        }
    }

    units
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
        let units = text.as_deref().filter(|text| !unavailable(text)).map(parse);

        callback_host.remove_class("failed");
        callback_host.remove_class("ok");

        let Some(units) = units else {
            if show_off {
                callback_host.set_visible(true);
                callback_host.add_class("ok");
                callback_host.present_with(
                    module
                        .text("unavailable-format")
                        .as_deref()
                        .unwrap_or("no systemd"),
                    icons::WARNING,
                    Some("systemctl is not installed"),
                    &[],
                );
            } else {
                callback_host.set_visible(false);
            }

            return;
        };
        let count = units.len();

        if count == 0 {
            if show_off {
                callback_host.set_visible(true);
                callback_host.add_class("ok");
                callback_host.present_with(
                    module.text("ok-format").as_deref().unwrap_or("{icon} 0"),
                    icons::WARNING,
                    if callback_host.settings().tooltip.is_some() {
                        None
                    } else {
                        Some("No failed systemd units")
                    },
                    &[("count", "0")],
                );
            } else {
                callback_host.set_visible(false);
            }

            return;
        }

        callback_host.set_visible(true);
        callback_host.add_class("failed");

        let count_text = count.to_string();
        let values = [("count", count_text.as_str())];
        let format = callback_host
            .settings()
            .format
            .as_deref()
            .unwrap_or("{icon} {count}");
        let icon = callback_host
            .settings()
            .icon
            .as_deref()
            .unwrap_or(icons::WARNING);

        callback_host.present_with(
            format,
            icon,
            callback_host.settings().tooltip.as_deref(),
            &values,
        );

        if callback_host.settings().tooltip.is_none() {
            let mut lines = vec![format!("{count} failed unit(s)")];

            lines.extend(units.iter().take(TOOLTIP_UNITS).cloned());

            if count > TOOLTIP_UNITS {
                lines.push(format!("…and {} more", count - TOOLTIP_UNITS));
            }

            callback_host.set_tooltip(&lines.join("\n"));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_units_are_read_without_the_bullet_or_the_legend() {
        let text = "● foo.service loaded failed failed Foo\n\
                    bar.mount   loaded failed failed /mnt/bar\n\
                    \n\
                    0 loaded units listed.\n";

        assert_eq!(parse(text), vec!["foo.service", "bar.mount"]);
    }

    #[test]
    fn a_healthy_machine_lists_nothing() {
        assert!(parse("").is_empty());
        assert!(parse("0 loaded units listed.\n").is_empty());
    }

    #[test]
    fn a_missing_systemctl_is_not_a_healthy_machine() {
        assert!(unavailable("##unavailable\n"));
        assert!(!unavailable(""));
        assert!(parse("##unavailable\n").is_empty());
    }

    #[test]
    fn a_repeated_unit_is_named_once() {
        assert_eq!(
            parse("a.service loaded failed failed A\na.service loaded failed failed A\n"),
            vec!["a.service"]
        );
    }
}
