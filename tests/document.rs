// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! `bar.json` as the shell writes it: the version rule, the wire names of a
//! bar's fields, the types an option keeps, and the two keys that belong to the
//! host rather than to the bar engine.  The fixture below is the shape
//! `docs/ipc.org` specifies in WheLK, so a change on either side shows up here.

use std::fs;

use balkr::bar::{Edge, Layer, SchemeValue, When};
use balkr::document::{self, VERSION};

/// One bar, spelled the way the shell's writer spells it.
fn snapshot(bars: &str) -> String {
    format!(
        r#"{{
  "version": 1, "generation": 4, "whelk": "0.59.0", "config": "settings.scm",
  "bars": [{bars}]
}}"#
    )
}

const MAIN: &str = r##"{
    "name": "main", "widget_id": "whelk-main",
    "host_css": "window#whelk-main .balkr { color: #f4f4f6; }",
    "theme": null,
    "edge": "bottom", "layer": "overlay", "monitor": "DP-1", "monitors": ["DP-1"],
    "when": "multi",
    "native_network": true, "native_bluetooth": false,
    "height": 40,
    "margin_top": 1, "margin_right": 2, "margin_bottom": 3, "margin_left": 4,
    "exclusive": false, "auto_hide": true, "keyboard": true,
    "auto_hide_delay_ms": 2500,
    "spacing": 8, "padding": 16,
    "font": "Inter", "font_size": "11pt", "icon_font": "Icons",
    "foreground": "#f4f4f6", "background": "rgba(26, 26, 28, 0.82)",
    "accent": "#3b9eff", "border_color": "#000000",
    "radius": 14, "opacity": 0.5, "blur": 70,
    "shine": 1.0, "reflection": 0.25, "flare": 0.5,
    "css": ".custom { color: red; }",
    "left": [{"kind": "start", "options": {"icon": "\uf303"}}],
    "center": [{"kind": "clock", "options": {"format": "%H:%M"}}],
    "right": [{"kind": "cpu", "options": {"interval": 2}}],
    "overflow": [{"kind": "tray", "options": {}}],
    "overflow_expanded": true,
    "something_new": {"this": "build does not know it"}
}"##;

#[test]
fn a_bar_decodes_into_the_engine_settings_and_the_hosts_half() {
    let document = document::decode(&snapshot(MAIN)).expect("a usable snapshot");

    assert_eq!(document.generation, 4);
    assert_eq!(document.whelk, "0.59.0");
    assert_eq!(document.config, "settings.scm");
    assert_eq!(document.bars.len(), 1);

    let bar = &document.bars[0];

    assert_eq!(bar.widget_id, "whelk-main");
    assert_eq!(bar.host_css, "window#whelk-main .balkr { color: #f4f4f6; }");

    let settings = &bar.settings;

    assert_eq!(settings.name, "main");
    assert_eq!(settings.theme, None);
    assert_eq!(settings.edge, Edge::Bottom);
    assert_eq!(settings.layer, Layer::Overlay);
    assert_eq!(settings.monitor, "DP-1");
    assert_eq!(settings.monitors, vec!["DP-1"]);
    assert_eq!(settings.when, When::Multi);
    assert!(settings.native_network);
    assert!(!settings.native_bluetooth);
    assert_eq!(settings.height, 40);
    assert_eq!(settings.margin_top, 1);
    assert_eq!(settings.margin_right, 2);
    assert_eq!(settings.margin_bottom, 3);
    assert_eq!(settings.margin_left, 4);
    assert!(!settings.exclusive);
    assert!(settings.auto_hide);
    assert!(settings.keyboard);
    assert_eq!(settings.auto_hide_delay_ms, 2500);
    assert_eq!(settings.spacing, 8);
    assert_eq!(settings.padding, 16);
    assert_eq!(settings.font.as_deref(), Some("Inter"));
    assert_eq!(settings.font_size.as_deref(), Some("11pt"));
    assert_eq!(settings.icon_font.as_deref(), Some("Icons"));
    assert_eq!(settings.foreground.as_deref(), Some("#f4f4f6"));
    assert_eq!(
        settings.background.as_deref(),
        Some("rgba(26, 26, 28, 0.82)")
    );
    assert_eq!(settings.accent.as_deref(), Some("#3b9eff"));
    assert_eq!(settings.border_color.as_deref(), Some("#000000"));
    assert_eq!(settings.radius, 14);
    assert_eq!(settings.opacity, 0.5);
    // The bar engine clamps a blur to the range it can paint, exactly as it
    // does when it reads the settings file itself.
    assert_eq!(settings.blur, 64);
    assert_eq!(settings.shine, 1.0);
    assert_eq!(settings.reflection, 0.25);
    assert_eq!(settings.flare, 0.5);
    assert_eq!(settings.css.as_deref(), Some(".custom { color: red; }"));
    assert!(settings.overflow_expanded);
    assert_eq!(settings.left[0].kind, "start");
    assert_eq!(settings.left[0].text("icon").as_deref(), Some("\u{f303}"));
    assert_eq!(settings.center[0].kind, "clock");
    assert_eq!(settings.clock_format().as_deref(), Some("%H:%M"));
    assert_eq!(settings.right[0].integer("interval"), Some(2));
    assert_eq!(settings.overflow[0].kind, "tray");
}

#[test]
fn an_unknown_version_is_refused_and_named() {
    let unknown = r#"{"version": 2, "generation": 1, "whelk": "0.60.0", "config": "", "bars": []}"#;
    let error = document::decode(unknown).expect_err("a refused snapshot");

    assert!(error.contains('2'), "the version is named: {error}");
    assert!(
        error.contains(&VERSION.to_string()),
        "the version this build reads is named: {error}"
    );
}

#[test]
fn a_snapshot_without_a_version_is_refused() {
    let error = document::decode(r#"{"generation": 1, "bars": []}"#).expect_err("a refusal");

    assert!(error.contains("no version"), "an unexpected error: {error}");
}

#[test]
fn a_missing_key_takes_the_engines_default() {
    let document = document::decode(&snapshot(r#"{"name": "main"}"#)).expect("a usable snapshot");
    let settings = &document.bars[0].settings;
    let default = balkr::bar::BarSettings::default();

    assert_eq!(settings.name, "main");
    assert_eq!(settings.edge, default.edge);
    assert_eq!(settings.height, default.height);
    assert_eq!(settings.spacing, default.spacing);
    assert_eq!(settings.auto_hide_delay_ms, default.auto_hide_delay_ms);
    assert_eq!(settings.opacity, default.opacity);
    assert!(settings.left.is_empty());
    assert!(settings.right.is_empty());
    // A bar with no `widget_id` still gets a usable CSS id and no sheet.
    assert_eq!(document.bars[0].widget_id, "balkr-main");
    assert_eq!(document.bars[0].host_css, "");
}

#[test]
fn an_unknown_key_is_ignored() {
    let document = document::decode(&snapshot(
        r#"{"name": "main", "material": "glass", "left": [{"kind": "cpu", "texture": 3}]}"#,
    ))
    .expect("a usable snapshot");
    let settings = &document.bars[0].settings;

    assert_eq!(settings.name, "main");
    assert_eq!(settings.left[0].kind, "cpu");
    assert_eq!(settings.left[0].text("texture"), None);
}

#[test]
fn an_option_keeps_the_type_the_settings_file_gave_it() {
    let document = document::decode(&snapshot(
        r#"{"right": [{"kind": "custom", "options": {
            "flag": true,
            "whole": 3,
            "fraction": 0.5,
            "text": "hello",
            "list": ["a", "b"],
            "alist": {"inner": 1},
            "nothing": null
        }}]}"#,
    ))
    .expect("a usable snapshot");
    let options = &document.bars[0].settings.right[0].options;

    assert_eq!(options.get("flag"), Some(&SchemeValue::Bool(true)));
    assert_eq!(options.get("whole"), Some(&SchemeValue::Integer(3)));
    assert_eq!(options.get("fraction"), Some(&SchemeValue::Number(0.5)));
    assert_eq!(
        options.get("text"),
        Some(&SchemeValue::Text("hello".to_owned()))
    );
    assert_eq!(
        options.get("list"),
        Some(&SchemeValue::List(vec![
            SchemeValue::Text("a".to_owned()),
            SchemeValue::Text("b".to_owned()),
        ]))
    );
    assert_eq!(
        options.get("alist"),
        Some(&SchemeValue::Alist(vec![(
            "inner".to_owned(),
            SchemeValue::Integer(1)
        )]))
    );
    // A null option says nothing, and an absent one says nothing either.
    assert_eq!(options.get("nothing"), None);
}

#[test]
fn every_bar_of_a_generation_is_decoded_in_order() {
    let document = document::decode(&snapshot(
        r#"{"name": "top", "widget_id": "whelk-top", "edge": "top"},
           {"name": "dock", "widget_id": "whelk-dock", "edge": "left", "when": "single"},
           "not a bar""#,
    ))
    .expect("a usable snapshot");

    assert_eq!(document.bars.len(), 2);
    assert_eq!(document.bars[0].settings.name, "top");
    assert_eq!(document.bars[0].settings.edge, Edge::Top);
    assert_eq!(document.bars[1].widget_id, "whelk-dock");
    assert_eq!(document.bars[1].settings.edge, Edge::Left);
    assert_eq!(document.bars[1].settings.when, When::Single);
}

#[test]
fn the_stated_tray_suppression_wins_over_the_derived_one() {
    // `from_alist` derives these from the module list; the snapshot states
    // them, and the shell's verdict is the one the tray reads.
    let document = document::decode(&snapshot(
        r#"{"name": "main", "native_network": true, "native_bluetooth": true}"#,
    ))
    .expect("a usable snapshot");
    let settings = &document.bars[0].settings;

    assert!(settings.native_network);
    assert!(settings.native_bluetooth);
    assert!(settings.module("wifi").is_none());

    let document = document::decode(&snapshot(
        r#"{"name": "main", "native_network": false,
            "left": [{"kind": "wifi", "options": {}}]}"#,
    ))
    .expect("a usable snapshot");

    assert!(!document.bars[0].settings.native_network);
}

#[test]
fn a_snapshot_that_is_not_json_is_reported() {
    let error = document::decode("{\"version\": 1,").expect_err("a refusal");

    assert!(error.contains("not JSON"), "an unexpected error: {error}");
}

#[test]
fn a_snapshot_is_read_from_the_file_the_shell_wrote() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let path = directory.path().join("bar.json");

    fs::write(&path, snapshot(MAIN)).expect("the snapshot");

    let document = document::read(&path).expect("a usable snapshot");

    assert_eq!(document.bars[0].settings.name, "main");

    let missing = directory.path().join("nothing.json");
    let error = document::read(&missing).expect_err("no file, no snapshot");

    assert!(
        error.contains("could not read"),
        "an unexpected error: {error}"
    );
}
