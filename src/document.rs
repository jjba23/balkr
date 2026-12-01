// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! `bar.json`, a snapshot a host may write and this program reads.
//!
//! This is a compatibility path, not the bar's normal configuration: balkr
//! evaluates its own Scheme.  When a snapshot is given with `--settings`, it
//! carries the evaluated result, so the bar does not read Scheme for it.  The
//! document carries a version so a snapshot written by a newer writer is
//! refused rather than half-understood, and it carries the two things that
//! belong to the host rather than to the bar -- the window's CSS id and the
//! stylesheet generated for it -- beside the [`BarSettings`] the engine
//! understands.
//!
//! Two rules keep a bar forward compatible: a key this build does not know is
//! ignored, and a key that is absent takes [`BarSettings::default`]'s value.  A
//! snapshot with a new material option therefore still draws.

use std::path::Path;

use crate::bar::{BarSettings, SchemeValue};
use crate::json::Json;

/// The only document version this build reads.  A reader that does not know the
/// version must refuse the file instead of guessing at its meaning.
pub const VERSION: i64 = 1;

/// One bar: the host's half and the engine's half.
#[derive(Debug, Clone, PartialEq)]
pub struct BarDocument {
    /// The CSS id the writer generated, so the snapshot's own rules -- which
    /// name `window#<id>` -- match the window this program builds.
    pub widget_id: String,
    /// The stylesheet the writer generated for this bar, palette and material
    /// included.  It is the host's sheet, not something a bar invents.
    pub host_css: String,
    pub settings: BarSettings,
}

/// A whole snapshot: what the writer knew when it wrote the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub generation: u64,
    /// The writer's version, for a log line and for `--print-css`.
    pub whelk: String,
    /// The settings file the snapshot was evaluated from.
    pub config: String,
    pub bars: Vec<BarDocument>,
}

/// Read and decode the snapshot at `path`.
pub fn read(path: &Path) -> Result<Document, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("could not read {}: {error}", path.display()))?;

    decode(&text).map_err(|error| format!("{}: {error}", path.display()))
}

/// Decode a snapshot, or say why it cannot be used.
pub fn decode(text: &str) -> Result<Document, String> {
    let root = Json::parse(text).map_err(|error| format!("the snapshot is not JSON: {error}"))?;

    let Some(version) = root.get_integer("version") else {
        return Err(format!(
            "the snapshot names no version; this balkr reads version {VERSION}"
        ));
    };

    if version != VERSION {
        return Err(format!(
            "the snapshot is version {version}; this balkr reads version {VERSION}"
        ));
    }

    let generation = root
        .get_integer("generation")
        .and_then(|generation| u64::try_from(generation).ok())
        .unwrap_or(0);
    let bars = root
        .get("bars")
        .and_then(Json::array)
        .map(|bars| bars.iter().filter_map(bar).collect())
        .unwrap_or_default();

    Ok(Document {
        generation,
        whelk: root.get_str("whelk").unwrap_or_default().to_owned(),
        config: root.get_str("config").unwrap_or_default().to_owned(),
        bars,
    })
}

/// Decode one bar entry.  An entry without a `settings` object at all is still
/// a bar -- a writer may describe a bare bar in one line -- but an entry that is
/// not an object is not a bar and is left out.
fn bar(entry: &Json) -> Option<BarDocument> {
    entry.object()?;

    let settings = BarSettings::from_alist(&scheme_alist(entry));
    // `from_alist` derives these from the module list; the snapshot states
    // them, and the writer's verdict is the one the tray reads, so it wins when
    // it is present.
    let mut settings = settings;

    if let Some(native) = entry.get("native_network").and_then(Json::as_bool) {
        settings.native_network = native;
    }

    if let Some(native) = entry.get("native_bluetooth").and_then(Json::as_bool) {
        settings.native_bluetooth = native;
    }

    let widget_id = entry
        .get_str("widget_id")
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("balkr-{}", settings.name));

    Some(BarDocument {
        widget_id,
        host_css: entry.get_str("host_css").unwrap_or_default().to_owned(),
        settings,
    })
}

/// The wire key of a bar field and the key [`BarSettings::from_alist`] reads.
///
/// The snapshot names its fields the way a JSON writer would -- `margin_top`,
/// `auto_hide` -- while the Scheme alist spells them the way the user wrote
/// them -- `margin-top`, `auto-hide?`.  Translating here means there is one
/// conversion into [`BarSettings`], the tested one, and a bar decodes exactly
/// as it did when the program read its own settings file.
const FIELDS: &[(&str, &str)] = &[
    ("name", "name"),
    ("theme", "theme"),
    ("edge", "edge"),
    ("layer", "layer"),
    ("monitor", "monitor"),
    ("monitors", "monitors"),
    ("when", "when"),
    ("height", "height"),
    ("margin_top", "margin-top"),
    ("margin_right", "margin-right"),
    ("margin_bottom", "margin-bottom"),
    ("margin_left", "margin-left"),
    ("exclusive", "exclusive?"),
    ("auto_hide", "auto-hide?"),
    ("keyboard", "keyboard?"),
    ("auto_hide_delay_ms", "auto-hide-delay"),
    ("spacing", "spacing"),
    ("padding", "padding"),
    ("font", "font"),
    ("font_size", "font-size"),
    ("icon_font", "icon-font"),
    ("foreground", "foreground"),
    ("background", "background"),
    ("accent", "accent"),
    ("border_color", "border-color"),
    ("radius", "radius"),
    ("module_radius", "module-radius"),
    ("menu_radius", "menu-radius"),
    ("border_width", "border-width"),
    ("opacity", "opacity"),
    ("css", "css"),
    ("left", "modules-left"),
    ("center", "modules-center"),
    ("right", "modules-right"),
    ("overflow", "overflow"),
    ("overflow_expanded", "overflow-expanded?"),
];

/// A bar entry as the alist [`BarSettings::from_alist`] reads.  Every field the
/// document carries is translated; a key the document does not have is simply
/// absent, which is how a missing key takes the default.
fn scheme_alist(entry: &Json) -> Vec<(String, SchemeValue)> {
    let mut alist = Vec::new();

    for (wire, key) in FIELDS {
        let Some(value) = entry.get(wire) else {
            continue;
        };
        let Some(value) = scheme_value(value, key) else {
            continue;
        };

        alist.push(((*key).to_owned(), value));
    }

    alist
}

/// One field's value, or `None` when the field says nothing (JSON `null`, or a
/// shape this build does not read for that key).
fn scheme_value(value: &Json, key: &str) -> Option<SchemeValue> {
    match key {
        "modules-left" | "modules-center" | "modules-right" | "overflow" => {
            modules(value).map(SchemeValue::List)
        }
        _ => match scalar(value) {
            SchemeValue::Other => None,
            value => Some(value),
        },
    }
}

/// The typed values an option keeps from the settings file: a boolean, a whole
/// number, a fraction, a string, an array or an object for a Scheme alist.
fn scalar(value: &Json) -> SchemeValue {
    match value {
        Json::Bool(value) => SchemeValue::Bool(*value),
        Json::Number(value) if value.is_finite() && value.fract() == 0.0 => {
            SchemeValue::Integer(*value as i64)
        }
        Json::Number(value) => SchemeValue::Number(*value),
        Json::String(value) => SchemeValue::Text(value.clone()),
        Json::Array(values) => SchemeValue::List(values.iter().map(scalar).collect()),
        Json::Object(entries) => SchemeValue::Alist(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), scalar(value)))
                .collect(),
        ),
        Json::Null => SchemeValue::Other,
    }
}

/// The modules of one row: `{"kind": ..., "options": {...}}` becomes the alist
/// [`crate::bar::ModuleSpec`] is built from.  A symbol travels as a string,
/// because every option reader accepts either.
fn modules(value: &Json) -> Option<Vec<SchemeValue>> {
    let entries = value.array()?;

    Some(
        entries
            .iter()
            .filter_map(|module| {
                // Only an object with a kind is a module; anything else in the
                // row is a shape this build does not read and is left out.
                module.object()?;

                let kind = module.get_str("kind").filter(|kind| !kind.is_empty())?;
                let options = match module.get("options") {
                    Some(Json::Object(options)) => SchemeValue::Alist(
                        options
                            .iter()
                            .map(|(key, value)| (key.clone(), scalar(value)))
                            .collect(),
                    ),
                    _ => SchemeValue::Alist(Vec::new()),
                };

                Some(SchemeValue::Alist(vec![
                    ("kind".to_owned(), SchemeValue::Symbol(kind.to_owned())),
                    ("options".to_owned(), options),
                ]))
            })
            .collect(),
    )
}
