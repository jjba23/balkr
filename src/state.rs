// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The little state the program keeps for itself.
//!
//! The overflow shelf's open state is not part of a bar's settings: it changes
//! when somebody clicks the shelf, and rebuilding a bar must not snap it shut.
//! It is therefore held in memory for the lifetime of the process, and written
//! to `$XDG_STATE_HOME/balkr/state.scm` so the next run opens the shelf the way
//! the last one left it.  Nothing else is asked to remember it.
//!
//! The file is a one-line Scheme alist, written by this program and read by
//! this program:
//!
//! ```scheme
//! ;; balkr -- the state the program keeps for itself
//! ((bar-overflow-expanded? . #t))
//! ```
//!
//! A file that is missing, unreadable or says something else is simply no
//! remembered state; it is never an error.
//!
//! # Which bar?
//!
//! The old shell preference was one program-wide key, so the file keeps one
//! value.  Every configured overflow row starts from its own
//! `#:overflow-expanded?` and is then overridden by a remembered value, which
//! matches what the preference did: the last click won, whichever bar it was.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};

/// The key the state file uses.
pub const OVERFLOW_KEY: &str = "bar-overflow-expanded?";

/// The overflow shelf's state: in memory, and mirrored to one file.
#[derive(Debug)]
pub struct State {
    path: PathBuf,
    expanded: Cell<Option<bool>>,
}

impl State {
    /// The state of this user's session.
    pub fn load() -> Self {
        Self::at(state_path())
    }

    /// The state kept at `path`, read if it is there.  Exposed so a test can
    /// use its own temporary file.
    pub fn at(path: PathBuf) -> Self {
        let expanded = read_expanded(&path);

        Self {
            path,
            expanded: Cell::new(expanded),
        }
    }

    /// Whether the shelf was last left open, or `None` when nothing has been
    /// remembered.  `None` means the bar's own configuration decides.
    pub fn expanded(&self) -> Option<bool> {
        self.expanded.get()
    }

    /// Remember `expanded`, in memory and on disk.  A file that cannot be
    /// written is reported once and otherwise ignored: the click already did
    /// what it could.
    pub fn set(&self, expanded: bool) {
        self.expanded.set(Some(expanded));

        if let Err(error) = write_expanded(&self.path, expanded) {
            eprintln!(
                "balkr: could not write {}: {error}; the shelf's state is kept until this program exits",
                self.path.display()
            );
        }
    }
}

/// `$XDG_STATE_HOME`, or `~/.local/state` when it is unset.
pub fn state_directory() -> PathBuf {
    if let Some(directory) = std::env::var_os("XDG_STATE_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(directory);
    }

    if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(home).join(".local/state");
    }

    PathBuf::from(".")
}

/// The file this program writes its own state to.
pub fn state_path() -> PathBuf {
    state_directory().join("balkr/state.scm")
}

fn read_expanded(path: &Path) -> Option<bool> {
    let text = fs::read_to_string(path).ok()?;
    let start = text.find(OVERFLOW_KEY)?;
    let rest = text[start + OVERFLOW_KEY.len()..].trim_start();
    let rest = rest.strip_prefix('.')?.trim_start();

    if rest.starts_with("#t") {
        Some(true)
    } else if rest.starts_with("#f") {
        Some(false)
    } else {
        None
    }
}

fn write_expanded(path: &Path, expanded: bool) -> std::io::Result<()> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }

    let value = if expanded { "#t" } else { "#f" };

    fs::write(
        path,
        format!(
            ";; balkr -- the state the program keeps for itself\n(({OVERFLOW_KEY} . {value}))\n"
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_is_no_remembered_state() {
        let directory = tempfile::tempdir().expect("temp dir");
        let state = State::at(directory.path().join("balkr/state.scm"));

        assert_eq!(state.expanded(), None);
    }

    #[test]
    fn the_shelf_state_round_trips_through_the_file() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("balkr/state.scm");
        let state = State::at(path.clone());

        state.set(true);
        assert_eq!(state.expanded(), Some(true));
        assert_eq!(State::at(path.clone()).expanded(), Some(true));

        state.set(false);
        assert_eq!(State::at(path).expanded(), Some(false));
    }

    #[test]
    fn an_unrelated_or_unreadable_file_is_ignored() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("state.scm");

        fs::write(&path, "((something-else . 3))\n").expect("write");
        assert_eq!(State::at(path.clone()).expanded(), None);

        fs::write(&path, "not scheme at all").expect("write");
        assert_eq!(State::at(path).expanded(), None);
    }

    #[test]
    fn the_path_is_under_the_state_directory() {
        let path = state_path();

        assert!(path.ends_with("balkr/state.scm"), "{}", path.display());
    }
}
