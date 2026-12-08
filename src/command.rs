// balkr -- a Wayland shell written in Rust, GTK4 and GNU Guile Scheme
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! Running programs, ported from `util/command.c`.
//!
//! A bar polls programs (wpctl, niri, playerctl) and launches them (a
//! launcher, a mixer, a screenshot tool).  Both go through `sh -c` so a
//! configuration can write a pipeline, and both are asynchronous: a compositor
//! whose bar freezes while `playerctl` waits on a stopped player is not a
//! compositor any more.

use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use gtk::gio;
use gtk::gio::prelude::CancellableExt;
use gtk::glib;
use gtk4 as gtk;

use crate::format;
use crate::sources;

/// A command started by [`run_with_timeout`].  Dropping the handle cancels the
/// command; a module keeps it for exactly as long as it still wants the answer.
pub struct CommandHandle {
    inner: Rc<CommandRun>,
}

struct CommandRun {
    cancellable: gio::Cancellable,
    process: gio::Subprocess,
    /// The command's process group.  The command leads its own session, so the
    /// shell and every program the shell started share this id.
    group: libc::pid_t,
    timeout_source: RefCell<Option<glib::SourceId>>,
    completed: Cell<bool>,
    timed_out: Cell<bool>,
}

impl CommandHandle {
    /// Stop waiting and terminate the child.  Safe to call more than once.
    pub fn cancel(&self) {
        if self.inner.completed.get() {
            return;
        }

        self.inner.cancel();
    }

    pub fn timed_out(&self) -> bool {
        self.inner.timed_out.get()
    }
}

impl Drop for CommandHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl CommandRun {
    fn cancel(&self) {
        if let Some(source) = self.timeout_source.borrow_mut().take() {
            sources::remove(source);
        }

        self.cancellable.cancel();
        self.terminate();
    }

    fn expire(&self) {
        // The timeout source is running; removing its own SourceId would be a
        // self-remove.  It is one-shot, so forget it instead.
        self.timed_out.set(true);
        self.timeout_source.borrow_mut().take();
        self.cancellable.cancel();
        self.terminate();
    }

    /// Take down the whole pipeline, not only the shell that started it.
    ///
    /// `force_exit` signals the one program GIO spawned, and every command is
    /// an `sh -c` line: the program the line names is a grandchild, so killing
    /// the shell would leave it behind.  A program that waits on a daemon that
    /// is not running -- `bluetoothctl` with no `bluetoothd` -- never answers,
    /// so each refresh would leave one more of it holding its pipes and its bus
    /// connection, until the machine runs out of connections for the user.  The
    /// command leads its own session, so its group holds all of it.
    fn terminate(&self) {
        if self.group > 1 {
            // Safe: the group belongs to this command's own session, and a
            // signal to a group that is already gone is an error, not a fault.
            unsafe {
                libc::kill(-self.group, libc::SIGKILL);
            }
        }

        self.process.force_exit();
    }
}

/// Runs `command_line` asynchronously.  Standard error is discarded, because a
/// missing optional tool is a normal answer and not something to paint on the
/// console every two seconds.
///
/// The callback receives the program's standard output with trailing line
/// endings removed, or `None` when the program could not be started.
pub fn run<F>(command_line: &str, callback: F)
where
    F: FnOnce(Option<String>) + 'static,
{
    run_text(command_line, None, move |output, _status| callback(output));
}

/// Runs `command_line` with a deadline and returns a handle that can cancel it.
///
/// A timeout or an explicit [`CommandHandle::cancel`] terminates the child and
/// delivers `None` to the callback, exactly as a program that could not be
/// started does.  The callback always arrives on the main loop, including for
/// an empty command or a spawn failure, so a caller may install its pending
/// state before the answer and never miss a synchronous callback.
///
/// `timeout` of zero means no deadline.  Drop the handle to cancel; retain it
/// until the callback if the answer is still wanted.
pub fn run_with_timeout<F>(
    command_line: &str,
    timeout: Duration,
    callback: F,
) -> Option<CommandHandle>
where
    F: FnOnce(Option<String>) + 'static,
{
    if command_line.is_empty() {
        glib::idle_add_local_once(move || callback(None));

        return None;
    }

    let Spawned { process, group } = match spawn_process(
        command_line,
        gio::SubprocessFlags::STDOUT_PIPE
            | gio::SubprocessFlags::STDERR_SILENCE
            | gio::SubprocessFlags::STDIN_PIPE,
    ) {
        Ok(spawned) => spawned,
        Err(error) => {
            log(&format!("could not start '{command_line}': {error}"));
            glib::idle_add_local_once(move || callback(None));

            return None;
        }
    };
    let cancellable = gio::Cancellable::new();
    let run = Rc::new(CommandRun {
        cancellable: cancellable.clone(),
        process: process.clone(),
        group,
        timeout_source: RefCell::new(None),
        completed: Cell::new(false),
        timed_out: Cell::new(false),
    });

    if !timeout.is_zero() {
        let weak = Rc::downgrade(&run);
        let source = glib::timeout_add_local_once(timeout, move || {
            if let Some(run) = weak.upgrade() {
                run.expire();
            }
        });

        *run.timeout_source.borrow_mut() = Some(source);
    }

    let callback_run = Rc::clone(&run);

    process.communicate_utf8_async(None, Some(&cancellable), move |result| {
        callback_run.completed.set(true);

        if let Some(source) = callback_run.timeout_source.borrow_mut().take() {
            sources::remove(source);
        }

        let answer = if callback_run.cancellable.is_cancelled() {
            None
        } else {
            match result {
                Ok((stdout, _)) => {
                    let text = stdout.map(|text| text.to_string()).unwrap_or_default();

                    Some(format::strip_newline(&text).to_owned())
                }
                Err(error) => {
                    log(&format!("reading the program's output failed: {error}"));
                    Some(String::new())
                }
            }
        };

        callback(answer);
    });

    Some(CommandHandle { inner: run })
}

/// The same as [`run`], for a program that asks its question on standard input:
/// a secret goes here and never through the command line, where `ps` would
/// publish it for as long as the program runs.  An empty input leaves the
/// program with an empty stdin, not an open pipe that never ends.
pub fn run_input<F>(command_line: &str, input: Option<&str>, callback: F)
where
    F: FnOnce(Option<String>) + 'static,
{
    run_text(command_line, input, move |output, _status| callback(output));
}

/// [`run_input`], with the exit status.  A program's answer is not always a
/// sentence to show, and its words are in whatever language the machine
/// speaks; "did it fail?" is the status, and it needs no translating.
pub fn run_input_status<F>(command_line: &str, input: Option<&str>, callback: F)
where
    F: FnOnce(Option<String>, i32) + 'static,
{
    run_text(command_line, input, callback);
}

/// [`run_input_status`] with a deadline and a handle that can cancel it.
///
/// A program that never answers is terminated and the callback receives
/// `(None, -1)`, exactly as a program that could not be started.  Keep the
/// handle until the callback: dropping it cancels the program.  The Wi-Fi
/// panel uses this for a verb that can stop on a prompt it never expected.
pub fn run_input_status_with_timeout<F>(
    command_line: &str,
    input: Option<&str>,
    timeout: Duration,
    callback: F,
) -> Option<CommandHandle>
where
    F: FnOnce(Option<String>, i32) + 'static,
{
    if command_line.is_empty() {
        glib::idle_add_local_once(move || callback(None, -1));

        return None;
    }

    let Spawned { process, group } = match spawn_process(
        command_line,
        gio::SubprocessFlags::STDOUT_PIPE
            | gio::SubprocessFlags::STDERR_SILENCE
            | gio::SubprocessFlags::STDIN_PIPE,
    ) {
        Ok(spawned) => spawned,
        Err(error) => {
            log(&format!("could not start '{command_line}': {error}"));
            glib::idle_add_local_once(move || callback(None, -1));

            return None;
        }
    };
    let cancellable = gio::Cancellable::new();
    let run = Rc::new(CommandRun {
        cancellable: cancellable.clone(),
        process: process.clone(),
        group,
        timeout_source: RefCell::new(None),
        completed: Cell::new(false),
        timed_out: Cell::new(false),
    });

    if !timeout.is_zero() {
        let weak = Rc::downgrade(&run);
        let source = glib::timeout_add_local_once(timeout, move || {
            if let Some(run) = weak.upgrade() {
                run.expire();
            }
        });

        *run.timeout_source.borrow_mut() = Some(source);
    }

    let callback_run = Rc::clone(&run);
    let status_process = process.clone();
    let stdin_buffer = Some(input.unwrap_or("").to_owned());

    process.communicate_utf8_async(stdin_buffer, Some(&cancellable), move |result| {
        callback_run.completed.set(true);

        if let Some(source) = callback_run.timeout_source.borrow_mut().take() {
            sources::remove(source);
        }

        if callback_run.cancellable.is_cancelled() {
            callback(None, -1);

            return;
        }

        let output = match result {
            Ok((stdout, _)) => {
                let text = stdout.map(|text| text.to_string()).unwrap_or_default();

                Some(format::strip_newline(&text).to_owned())
            }
            Err(error) => {
                log(&format!("reading the program's output failed: {error}"));

                Some(String::new())
            }
        };
        let status = if status_process.has_exited() {
            status_process.exit_status()
        } else {
            -1
        };

        callback(output, status);
    });

    Some(CommandHandle { inner: run })
}

/// [`run`], for output that is not lines of text.  The menu-script protocol
/// separates a row's fields with NUL bytes, which a Rust `String` cannot carry,
/// so this is the one reader that keeps every byte.
pub fn run_bytes<F>(command_line: &str, callback: F)
where
    F: FnOnce(Option<Vec<u8>>) + 'static,
{
    if command_line.is_empty() {
        callback(None);

        return;
    }

    let Spawned { process, .. } = match spawn_process(
        command_line,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    ) {
        Ok(spawned) => spawned,
        Err(error) => {
            log(&format!("could not start '{command_line}': {error}"));
            callback(None);

            return;
        }
    };

    process.communicate_async(None, gio::Cancellable::NONE, move |result| match result {
        Ok((Some(bytes), _)) => callback(Some(bytes.as_ref().to_vec())),
        Ok((None, _)) => callback(Some(Vec::new())),
        Err(error) => {
            log(&format!("reading the program's output failed: {error}"));
            callback(None);
        }
    });
}

/// Return a command line that runs `command_line` with `WHELK_RETV` set
/// explicitly: `"0"` when a menu is being listed, `"1"` when one of its rows
/// was chosen.  It is written even when the value is 0, so a menu opened from
/// something that exported `WHELK_RETV=1` cannot list itself in accepting mode.
pub fn with_retv(command_line: &str, retv: &str) -> String {
    let retv = if retv.is_empty() { "0" } else { retv };

    format!("WHELK_RETV={retv} {command_line}")
}

/// `value` as one word for `sh -c`.
///
/// A device path, an adapter alias, a socket path or a network name that comes
/// from a program must still arrive as one argument; a value that needs no
/// quoting is left readable.  A value the shell would expand -- `$`, a
/// backtick, a glob, a tilde -- is always quoted: an SSID or an adapter alias
/// is data, never syntax.
pub fn shell_quote(value: &str) -> String {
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

/// Starts `command_line` detached, with its output going nowhere: the click
/// handlers' half of the module.  A failure is logged and otherwise ignored.
pub fn spawn(command_line: &str) {
    if command_line.is_empty() {
        return;
    }

    match Command::new("sh")
        .arg("-c")
        .arg(command_line)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            // The child is detached from the bar's progress, but not from the
            // process table: a thread reaps it so a click-heavy session does
            // not accumulate zombies.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(error) => log(&format!("could not launch '{command_line}': {error}")),
    }
}

fn run_text<F>(command_line: &str, input: Option<&str>, callback: F)
where
    F: FnOnce(Option<String>, i32) + 'static,
{
    if command_line.is_empty() {
        callback(None, -1);

        return;
    }

    let Spawned { process, .. } = match spawn_process(
        command_line,
        gio::SubprocessFlags::STDOUT_PIPE
            | gio::SubprocessFlags::STDERR_SILENCE
            | gio::SubprocessFlags::STDIN_PIPE,
    ) {
        Ok(spawned) => spawned,
        Err(error) => {
            log(&format!("could not start '{command_line}': {error}"));
            callback(None, -1);

            return;
        }
    };
    let status_process = process.clone();
    // The stdin pipe is always present, so an absent or empty input still
    // writes end-of-file instead of leaving the program waiting on ours.
    let stdin_buffer = Some(input.unwrap_or("").to_owned());

    process.communicate_utf8_async(stdin_buffer, gio::Cancellable::NONE, move |result| {
        let output = match result {
            Ok((stdout, _)) => {
                let text = stdout.map(|text| text.to_string()).unwrap_or_default();

                Some(format::strip_newline(&text).to_owned())
            }
            Err(error) => {
                log(&format!("reading the program's output failed: {error}"));

                // The C callback still reports the status and an empty
                // answer when the read fails after the program started.
                Some(String::new())
            }
        };
        let status = if status_process.has_exited() {
            status_process.exit_status()
        } else {
            -1
        };

        callback(output, status);
    });
}

/// A program the bar started: the subprocess GIO owns and the process group it
/// leads.
struct Spawned {
    process: gio::Subprocess,
    /// The command's process group id, which is its own pid because it leads
    /// its own session.
    group: libc::pid_t,
}

fn spawn_process(command_line: &str, flags: gio::SubprocessFlags) -> Result<Spawned, glib::Error> {
    let argv = [OsStr::new("sh"), OsStr::new("-c"), OsStr::new(command_line)];
    let launcher = gio::SubprocessLauncher::new(flags);

    // The command leads its own session, so every program the shell starts
    // shares one process group and a deadline can take the whole pipeline
    // down.  `setsid` is async-signal-safe, which is all a child setup may do.
    launcher.set_child_setup(|| {
        let _ = unsafe { libc::setsid() };
    });

    let process = launcher.spawn(&argv)?;
    let group = process
        .identifier()
        .and_then(|pid| pid.parse::<libc::pid_t>().ok())
        .unwrap_or(0);

    Ok(Spawned { process, group })
}

fn log(message: &str) {
    eprintln!("balkr: command: {message}");
}

#[cfg(test)]
mod tests {
    use super::shell_quote;

    #[test]
    fn a_plain_word_is_left_readable() {
        assert_eq!(shell_quote("BAT0"), "BAT0");
        assert_eq!(
            shell_quote("/org/freedesktop/UPower/devices/BAT0"),
            "/org/freedesktop/UPower/devices/BAT0"
        );
    }

    #[test]
    fn a_value_with_a_space_or_a_quote_stays_one_word() {
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote("$(touch /tmp/x)"), "'$(touch /tmp/x)'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn a_dollar_is_data_not_an_expansion() {
        // An SSID or an adapter alias may contain a `$`.  It must reach the
        // program as the text it is, not be expanded by the shell first.
        assert_eq!(shell_quote("Cafe$Guest"), "'Cafe$Guest'");
        assert_eq!(shell_quote("$HOME"), "'$HOME'");
        assert_eq!(shell_quote("`id`"), "'`id`'");
        assert_eq!(shell_quote("a*b"), "'a*b'");
        assert_eq!(shell_quote("~root"), "'~root'");
    }
}
