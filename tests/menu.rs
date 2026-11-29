// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The global-menu corpus that ships with this program, read without a display:
//! `(balkr menu)` must load, both corpora must be non-empty, and the entries the
//! README promises must be there.

use balkr::settings::Settings;

fn main() {
    let settings = Settings::open().expect("Guile starts");
    let sources = settings
        .menu_sources()
        .expect("the shipped menu corpus loads");

    assert!(
        !sources.dictionary.is_empty(),
        "the curated dictionary is empty: (balkr menudict) did not load"
    );
    assert!(
        !sources.orbit.is_empty(),
        "the Orbit corpus is empty: (balkr orbit) did not load"
    );

    // A known application from each corpus, found by the id a compositor would
    // report rather than by its position in the file.
    let firefox = sources
        .dictionary_for("org.mozilla.firefox")
        .expect("Firefox is in the dictionary");
    let akregator = sources
        .orbit_for("org.kde.akregator")
        .expect("Akregator is in the Orbit corpus");

    assert_eq!(firefox.name, "Firefox");
    assert!(
        !firefox.menus.is_empty(),
        "Firefox has no menus: the dictionary parsed but its menus did not"
    );
    assert_eq!(akregator.name, "Akregator");
    assert!(
        !akregator.menus.is_empty(),
        "Akregator has no menus: the Orbit corpus parsed but its menus did not"
    );

    println!(
        "balkr menu: {} dictionary app(s), {} Orbit app(s)",
        sources.dictionary.len(),
        sources.orbit.len()
    );
}
