// whelk -- a Wayland shell written in Rust, GTK4 and GNU Guile Scheme
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

use balkr::bar::{BarSettings, Edge, Layer, Reading, SchemeValue, When, fit_reserve, fold_visible};

fn alist(entries: Vec<(&str, SchemeValue)>) -> Vec<(String, SchemeValue)> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

fn module(kind: &str, options: Vec<(&str, SchemeValue)>) -> SchemeValue {
    SchemeValue::Alist(alist(vec![
        ("kind", SchemeValue::Symbol(kind.to_owned())),
        ("options", SchemeValue::Alist(alist(options))),
    ]))
}

#[test]
fn defaults_match_the_c_bar_config() {
    let bar = BarSettings::default();

    assert_eq!(bar.name, "main");
    assert_eq!(bar.edge, Edge::Top);
    assert_eq!(bar.layer, Layer::Top);
    assert_eq!(bar.monitor, "all");
    assert!(bar.monitors.is_empty());
    assert_eq!(bar.when, When::Always);
    assert_eq!(bar.height, 32);
    assert_eq!(bar.spacing, 6);
    assert_eq!(bar.padding, 12);
    assert_eq!(bar.radius, 0);
    assert_eq!(bar.module_radius, 6);
    assert_eq!(bar.menu_radius, 12);
    assert_eq!(bar.border_width, 1);
    assert_eq!(bar.opacity, 1.0);
    assert!(bar.exclusive);
    // A bar that hides itself is opt-in: the shipped bar keeps its space.
    assert!(!bar.auto_hide);
    assert_eq!(bar.auto_hide_delay_ms, 900);
    assert!(!bar.keyboard);
    assert!(bar.left.is_empty());
    assert!(bar.right.is_empty());
}

#[test]
fn the_scheme_alist_becomes_a_typed_bar() {
    let values = alist(vec![
        ("name", SchemeValue::Symbol("dock".into())),
        ("theme", SchemeValue::Symbol("gloss-2007".into())),
        ("edge", SchemeValue::Symbol("bottom".into())),
        ("layer", SchemeValue::Symbol("overlay".into())),
        ("monitor", SchemeValue::Text("all".into())),
        (
            "monitors",
            SchemeValue::List(vec![SchemeValue::Text("all".into())]),
        ),
        ("when", SchemeValue::Symbol("multi".into())),
        ("height", SchemeValue::Integer(40)),
        ("margin-top", SchemeValue::Integer(1)),
        ("margin-right", SchemeValue::Integer(2)),
        ("margin-bottom", SchemeValue::Integer(3)),
        ("margin-left", SchemeValue::Integer(4)),
        ("exclusive?", SchemeValue::Bool(false)),
        ("auto-hide?", SchemeValue::Bool(true)),
        ("auto-hide-delay", SchemeValue::Integer(2500)),
        ("keyboard?", SchemeValue::Bool(true)),
        ("spacing", SchemeValue::Integer(8)),
        ("padding", SchemeValue::Integer(16)),
        ("font", SchemeValue::Text("Inter".into())),
        ("font-size", SchemeValue::Text("11pt".into())),
        ("icon-font", SchemeValue::Text("Icons".into())),
        ("foreground", SchemeValue::Text("#f4f4f6".into())),
        (
            "background",
            SchemeValue::Text("rgba(26, 26, 28, 0.82)".into()),
        ),
        ("accent", SchemeValue::Text("#3b9eff".into())),
        ("border-color", SchemeValue::Text("#000000".into())),
        ("radius", SchemeValue::Integer(14)),
        ("module-radius", SchemeValue::Integer(9)),
        ("menu-radius", SchemeValue::Integer(18)),
        ("border-width", SchemeValue::Integer(2)),
        ("opacity", SchemeValue::Number(0.5)),
        ("css", SchemeValue::Text(".custom { color: red; }".into())),
        ("launcher-width", SchemeValue::Integer(700)),
        ("launcher-height", SchemeValue::Integer(650)),
        ("launcher-icon-size", SchemeValue::Integer(32)),
        ("launcher-font-scale", SchemeValue::Integer(90)),
        ("overflow-expanded?", SchemeValue::Bool(true)),
        (
            "modules-left",
            SchemeValue::List(vec![module(
                "start",
                vec![("icon", SchemeValue::Text("\u{f303}".into()))],
            )]),
        ),
        (
            "modules-center",
            SchemeValue::List(vec![module(
                "clock",
                vec![("format", SchemeValue::Text("%H:%M".into()))],
            )]),
        ),
        (
            "modules-right",
            SchemeValue::List(vec![module(
                "cpu",
                vec![("interval", SchemeValue::Integer(2))],
            )]),
        ),
        ("overflow", SchemeValue::List(vec![module("tray", vec![])])),
    ]);

    let bar = BarSettings::from_alist(&values);

    assert_eq!(bar.name, "dock");
    assert_eq!(bar.theme.as_deref(), Some("gloss-2007"));
    assert_eq!(bar.edge, Edge::Bottom);
    assert_eq!(bar.layer, Layer::Overlay);
    assert_eq!(bar.monitor, "all");
    assert!(bar.monitors.is_empty());
    assert_eq!(bar.when, When::Multi);
    assert_eq!(bar.height, 40);
    assert_eq!(bar.margin_top, 1);
    assert_eq!(bar.margin_right, 2);
    assert_eq!(bar.margin_bottom, 3);
    assert_eq!(bar.margin_left, 4);
    assert!(!bar.exclusive);
    assert!(bar.auto_hide);
    assert_eq!(bar.auto_hide_delay_ms, 2500);
    assert!(bar.keyboard);
    assert_eq!(bar.spacing, 8);
    assert_eq!(bar.padding, 16);
    assert_eq!(bar.font.as_deref(), Some("Inter"));
    assert_eq!(bar.font_size.as_deref(), Some("11pt"));
    assert_eq!(bar.icon_font.as_deref(), Some("Icons"));
    assert_eq!(bar.radius, 14);
    assert_eq!(bar.module_radius, 9);
    assert_eq!(bar.menu_radius, 18);
    assert_eq!(bar.border_width, 2);
    assert_eq!(bar.opacity, 0.5);
    assert!(bar.overflow_expanded);
    assert_eq!(bar.left[0].kind, "start");
    assert_eq!(bar.left[0].text("icon").as_deref(), Some("\u{f303}"));
    assert_eq!(bar.center[0].kind, "clock");
    assert_eq!(bar.clock_format().as_deref(), Some("%H:%M"));
    assert_eq!(bar.right[0].integer("interval"), Some(2));
    assert_eq!(bar.overflow[0].kind, "tray");
    assert!(!bar.native_network);
    assert!(!bar.native_bluetooth);
}

#[test]
fn a_visible_native_reading_suppresses_the_matching_tray_applet() {
    let values = alist(vec![
        (
            "modules-left",
            SchemeValue::List(vec![module(
                "wifi",
                vec![("hidden?", SchemeValue::Bool(false))],
            )]),
        ),
        (
            "modules-right",
            SchemeValue::List(vec![
                module("bluetooth", vec![("hidden?", SchemeValue::Bool(true))]),
                module("tray", vec![]),
            ]),
        ),
    ]);

    let bar = BarSettings::from_alist(&values);

    assert!(bar.native_network);
    assert!(!bar.native_bluetooth);

    let hidden = alist(vec![(
        "modules-left",
        SchemeValue::List(vec![module(
            "wifi",
            vec![("hidden?", SchemeValue::Bool(true))],
        )]),
    )]);

    assert!(!BarSettings::from_alist(&hidden).native_network);
}

#[test]
fn an_explicit_monitor_list_wins_and_all_clears_it() {
    let values = alist(vec![
        ("monitor", SchemeValue::Text("DP-1".into())),
        (
            "monitors",
            SchemeValue::List(vec![
                SchemeValue::Text("DP-1".into()),
                SchemeValue::Text("HDMI-A-1".into()),
            ]),
        ),
    ]);

    let bar = BarSettings::from_alist(&values);

    assert_eq!(bar.monitor, "DP-1");
    assert_eq!(bar.monitors, vec!["DP-1", "HDMI-A-1"]);

    let values = alist(vec![
        ("monitor", SchemeValue::Text("DP-1".into())),
        (
            "monitors",
            SchemeValue::List(vec![
                SchemeValue::Text("HDMI-A-1".into()),
                SchemeValue::Text("all".into()),
            ]),
        ),
    ]);

    let bar = BarSettings::from_alist(&values);

    assert_eq!(bar.monitor, "all");
    assert!(bar.monitors.is_empty());
}

#[test]
fn unknown_names_fall_back_like_the_c_bridge() {
    let values = alist(vec![
        ("edge", SchemeValue::Symbol("diagonal".into())),
        ("layer", SchemeValue::Symbol("somewhere".into())),
        ("when", SchemeValue::Symbol("sometimes".into())),
        ("name", SchemeValue::Text(String::new())),
    ]);

    let bar = BarSettings::from_alist(&values);

    assert_eq!(bar.name, "main");
    assert_eq!(bar.edge, Edge::Top);
    assert_eq!(bar.layer, Layer::Top);
    assert_eq!(bar.when, When::Always);
}

#[test]
fn empty_modules_and_empty_options_are_omitted() {
    let values = alist(vec![(
        "modules-right",
        SchemeValue::List(vec![
            SchemeValue::Alist(alist(vec![
                ("kind", SchemeValue::Symbol(String::new())),
                ("options", SchemeValue::Alist(alist(vec![]))),
            ])),
            module(
                "clock",
                vec![
                    ("format", SchemeValue::Text("%H".into())),
                    ("empty", SchemeValue::Text(String::new())),
                ],
            ),
        ]),
    )]);

    let bar = BarSettings::from_alist(&values);

    assert_eq!(bar.right.len(), 1);
    assert_eq!(bar.right[0].kind, "clock");
    assert_eq!(bar.right[0].text("empty"), None);
}

#[test]
fn a_fold_reserve_follows_the_measured_overhang_and_releases_it() {
    // The first wide measurement reserves its overhang.
    assert_eq!(fit_reserve(0, 80, 500, 0), (80, 500));
    // A very wide row is capped rather than folding the whole bar away.
    assert_eq!(fit_reserve(0, 400, 500, 0), (96, 500));
    // A small percentage-label change does not release the reserve.
    assert_eq!(fit_reserve(96, 0, 480, 500), (96, 500));
    // A media title or custom label going away does.
    assert_eq!(fit_reserve(96, 0, 470, 500), (0, 470));
}

#[test]
fn trailing_readings_fold_when_the_right_row_runs_out_of_room() {
    // Without priorities the row folds exactly as the C bar did: from the
    // right, keeping the readings the configuration wrote first.
    let readings = |widths: &[i32]| -> Vec<Reading> {
        widths
            .iter()
            .map(|width| Reading {
                width: *width,
                priority: 0,
            })
            .collect()
    };

    assert!(fold_visible(&[], 200, 6).is_empty());
    // 50 + reserve(34+6) fits; the second 50 no longer does.
    assert_eq!(fold_visible(&readings(&[50, 50, 50]), 120, 6), vec![0]);
    // Everything fits when nothing has to be kept for the button.
    assert_eq!(fold_visible(&readings(&[30, 30]), 100, 6), vec![0, 1]);
    // A row too narrow for anything still keeps one reading.
    assert_eq!(fold_visible(&readings(&[80, 80]), 10, 6), vec![0]);
    // Hidden readings measure zero, like the C widget_width().
    assert_eq!(fold_visible(&readings(&[0, 0, 0]), 100, 6), vec![0, 1, 2]);
    // Spacing is charged between kept readings; 110 would fit all three
    // exactly, so the narrower row is the one that folds.
    assert_eq!(
        fold_visible(&readings(&[30, 30, 30]), 110, 10),
        vec![0, 1, 2]
    );
    assert_eq!(fold_visible(&readings(&[30, 30, 30]), 100, 10), vec![0]);
}

#[test]
fn priorities_decide_which_reading_folds_first() {
    let reading = |width: i32, priority: i32| Reading { width, priority };

    // The clock is last in the row and first in priority: it stays, and the
    // load average beside it folds.
    let row = [reading(40, 10), reading(40, 100), reading(40, 0)];

    assert_eq!(fold_visible(&row, 120, 6), vec![1]);

    // A `#:keep?` reading outranks a merely high-priority one.
    let row = [reading(40, 100), reading(40, balkr::bar::KEEP_PRIORITY)];

    assert_eq!(fold_visible(&row, 60, 6), vec![1]);

    // Equal claims keep the row's order: the leftmost of two equals wins.
    let row = [reading(60, 0), reading(60, 0)];

    assert_eq!(fold_visible(&row, 110, 6), vec![0]);

    // The two loudest stay, and the answer is in row order whatever order the
    // claims were taken in.
    let row = [reading(40, 5), reading(40, 9), reading(40, 7)];

    assert_eq!(fold_visible(&row, 130, 6), vec![1, 2]);
}

#[test]
fn a_module_says_how_much_it_wants_to_stay() {
    let keep = BarSettings::from_alist(&alist(vec![(
        "modules-right",
        SchemeValue::List(vec![module(
            "clock",
            vec![("keep?", SchemeValue::Bool(true))],
        )]),
    )]));
    let tuned = BarSettings::from_alist(&alist(vec![(
        "modules-right",
        SchemeValue::List(vec![module(
            "cpu",
            vec![("priority", SchemeValue::Integer(25))],
        )]),
    )]));
    let silent = BarSettings::from_alist(&alist(vec![(
        "modules-right",
        SchemeValue::List(vec![module("cpu", vec![])]),
    )]));

    assert_eq!(
        balkr::bar::module_priority(&keep.right[0]),
        balkr::bar::KEEP_PRIORITY
    );
    assert_eq!(balkr::bar::module_priority(&tuned.right[0]), 25);
    assert_eq!(
        balkr::bar::module_priority(&silent.right[0]),
        balkr::bar::DEFAULT_PRIORITY
    );
}
