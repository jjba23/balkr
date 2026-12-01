// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The custom-command reading, ported from `modules/custom.c`.
//!
//! The reading is the command's first line.  `#:interval 0` makes it a static
//! label for a glyph that only exists to be clicked.
//!
//! Like every other reading it wears the bar's own `#:format` and `#:icon`, and
//! a command may name the mark itself: `printf 'balkr-lock-symbolic'` with
//! `#:format "{icon}"` is one clickable mark, and the reading that names it can
//! change between two refreshes.  That is how a desktop draws the readings that
//! belong to another program - the launcher, the notification centre, the
//! password manager - while the artwork stays the bar's own ([`crate::icons`]).
//!
//! `#:return-type "json"` lets the command answer with an object instead of a
//! sentence: `{"text": "...", "icon": "...", "tooltip": "...", "class": "..."}`.
//! The pieces are independent, so a script can paint a different reading from
//! the one it explains on hover, wear a mark of its own, and put the underside
//! of a state on the reading as CSS classes without a second module to notice
//! it.  A command whose output is not an object falls back to the text reading
//! rather than leaving the bar blank.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;

use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::format;
use crate::icons;
use crate::json::Json;
use crate::modules::ModuleContext;

pub const DEFAULT_INTERVAL_SECONDS: u32 = 5;

/// The format a reading wears when the configuration names none.
pub const DEFAULT_FORMAT: &str = "{text}";

/// How the command's output is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReturnType {
    /// The first line is the reading.
    #[default]
    Text,
    /// The output is one JSON object with `text`, `icon`, `tooltip` and `class`.
    Json,
}

impl ReturnType {
    /// `json` (in any case) asks for the object form; anything else is text.
    pub fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some(value) if value.eq_ignore_ascii_case("json") => Self::Json,
            _ => Self::Text,
        }
    }
}

/// One reading from a JSON-answering command.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CustomReading {
    pub text: String,
    /// The mark the reading named for itself, if it named one.
    pub icon: Option<String>,
    pub tooltip: Option<String>,
    /// Whitespace-separated CSS classes the reading asked for.
    pub classes: Vec<String>,
}

/// The first line, shortened to `max_length` characters; zero means no limit.
pub fn reading(text: &str, max_length: i32) -> String {
    format::truncate_utf8(format::first_line(text), max_length)
}

/// Read a JSON answer.  `None` means the output is not an object and the
/// caller should fall back to the text reading.
///
/// A missing `text` is an empty reading rather than a missing one: a script
/// that only wants to change its tooltip can say so.  A missing `tooltip`
/// means the configured one (or none) applies, so the two authorities never
/// fight over the hover text.
pub fn json_reading(text: &str, max_length: i32) -> Option<CustomReading> {
    let value = Json::parse(text.trim()).ok()?;

    value.object()?;

    let text = value.get("text").and_then(Json::as_str).unwrap_or_default();
    let icon = value
        .get("icon")
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|icon| !icon.is_empty())
        .map(str::to_owned);
    let tooltip = value
        .get("tooltip")
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|tooltip| !tooltip.is_empty())
        .map(str::to_owned);
    let classes = value
        .get("class")
        .and_then(Json::as_str)
        .map(|classes| {
            classes
                .split_whitespace()
                .filter(|class| !class.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    Some(CustomReading {
        text: reading(text, max_length),
        icon,
        tooltip,
        classes,
    })
}

/// The mark this reading wears, if it wears one.
///
/// The `#:icon` a configuration named wins, exactly as it does on every other
/// reading.  A command that names the mark itself - `printf 'balkr-lock-symbolic'`,
/// or an `icon` in its JSON answer - wears that one instead, and a reading is
/// free to change it on any refresh, which is what a mark that shows a state is
/// for.  The configuration wins over the reading because a settings file is the
/// last word on how its bar looks.
///
/// A mark is only taken where the format asked for one: `#:format "{icon}"` or
/// `"{icon} {text}"`.  A format without `{icon}` did not ask for a leading
/// mark, so a sentence that happens to end in `-symbolic` still paints as a
/// sentence rather than disappearing into an icon.
pub fn mark<'a>(
    format: &str,
    configured: Option<&'a str>,
    reading: Option<&'a str>,
) -> Option<&'a str> {
    if let Some(configured) = configured.map(str::trim).filter(|name| !name.is_empty()) {
        return Some(configured);
    }

    let reading = reading.map(str::trim).filter(|name| !name.is_empty())?;

    (format.contains("{icon}") && icons::is_icon_name(reading)).then_some(reading)
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let command = module.text("exec").filter(|value| !value.is_empty());
    let max_length = module
        .integer("max-length")
        .unwrap_or(0)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let return_type = ReturnType::parse(module.text("return-type").as_deref());
    let (root, host) = ModuleHost::new(
        module,
        DEFAULT_INTERVAL_SECONDS,
        context.spacing,
        context.icon_font.as_deref(),
    );
    let dynamic = Rc::new(RefCell::new(Vec::<String>::new()));

    if let Some(label) = host.add_label()
        && max_length > 0
    {
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    }

    host.start(move |host| update(command.as_deref(), max_length, return_type, host, &dynamic));

    Some(root)
}

fn update(
    command: Option<&str>,
    max_length: i32,
    return_type: ReturnType,
    host: &ModuleHost,
    dynamic: &Rc<RefCell<Vec<String>>>,
) {
    let Some(command) = command else {
        host.set_text("");

        return;
    };
    let callback_host = host.clone();
    let dynamic = Rc::clone(dynamic);

    host.run_command(command, move |text| {
        let Some(text) = text else {
            return;
        };

        let reading = match return_type {
            ReturnType::Json => json_reading(&text, max_length).unwrap_or_else(|| {
                // A script that promised JSON and printed a sentence still gets
                // its sentence drawn: a broken reading is quieter than a blank
                // module and much easier to debug.
                CustomReading {
                    text: reading(&text, max_length),
                    icon: None,
                    tooltip: None,
                    classes: Vec::new(),
                }
            }),
            ReturnType::Text => CustomReading {
                text: reading(&text, max_length),
                icon: None,
                tooltip: None,
                classes: Vec::new(),
            },
        };

        for class in dynamic.borrow_mut().drain(..) {
            callback_host.remove_class(&class);
        }

        for class in &reading.classes {
            callback_host.add_class(class);
            dynamic.borrow_mut().push(class.clone());
        }

        let values = [("text", reading.text.as_str())];
        let settings = callback_host.settings();
        let format = settings
            .format
            .clone()
            .unwrap_or_else(|| DEFAULT_FORMAT.to_owned());
        // The command's answer names the mark when the configuration named
        // none: `printf 'balkr-lock-symbolic'` under `#:format "{icon}"` is one
        // clickable mark in the bar's own artwork.
        let named = reading.icon.as_deref().or(Some(reading.text.as_str()));
        let icon = mark(&format, settings.icon.as_deref(), named).unwrap_or_default();
        let tooltip = reading.tooltip.as_deref();

        callback_host.present_with(&format, icon, tooltip, &values);

        if tooltip.is_none() && callback_host.settings().tooltip.is_none() {
            callback_host.clear_tooltip();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_json_reading_carries_its_three_parts() {
        let reading = json_reading(
            r#"{"text": "42 °C", "tooltip": "hot", "class": "warning hot"}"#,
            0,
        )
        .expect("an object");

        assert_eq!(reading.text, "42 °C");
        assert_eq!(reading.icon, None);
        assert_eq!(reading.tooltip.as_deref(), Some("hot"));
        assert_eq!(reading.classes, vec!["warning", "hot"]);
    }

    #[test]
    fn a_json_reading_may_name_its_own_mark() {
        let reading = json_reading(r#"{"icon": "balkr-lock-symbolic", "text": "locked"}"#, 0)
            .expect("an object");

        assert_eq!(reading.icon.as_deref(), Some("balkr-lock-symbolic"));
        assert_eq!(reading.text, "locked");

        let blank = json_reading(r#"{"icon": "  ", "text": "ok"}"#, 0).expect("an object");

        assert_eq!(blank.icon, None);
    }

    #[test]
    fn the_readings_mark_is_the_configured_one_then_its_own() {
        // The configuration wins over the command, on the bar and in the file.
        assert_eq!(
            mark(
                "{icon} {text}",
                Some("balkr-cpu-symbolic"),
                Some("balkr-lock-symbolic")
            ),
            Some("balkr-cpu-symbolic")
        );

        // A reading that names a mark wears it, where the format asked for one.
        assert_eq!(
            mark("{icon}", None, Some("balkr-lock-symbolic")),
            Some("balkr-lock-symbolic")
        );
        assert_eq!(
            mark("{icon} {text}", None, Some(" balkr-lock-symbolic ")),
            Some("balkr-lock-symbolic")
        );

        // A format without `{icon}` did not ask for a leading mark, so a
        // sentence that ends in `-symbolic` is still a sentence.
        assert_eq!(mark("{text}", None, Some("balkr-lock-symbolic")), None);

        // A reading that names nothing, or names a name that is a glyph,
        // wears no mark at all.
        assert_eq!(mark("{icon} {text}", None, Some("14:55")), None);
        assert_eq!(mark("{icon} {text}", None, Some("  ")), None);
        assert_eq!(mark("{icon}", None, None), None);
        assert_eq!(mark("{icon}", Some("  "), None), None);
    }

    #[test]
    fn a_part_a_script_left_out_is_not_invented() {
        let reading = json_reading(r#"{"text": "ok"}"#, 0).expect("an object");

        assert_eq!(reading.text, "ok");
        assert_eq!(reading.tooltip, None);
        assert!(reading.classes.is_empty());

        let only_tooltip =
            json_reading(r#"{"tooltip": "behind the scenes"}"#, 0).expect("an object");

        assert_eq!(only_tooltip.text, "");
        assert_eq!(only_tooltip.tooltip.as_deref(), Some("behind the scenes"));
    }

    #[test]
    fn a_sentence_is_not_a_json_reading() {
        assert!(json_reading("now playing", 0).is_none());
        assert!(json_reading("[1, 2]", 0).is_none());
        assert!(json_reading(r#"{"text": "cut off""#, 0).is_none());
    }

    #[test]
    fn a_json_reading_is_cut_like_a_text_one() {
        let reading = json_reading(r#"{"text": "a long line\nsecond"}"#, 6).expect("an object");

        assert_eq!(reading.text, "a long…");
    }

    #[test]
    fn the_return_type_spelling_is_forgiving() {
        assert_eq!(ReturnType::parse(Some("json")), ReturnType::Json);
        assert_eq!(ReturnType::parse(Some(" JSON ")), ReturnType::Json);
        assert_eq!(ReturnType::parse(Some("text")), ReturnType::Text);
        assert_eq!(ReturnType::parse(None), ReturnType::Text);
    }
}
