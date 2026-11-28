// whelk-bar -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The two XDG desktop-entry helpers the menu fallback needs.
//!
//! The launcher owns the full desktop-entry catalogue.  A bar must still be
//! able to find the focused application's `.desktop` file when it is used
//! without the launcher, so the lookup paths and GKeyFile unescaping live here
//! as a small, dependency-free copy.

use std::path::{Path, PathBuf};

/// The XDG application directories, in the order a desktop id is looked up.
/// The user directory wins over every system directory.
pub fn desktop_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    let user = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".local/share"));
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());

    let mut directories = vec![user];

    directories.extend(
        system
            .split(':')
            .filter(|part| !part.is_empty())
            .map(PathBuf::from),
    );

    for directory in well_known_data_dirs(&home) {
        if !directories.iter().any(|named| named == &directory) {
            directories.push(directory);
        }
    }

    directories
        .into_iter()
        .map(|directory| directory.join("applications"))
        .collect()
}

fn well_known_data_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".guix-profile/share"),
        home.join(".nix-profile/share"),
        PathBuf::from("/run/current-system/sw/share"),
        PathBuf::from("/nix/var/nix/profiles/default/share"),
        home.join(".local/share/flatpak/exports/share"),
        PathBuf::from("/var/lib/flatpak/exports/share"),
        PathBuf::from("/var/lib/snapd/desktop"),
    ]
}

/// Unescape the escapes a GKeyFile knows in a desktop-entry string.  A desktop
/// file is not a shell script: only the documented escapes are interpreted.
pub fn desktop_unescape(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut characters = value.chars();

    while let Some(character) = characters.next() {
        if character != '\\' {
            output.push(character);
            continue;
        }

        match characters.next() {
            Some('n') => output.push('\n'),
            Some('t') => output.push('\t'),
            Some('r') => output.push('\r'),
            Some('s') => output.push(' '),
            Some('\\') => output.push('\\'),
            Some(';') => output.push(';'),
            Some(other) => output.push(other),
            None => output.push('\\'),
        }
    }

    output
}
