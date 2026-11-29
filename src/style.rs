// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The bar's shared spacing rhythm, its standalone skin and floating-surface
//! colour helpers.

use std::fmt::Write;

use gtk::gdk::RGBA;
use gtk4 as gtk;

use crate::bar::BarSettings;

/// The least opaque a floating surface may be.  A menu over a wallpaper has to
/// stay readable, and layer-shell offers no backdrop filter for it.
pub const SURFACE_ALPHA: f32 = 0.94;

/// A colour normalised through GTK's parser, or `None` when there is no
/// colour.  A transparent colour stays transparent, and a value GTK cannot
/// parse is passed through untouched.
pub fn solid(color: Option<&str>) -> Option<String> {
    color
        .filter(|value| !value.is_empty())
        .map(|value| alpha_at_least(value, SURFACE_ALPHA))
}

fn alpha_at_least(color: &str, floor: f32) -> String {
    let floor = floor.clamp(0.0, 1.0);
    let Ok(rgba) = RGBA::parse(color) else {
        return color.to_owned();
    };

    if rgba.alpha() <= 0.0 {
        return color.to_owned();
    }

    let rgba = rgba.with_alpha(rgba.alpha().max(floor));
    let red = (rgba.red() * 255.0).round() as u8;
    let green = (rgba.green() * 255.0).round() as u8;
    let blue = (rgba.blue() * 255.0).round() as u8;

    if rgba.alpha() >= 0.9995 {
        format!("rgb({red}, {green}, {blue})")
    } else {
        format!("rgba({red}, {green}, {blue}, {:.3})", rgba.alpha())
    }
}

/// The CSS id for a named surface.  Every character GTK might treat specially
/// becomes a dash.
pub fn widget_id(name: &str) -> String {
    let source = if name.is_empty() { "surface" } else { name };
    let mut id = String::from("balkr-");

    for character in source.chars() {
        id.push(
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character
            } else {
                '-'
            },
        );
    }

    id
}

/// The CSS ids for a whole configuration, in bar order.
///
/// A bar's name is its identity in logs, but CSS ids have to be unique: two
/// bars with the same name would otherwise share one rule set and the second
/// one's material would paint both.  The first `main` keeps `balkr-main`; a
/// second one gets `balkr-main-2`.
pub fn unique_widget_ids(bars: &[BarSettings]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::with_capacity(bars.len());

    for bar in bars {
        let base = widget_id(&bar.name);
        let mut id = base.clone();
        let mut suffix = 2;

        while ids.contains(&id) {
            id = format!("{base}-{suffix}");
            suffix += 1;
        }

        ids.push(id);
    }

    ids
}

/// The horizontal padding inside one bar module, from the bar's `spacing`.
pub fn module_padding(spacing: i32) -> i32 {
    (spacing / 2).clamp(2, 12)
}

/// The gap between an icon and its label inside one module.
pub fn module_inner_spacing(spacing: i32) -> i32 {
    (spacing * 2 / 3).max(2)
}

/// A complete, restrained skin for a host that has no stylesheet of its own.
///
/// It paints the palette the configuration chose, the module rhythm and the
/// taskbar states.  A shell with its own theme replaces this through
/// [`crate::surface::BarHost::css`]; a standalone host uses it as-is.
pub fn base_css(widget_id: &str, bar: &BarSettings) -> String {
    let root = format!("window#{widget_id} .balkr");
    let mut output = String::new();
    let pad = module_padding(bar.spacing);

    let _ = writeln!(output, "{root} {{");

    if let Some(background) = bar.background.as_deref().filter(|value| !value.is_empty()) {
        let _ = writeln!(output, "  background-color: {background};");
    }

    if let Some(foreground) = bar.foreground.as_deref().filter(|value| !value.is_empty()) {
        let _ = writeln!(output, "  color: {foreground};");
    }

    if let Some(font) = bar.font.as_deref().filter(|value| !value.is_empty()) {
        let _ = writeln!(output, "  font-family: \"{font}\";");
    }

    if let Some(size) = bar.font_size.as_deref().filter(|value| !value.is_empty()) {
        let _ = writeln!(output, "  font-size: {size};");
    }

    if let Some(border) = bar
        .border_color
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        let _ = writeln!(output, "  border: 1px solid {border};");
    }

    let _ = writeln!(output, "  border-radius: {}px;", bar.radius);
    let _ = writeln!(output, "  padding: 0 {}px;", bar.padding.max(0));
    let _ = writeln!(output, "}}");
    let _ = writeln!(
        output,
        "window#{widget_id} .whelk-module {{\n  padding: 0 {pad}px;\n  border-radius: 6px;\n}}"
    );
    let _ = writeln!(
        output,
        "window#{widget_id} .whelk-task {{\n  min-height: 22px;\n  min-width: 72px;\n  padding: 0 8px;\n  border-radius: 3px;\n  border: 1px solid transparent;\n}}"
    );
    let _ = writeln!(
        output,
        "window#{widget_id} .whelk-task.active {{\n  font-weight: 600;\n  border-color: alpha(currentColor, 0.35);\n  background-color: alpha(currentColor, 0.16);\n}}"
    );
    let _ = writeln!(
        output,
        "window#{widget_id} .whelk-task.untitled {{\n  font-style: italic;\n  opacity: 0.8;\n}}"
    );
    let _ = writeln!(
        output,
        "window#{widget_id} .whelk-task-workspace {{\n  opacity: 0.55;\n  padding: 0 4px;\n}}"
    );

    if let Some(accent) = bar.accent.as_deref().filter(|value| !value.is_empty()) {
        let _ = writeln!(
            output,
            "window#{widget_id} .whelk-workspace.active {{\n  color: {accent};\n}}"
        );
    }

    output
}
