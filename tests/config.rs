// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The bar's own Scheme configuration, read without a shell and without a
//! display: the constructors, the engine types, and the errors a broken file
//! produces.

use std::path::Path;

use balkr::settings::Settings;

fn write(directory: &Path, body: &str) -> std::path::PathBuf {
    let path = directory.join("settings.scm");

    std::fs::write(&path, body).expect("write the settings file");

    path
}

fn main() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let guile = Settings::open().expect("Guile starts");

    // A complete configuration: two bars, modules in both halves, an option,
    // a material and a monitor rule.
    let config = write(
        directory.path(),
        r#"
(use-modules (balkr config))
(balkr!
 #:bars
 (list (bar #:name 'main
            #:edge 'top
            #:height 36
            #:background "rgba(20, 22, 28, 0.9)"
            #:radius 12
            #:left (list (clock #:format "%H:%M")
                         (battery #:format "{percent}%" #:keep? #t))
            #:right (list (wifi) (tray #:max-items 3)))
       (bar #:name 'side
            #:edge 'left
            #:monitor "DP-1")))
"#,
    );
    let document = guile.read(&config).expect("the configuration is read");

    assert_eq!(document.bars.len(), 2);

    let main = &document.bars[0].settings;

    assert_eq!(main.name, "main");
    assert_eq!(main.height, 36);
    assert_eq!(main.radius, 12);
    assert_eq!(main.background.as_deref(), Some("rgba(20, 22, 28, 0.9)"));
    assert_eq!(main.left.len(), 2);
    assert_eq!(main.left[0].kind, "clock");
    assert_eq!(main.left[0].text("format").as_deref(), Some("%H:%M"));
    assert_eq!(main.left[1].kind, "battery");
    assert_eq!(main.left[1].boolean("keep?"), Some(true));
    assert_eq!(main.right.len(), 2);
    assert_eq!(main.right[0].kind, "wifi");
    assert_eq!(main.right[1].integer("max-items"), Some(3));

    let night = write(
        directory.path(),
        r#"
(use-modules (balkr config))
(balkr!
 #:bars
 (list (bar #:name 'night
            #:right (list (mpris #:open-command "orpheus")
                          (night-light)
                          (kveld)))))
"#,
    );
    let night_doc = guile.read(&night).expect("night-light config is read");
    let night_bar = &night_doc.bars[0].settings;

    assert_eq!(night_bar.right.len(), 3);
    assert_eq!(night_bar.right[0].kind, "mpris");
    assert_eq!(night_bar.right[1].kind, "night-light");
    assert_eq!(night_bar.right[2].kind, "kveld");

    let side = &document.bars[1].settings;

    assert_eq!(side.name, "side");
    assert!(side.is_vertical());
    assert_eq!(side.monitor, "DP-1");
    // A bar nobody configured the material of keeps the engine's defaults.
    assert_eq!(side.height, 32);

    // The CSS ids are unique and name each bar.
    assert_eq!(document.bars[0].widget_id, "balkr-main");
    assert_eq!(document.bars[1].widget_id, "balkr-side");
    assert!(document.bars[0].host_css.contains("balkr-main"));

    // A file that raises is an error, not a panic.
    let broken = write(
        directory.path(),
        "(use-modules (balkr config)) (balkr! #:bars (list (bar #:height)",
    );

    assert!(guile.read(&broken).is_err());

    // A file that names a field the language does not know still loads; the
    // engine ignores the key rather than refusing the bar.
    let extended = write(
        directory.path(),
        "(use-modules (balkr config)) (balkr! #:bars (list (bar #:name 'x #:future-field 1)))",
    );

    assert_eq!(
        guile
            .read(&extended)
            .expect("an unknown keyword is ignored")
            .bars[0]
            .settings
            .name,
        "x"
    );

    // A missing file is an error the caller can report; the program decides to
    // draw its default clock instead.
    assert!(guile.read(&directory.path().join("absent.scm")).is_err());

    // Every constructor the language offers must have a factory, or a user can
    // write a bar that draws nothing.  `calendar` and `scheme` used to be in
    // this list without one; a new kind has to land in both places.
    let language = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("scheme/balkr/config.scm"),
    )
    .expect("the settings language is readable");
    let mut checked = 0;

    for line in language.lines() {
        let Some(rest) = line.trim().strip_prefix("(define-kind ") else {
            continue;
        };
        let Some((name, tail)) = rest.split_once(' ') else {
            continue;
        };
        let kind = tail.trim().trim_end_matches(')');
        let kind = kind.trim_matches('"');

        assert!(
            balkr::modules::supports(kind),
            "the language offers ({name} ...) for kind \"{kind}\", which the factory does not build"
        );

        checked += 1;
    }

    assert!(checked >= 19, "only {checked} constructors were checked");
    eprintln!("balkr config: {checked} constructors match the factory");

    println!("balkr config: ok");
}
