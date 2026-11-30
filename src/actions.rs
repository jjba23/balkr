// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! What a click does when the thing it wants is another program.
//!
//! The bar used to send a `command` frame to the shell's control socket and let
//! the shell open the window.  There is no shell any more, so every verb is one
//! command line started through [`crate::command::spawn`] -- the same detached,
//! output-less path every other click on the bar uses.  One module owning the
//! table keeps the commands together instead of spelling them at each call
//! site:
//!
//! | Verb          | Program                                                     |
//! |---------------+-------------------------------------------------------------|
//! | launcher      | =hittir= (=$HITTIR_BIN= when set), with an optional =--mode= |
//! | clipboard     | =hittir --mode clipboard=                                   |
//! | network       | =nm-connection-editor=                                      |
//! | settings      | =$EDITOR= (or =xdg-open=) on this program's settings file   |
//! | lock          | =loka --lock=                                               |
//! | notifications | =gna --toggle=                                              |
//! | widgets       | =gagn --toggle=                                             |
//! | wallpaper     | =skyla next=                                                |
//! | night light   | =kveld --toggle=                                            |
//!
//! Every one of them is a sibling of this bar, found on `$PATH` and never
//! linked.  A program that is not installed is not an error: the click reports
//! it once and the bar keeps drawing.  Nothing waits for the program to exit,
//! because a program that opens its own window must not hold the bar's main
//! loop.

use std::path::Path;

use crate::command;
use crate::session;

/// Open the launcher, optionally asking it for one of its own modes
/// (=hittir --mode MODE=).
pub fn open_launcher(mode: Option<&str>) {
    let Some(program) = launcher() else {
        return;
    };

    command::spawn(&launcher_command(&program, mode));
}

/// Open the clipboard history.
pub fn open_clipboard() {
    open_launcher(Some("clipboard"));
}

/// Open the network connections editor, which is where a Wi-Fi or Bluetooth
/// reading sends a click.  A machine without NetworkManager's editor has no
/// such panel, so the click is quietly nothing.
pub fn open_network() {
    let Some(program) = installed("nm-connection-editor") else {
        return;
    };

    command::spawn(&quote(&program));
}

/// Open this program's own settings file in the user's editor.
pub fn open_settings(config: &Path) {
    let editor = std::env::var("EDITOR")
        .ok()
        .map(|editor| editor.trim().to_owned())
        .filter(|editor| !editor.is_empty());

    command::spawn(&settings_command(config, editor.as_deref()));
}

/// Lock the session.  Loka takes the lock in a process of its own and returns,
/// so this click is a program like any other.
pub fn lock() {
    if let Some(program) = installed("loka") {
        command::spawn(&verb_command(&program, "--lock"));
    }
}

/// Toggle the notification centre.  Gná starts its daemon when it is not
/// running yet, so the click works from a cold session too.
pub fn notifications() {
    toggle("gna");
}

/// Toggle the widget cards.  Like Kveld's toggle, this reaches the running
/// daemon's own state; Gagn is started with the session.
pub fn widgets() {
    toggle("gagn");
}

/// Step to the next wallpaper.  Skýla is a daemon: the verb records the choice
/// in its state file and the running engine follows it.
pub fn wallpaper() {
    if let Some(program) = installed("skyla") {
        command::spawn(&wallpaper_command(&program));
    }
}

/// Toggle the night light.  Kveld must already be running: its toggle reaches
/// the running daemon's control socket, unlike Gná, which starts itself.
pub fn night_light() {
    toggle("kveld");
}

/// A program whose whole verb is `--toggle`.
fn toggle(name: &str) {
    if let Some(program) = installed(name) {
        command::spawn(&toggle_command(&program));
    }
}

/// The command line that opens `config`: the editor when one is configured,
/// `xdg-open` otherwise.  The editor may carry its own arguments.
fn settings_command(config: &Path, editor: Option<&str>) -> String {
    let path = quote(&config.display().to_string());

    match editor.map(str::trim).filter(|editor| !editor.is_empty()) {
        Some(editor) => format!("{editor} {path}"),
        None => format!("xdg-open {path}"),
    }
}

/// The command line for the launcher: its binary, and its mode when one was
/// asked for.
fn launcher_command(program: &str, mode: Option<&str>) -> String {
    let mut line = quote(program);

    if let Some(mode) = mode.map(str::trim).filter(|mode| !mode.is_empty()) {
        line.push_str(" --mode ");
        line.push_str(&quote(mode));
    }

    line
}

/// The command line for a toggled program: its binary, and the flag that flips
/// the window it owns.
fn toggle_command(program: &str) -> String {
    verb_command(program, "--toggle")
}

/// The command line that moves Skýla to the next picture.
fn wallpaper_command(program: &str) -> String {
    verb_command(program, "next")
}

/// One program and one verb, as the shell sees it: the binary quoted when it
/// needs it, then the verb.
fn verb_command(program: &str, verb: &str) -> String {
    format!("{} {verb}", quote(program))
}

/// `hittir`, from `$HITTIR_BIN` when that names a binary, and otherwise from
/// the search path.
fn launcher() -> Option<String> {
    if let Some(program) = std::env::var("HITTIR_BIN")
        .ok()
        .map(|program| program.trim().to_owned())
        .filter(|program| !program.is_empty())
    {
        return Some(program);
    }

    installed("hittir")
}

/// The first executable named `name` on `PATH`, with a log line when there is
/// none: a missing optional program is the normal answer, not a crash.
fn installed(name: &str) -> Option<String> {
    let program = session::program_in_path(name);

    if program.is_none() {
        eprintln!("balkr: actions: '{name}' is not installed; the click has nothing to open");
    }

    program
}

/// `value` as one word for `sh -c`.  A path with a space, a quote or a shell
/// metacharacter in it must still arrive as one argument.
fn quote(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_./=%@:+,".contains(character));

    if plain {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::{launcher_command, quote, settings_command, toggle_command, wallpaper_command};
    use std::path::Path;

    #[test]
    fn the_launcher_takes_a_mode_only_when_one_is_given() {
        assert_eq!(launcher_command("hittir", None), "hittir");
        assert_eq!(
            launcher_command("/usr/bin/hittir", Some("clipboard")),
            "/usr/bin/hittir --mode clipboard"
        );
        assert_eq!(launcher_command("hittir", Some("  ")), "hittir");
    }

    #[test]
    fn a_toggle_is_one_flag_on_the_program() {
        assert_eq!(toggle_command("gna"), "gna --toggle");
        assert_eq!(toggle_command("gagn"), "gagn --toggle");
        assert_eq!(toggle_command("kveld"), "kveld --toggle");
        assert_eq!(
            toggle_command("/opt/my tools/kveld"),
            "'/opt/my tools/kveld' --toggle"
        );
    }

    #[test]
    fn the_wallpaper_steps_to_the_next_picture() {
        assert_eq!(wallpaper_command("skyla"), "skyla next");
        assert_eq!(
            wallpaper_command("/opt/my tools/skyla"),
            "'/opt/my tools/skyla' next"
        );
    }

    #[test]
    fn settings_open_in_the_editor_or_with_xdg_open() {
        let config = Path::new("/home/me/.config/balkr/settings.scm");

        assert_eq!(
            settings_command(config, Some("emacsclient -c")),
            "emacsclient -c /home/me/.config/balkr/settings.scm"
        );
        assert_eq!(
            settings_command(config, None),
            "xdg-open /home/me/.config/balkr/settings.scm"
        );
        assert_eq!(
            settings_command(config, Some("  ")),
            "xdg-open /home/me/.config/balkr/settings.scm"
        );
    }

    #[test]
    fn a_path_that_needs_quoting_arrives_as_one_word() {
        assert_eq!(quote("plain-path_1.2/x"), "plain-path_1.2/x");
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(quote(""), "''");
    }
}
