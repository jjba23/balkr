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

/// The paper a bar without `#:background` uses when `#:opacity` asks for
/// translucency.  At full opacity the theme still paints the bar, so a default
/// configuration is not silently given a different colour.
pub const DEFAULT_PAPER: &str = "rgba(28, 28, 30, 0.96)";

/// The type a bar without `#:font` draws its readings in.
///
/// A bar is a HUD, not a window: it should read the same on a machine whose
/// GTK theme picked a serif as on one whose theme picked SF's cousin.  The
/// stack starts at the two faces the bar is drawn for and falls through the
/// desktop's own, so a session with none of them still gets a sans-serif at
/// the same size.  `#:font` replaces it whole.
pub const DEFAULT_FONT: &str =
    "Inter, \"SF Pro Text\", \"SF Pro\", Cantarell, \"Noto Sans\", \"DejaVu Sans\", sans-serif";

/// The size that stack is drawn at: the menu bar's own, so a reading and a
/// glyph at 16 px sit on one line instead of the text towering over the mark.
pub const DEFAULT_FONT_SIZE: &str = "13px";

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

    format_rgba(rgba.with_alpha(rgba.alpha().max(floor)))
}

/// `color` with its alpha multiplied by `opacity`.  The bar's `opacity` is a
/// material knob for its paper, not a global fade: readings and icons keep
/// their full contrast, which is what makes a translucent bar readable.
pub fn with_opacity(color: &str, opacity: f64) -> String {
    let factor = opacity.clamp(0.0, 1.0);
    let Ok(rgba) = RGBA::parse(color) else {
        return color.to_owned();
    };

    if rgba.alpha() <= 0.0 || factor >= 0.9995 {
        return color.to_owned();
    }

    format_rgba(rgba.with_alpha(rgba.alpha() * factor as f32))
}

fn format_rgba(rgba: RGBA) -> String {
    let red = (rgba.red() * 255.0).round() as u8;
    let green = (rgba.green() * 255.0).round() as u8;
    let blue = (rgba.blue() * 255.0).round() as u8;

    if rgba.alpha() >= 0.9995 {
        format!("rgb({red}, {green}, {blue})")
    } else {
        format!("rgba({red}, {green}, {blue}, {:.3})", rgba.alpha())
    }
}

/// The ink a surface should use on `background`: white or near-black,
/// whichever a reader can see.  A surface the bar draws itself cannot lean on
/// the GTK theme's foreground, which answers for the theme's paper, not this
/// one.
pub fn ink_on(background: &str) -> String {
    let Ok(color) = RGBA::parse(background) else {
        return "#ffffff".to_owned();
    };
    let luminance = 0.2126 * color.red() + 0.7152 * color.green() + 0.0722 * color.blue();

    if luminance > 0.55 {
        "#1c1c1e".to_owned()
    } else {
        "#ffffff".to_owned()
    }
}

/// The ink and paper for a surface the bar draws itself: the configuration's
/// own foreground and background (the background opaque enough to read), with
/// the ink chosen from the paper when no foreground was named.
pub fn surface_palette(bar: &BarSettings) -> (String, String) {
    let background = solid(bar.background.as_deref()).unwrap_or_else(|| DEFAULT_PAPER.to_owned());
    let foreground = bar
        .foreground
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| ink_on(&background));

    (foreground, background)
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
/// Four pixels is the floor: below it a hover pill crowds its own content and
/// the readings read as one long word.
pub fn module_padding(spacing: i32) -> i32 {
    (spacing * 2 / 3).clamp(4, 12)
}

/// The gap between an icon and its label inside one module.  It stays smaller
/// than [`module_padding`]'s outside gap, so a mark belongs to its own reading
/// rather than to the one beside it.
pub fn module_inner_spacing(spacing: i32) -> i32 {
    (spacing * 2 / 3).clamp(3, 8)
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

    // A configured paper is always painted.  With no configured paper, a
    // request for translucency needs something to make translucent, so the
    // engine's own dark paper is used; at full opacity the theme keeps the bar.
    let background = bar
        .background
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| (bar.opacity < 0.9995).then(|| DEFAULT_PAPER.to_owned()));

    if let Some(background) = background {
        let background = with_opacity(&background, bar.opacity);

        let _ = writeln!(output, "  background-color: {background};");
    }

    if let Some(foreground) = bar.foreground.as_deref().filter(|value| !value.is_empty()) {
        let _ = writeln!(output, "  color: {foreground};");
    }

    match bar.font.as_deref().filter(|value| !value.is_empty()) {
        Some(font) => {
            let _ = writeln!(output, "  font-family: \"{font}\";");
        }
        None => {
            let _ = writeln!(output, "  font-family: {DEFAULT_FONT};");
        }
    }

    let _ = writeln!(
        output,
        "  font-size: {};",
        bar.font_size
            .as_deref()
            .filter(|value| !value.is_empty())
            .unwrap_or(DEFAULT_FONT_SIZE)
    );

    if bar.border_width > 0
        && let Some(border) = bar
            .border_color
            .as_deref()
            .filter(|value| !value.is_empty())
    {
        let _ = writeln!(output, "  border: {}px solid {border};", bar.border_width);
    }

    let _ = writeln!(output, "  border-radius: {}px;", bar.radius);
    // The bar's padding is the inset along its short edge: a horizontal bar
    // breathes left and right, a bar down a side breathes top and bottom.
    let _ = writeln!(
        output,
        "  padding: {};",
        if bar.is_vertical() {
            format!("{}px 0", bar.padding.max(0))
        } else {
            format!("0 {}px", bar.padding.max(0))
        }
    );
    let _ = writeln!(output, "}}");
    let _ = writeln!(
        output,
        "window#{widget_id} .whelk-module {{\n  min-height: 22px;\n  padding: 0 {pad}px;\n  border-radius: {}px;\n}}",
        bar.module_radius
    );
    let _ = writeln!(
        output,
        "window#{widget_id} .whelk-task {{\n  min-height: 22px;\n  min-width: 72px;\n  padding: 0 8px;\n  border-radius: {}px;\n  border: 1px solid transparent;\n}}",
        bar.module_radius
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ink_follows_the_paper() {
        assert_eq!(ink_on("#ffffff"), "#1c1c1e");
        assert_eq!(ink_on("rgba(28, 28, 30, 0.96)"), "#ffffff");
        assert_eq!(ink_on("#0a84ff"), "#ffffff");
        assert_eq!(ink_on("not a colour"), "#ffffff");
    }

    #[test]
    fn a_configured_foreground_wins_over_the_paper() {
        let bar = BarSettings {
            foreground: Some("#ff0000".to_owned()),
            background: Some("#ffffff".to_owned()),
            ..BarSettings::default()
        };

        assert_eq!(
            surface_palette(&bar),
            ("#ff0000".to_owned(), "rgb(255, 255, 255)".to_owned())
        );
    }

    #[test]
    fn bar_opacity_multiplies_the_paper_alpha() {
        let bar = BarSettings {
            background: Some("rgba(20, 22, 28, 0.8)".to_owned()),
            opacity: 0.5,
            ..BarSettings::default()
        };
        let css = base_css("balkr-main", &bar);

        assert!(css.contains("background-color: rgba(20, 22, 28, 0.400);"));
        assert!(css.contains("border-radius: 0px;"));
        assert!(css.contains("border-radius: 6px;"));
    }

    #[test]
    fn a_bar_without_a_font_gets_the_menu_bar_stack() {
        let css = base_css("balkr-main", &BarSettings::default());

        assert!(css.contains(DEFAULT_FONT), "the default stack is missing");
        assert!(css.contains("font-size: 13px;"));
    }

    #[test]
    fn a_configured_font_wins_over_the_stack() {
        let bar = BarSettings {
            font: Some("Iosevka".to_owned()),
            font_size: Some("11px".to_owned()),
            ..BarSettings::default()
        };
        let css = base_css("balkr-main", &bar);

        assert!(css.contains("font-family: \"Iosevka\";"));
        assert!(css.contains("font-size: 11px;"));
        assert!(!css.contains(DEFAULT_FONT));
    }

    #[test]
    fn a_mark_stays_closer_to_its_own_label_than_to_the_next_reading() {
        for spacing in 0..=16 {
            let outside = 2 * module_padding(spacing) + spacing;

            assert!(
                module_padding(spacing) >= 4,
                "a pill has no room at {spacing}"
            );
            assert!(
                outside > module_inner_spacing(spacing),
                "a reading crowds its neighbour at {spacing}"
            );
        }

        assert_eq!(module_padding(6), 4);
        assert_eq!(module_inner_spacing(6), 4);
    }

    #[test]
    fn opacity_works_without_an_explicit_background() {
        let bar = BarSettings {
            opacity: 0.5,
            ..BarSettings::default()
        };
        let css = base_css("balkr-main", &bar);

        assert!(css.contains("background-color: rgba(28, 28, 30, 0.480);"));
    }

    #[test]
    fn a_transparent_default_theme_is_left_alone_at_full_opacity() {
        let css = base_css("balkr-main", &BarSettings::default());
        let root = css.split('}').next().unwrap_or_default();

        assert!(!root.contains("background-color:"));
    }

    #[test]
    fn rounding_and_border_width_are_configurable() {
        let bar = BarSettings {
            radius: 18,
            module_radius: 10,
            menu_radius: 20,
            border_color: Some("#123456".to_owned()),
            border_width: 3,
            ..BarSettings::default()
        };
        let css = base_css("balkr-main", &bar);

        assert!(css.contains("border: 3px solid #123456;"));
        assert!(css.contains("border-radius: 18px;"));
        assert!(css.contains("border-radius: 10px;"));
    }

    #[test]
    fn a_surface_without_colours_gets_dark_paper_and_white_ink() {
        let (foreground, background) = surface_palette(&BarSettings::default());

        assert_eq!(foreground, "#ffffff");
        assert!(background.starts_with("rgba(28, 28, 30"));
    }
}
