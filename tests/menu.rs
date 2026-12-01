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

    // The wider desktop entries added for browser and tool coverage.  A typo
    // in one application's form drops that application, so each is looked up
    // by an id a compositor would actually report, and every chord it claims
    // must parse into a sequence the bar can actually type.
    for (id, name) in [
        ("brave-browser", "Brave"),
        ("com.vivaldi.Vivaldi", "Vivaldi"),
        ("com.microsoft.Edge", "Microsoft Edge"),
        ("org.torproject.torbrowser-launcher", "Tor Browser"),
        ("com.opera.Opera", "Opera"),
        ("com.obsproject.Studio", "OBS Studio"),
        ("org.qbittorrent.qBittorrent", "qBittorrent"),
    ] {
        let app = sources
            .dictionary_for(id)
            .unwrap_or_else(|| panic!("{name} is missing from the dictionary"));

        assert_eq!(app.name, name);
        assert!(!app.menus.is_empty(), "{name} parsed without menus");

        for menu in &app.menus {
            assert!(
                !menu.items.is_empty(),
                "{name} has an empty {} menu",
                menu.label
            );

            for item in &menu.items {
                assert!(
                    item.sequence.is_some(),
                    "{name}: {} > {} has a chord the bar cannot type: {}",
                    menu.label,
                    item.label,
                    item.accel
                );
            }
        }
    }

    // The entries removed because their chords could not be documented must
    // not silently come back as part of another application.
    for id in [
        "com.valvesoftware.Steam",
        "fr.handbrake.ghb",
        "org.gnome.gparted",
        "org.gnome.Software",
    ] {
        assert!(
            sources.dictionary_for(id).is_none(),
            "{id} has no verified menu and should not be in the dictionary"
        );
    }

    println!(
        "balkr menu: {} dictionary app(s), {} Orbit app(s)",
        sources.dictionary.len(),
        sources.orbit.len()
    );
}
