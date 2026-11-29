// sill -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The `sill` program: the bars, the snapshot and the control bus.
//!
//! WheLK starts this program with the socket it answers on and the snapshot it
//! wrote:
//!
//! ```text
//! sill --bus /run/user/1000/whelk/bus.sock --settings /run/user/1000/whelk/bar.json
//! ```
//!
//! Three things happen, and they happen in this order because they depend on
//! each other.  The snapshot is decoded ([`sill::document`]) into the bar
//! engine's own types; one surface is built per bar for the output its monitor
//! rule selects; and the socket is connected ([`sill::client`]) so the shell can
//! raise an auto-hiding bar, announce a new generation and ask for the program
//! to stop.  A snapshot that is missing or unreadable is reported and retried
//! when the shell announces a new one -- it is never a reason to exit before the
//! bar has drawn anything, because a bar that is not running cannot report
//! anything at all.
//!
//! The bus is the only road back to the shell.  A click that wants the launcher,
//! the network panel, the clipboard picker or a settings window asks for it with
//! a `command` frame rather than pretending to own those windows; the answer,
//! when there is one, is the shell's.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use gtk::prelude::*;
use gtk4 as gtk;

use sill::bar::{BarSettings, ModuleSpec};
use sill::barmonitors::{BarPlacement, DEFAULT_MONITOR, plan_bars};
use sill::client::{self, BusClient, Event};
use sill::document::{self, BarDocument, Document};
use sill::json::Json;
use sill::modules::StandardHost;
use sill::session::Session;
use sill::settings::{self, Settings};
use sill::surface::{BarHost, BarWindow};

const USAGE: &str = "\
sill -- a standalone GTK4 layer-shell bar for Wayland

Usage: sill [OPTIONS]

Options:
  --bus PATH       Connect to the shell's control socket
                   (default: $WHELK_RUNTIME_DIR/bus.sock, or
                   $XDG_RUNTIME_DIR/whelk/bus.sock)
  --settings PATH  Read this bar snapshot
                   (default: $WHELK_RUNTIME_DIR/bar.json, or
                   $XDG_RUNTIME_DIR/whelk/bar.json)
  --config PATH    Read this Scheme settings file instead of a snapshot
                   (default: $XDG_CONFIG_HOME/sill/settings.scm)
  --print-css      Print the stylesheet the snapshot carries for each bar and
                   exit, without needing a display
  --version, -v, -V
                   Print the version and exit
  -h, --help       Print this help and exit

A bar can be started by a shell, which writes it a snapshot, or by the session,
which writes nothing: `--config` names a Scheme file that this program evaluates
itself.  When the snapshot is absent the configuration is read; when neither
exists, one clock is drawn on the right and the bar waits for either one.  The
program exits when the shell sends `quit` or the session sends SIGTERM.
";

/// The GApplication id.  Two bars are two processes, so the flags say so: a
/// second `sill` must not hand its windows to the first one and quit.
const APPLICATION_ID: &str = "org.whelk.Sill";

/// The role this program plays on the bus.  The shell addresses events by it.
const ROLE: &str = "bar";

/// The first wait after the socket disappears, doubled on every further
/// attempt: the shell may be restarting, and a bar that hammers a dead socket
/// is a bar that fills the journal.  The wait is capped at [`RECONNECT_LIMIT`]
/// so a shell that comes back is found in seconds rather than in a minute.
const RECONNECT_DELAY: Duration = Duration::from_millis(500);
const RECONNECT_LIMIT: Duration = Duration::from_secs(4);

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("sill: {message}");

            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode, String> {
    let options = Options::parse(std::env::args().skip(1))?;

    if options.help {
        print!("{USAGE}");

        return Ok(ExitCode::SUCCESS);
    }

    if options.version {
        println!("sill {}", sill::VERSION);

        return Ok(ExitCode::SUCCESS);
    }

    if options.print_css {
        return print_css(&options);
    }

    let application = gtk::Application::builder()
        .application_id(APPLICATION_ID)
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();

    // The bar's own context menu activates these two actions.  Both name work
    // the shell owns -- it is the program with the settings file and the Scheme
    // reader -- so each is asked for with a bus command instead of being
    // answered with a window this program does not have.
    for name in ["settings", "reload"] {
        let action = gtk::gio::SimpleAction::new(name, None);

        action.connect_activate(move |_, _| {
            client::send_command(name, None);
        });
        application.add_action(&action);
    }

    let surface = Rc::new(Surface::new(
        application.clone(),
        options.bus,
        options.settings,
        options.config,
    ));
    let activate = Rc::clone(&surface);

    application.connect_activate(move |application| activate.activate(application));

    // A GTK application lives only as long as something holds it, and a window
    // is the usual holder.  A bar with no windows -- because the snapshot is
    // missing, or because its monitor rule matches no output yet -- must still
    // be here when the shell announces a generation, so the program holds the
    // application itself until it is told to stop.
    let _hold = application.hold();

    if let Err(error) = install_sigterm() {
        eprintln!("sill: {error}");
    }

    quit_on_signal(&application);

    // The arguments are this program's own -- `--bus`, `--settings` and the
    // rest -- and GApplication would refuse the ones it does not know, so it is
    // given the program's name and nothing else.
    let code = application.run_with_args::<&str>(&["sill"]);

    Ok(match code.get() {
        0 => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    })
}

/// Where the settings come from, for a run that has no GTK loop yet:
/// the shell's snapshot, the program's own Scheme, or a default clock.
fn source_document(options: &Options) -> Result<Document, String> {
    if options.settings.is_file() {
        return document::read(&options.settings);
    }

    if !options.config.is_file() {
        return Ok(settings::default_document(&options.config));
    }

    Settings::open()?.read(&options.config)
}

/// The `--print-css` half: the stylesheet the shell generated for each bar,
/// under a comment naming the bar it belongs to.
fn print_css(options: &Options) -> Result<ExitCode, String> {
    let path = &options.settings;
    let document = source_document(options)?;

    if document.bars.is_empty() {
        eprintln!("sill: {} describes no bars", path.display());
    }

    for (index, bar) in document.bars.iter().enumerate() {
        if index > 0 {
            println!();
        }

        println!(
            "/* sill {}: bar \"{}\", window {} */",
            sill::VERSION,
            bar.settings.name,
            bar.widget_id
        );
        println!("{}", bar.host_css);
    }

    Ok(ExitCode::SUCCESS)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Options {
    bus: PathBuf,
    settings: PathBuf,
    config: PathBuf,
    help: bool,
    version: bool,
    print_css: bool,
}

impl Options {
    fn parse<I: Iterator<Item = String>>(arguments: I) -> Result<Self, String> {
        let runtime = runtime_directory();
        let mut options = Self {
            bus: runtime.join("bus.sock"),
            settings: runtime.join("bar.json"),
            config: settings::default_config_path(),
            help: false,
            version: false,
            print_css: false,
        };
        let mut arguments = arguments;

        while let Some(argument) = arguments.next() {
            let (name, inline) = match argument.split_once('=') {
                Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
                None => (argument, None),
            };

            match name.as_str() {
                "--bus" | "--settings" | "--config" => {
                    let value = match inline {
                        Some(value) if !value.is_empty() => value,
                        _ => arguments
                            .next()
                            .filter(|value| !value.is_empty())
                            .ok_or_else(|| format!("'{name}' needs a path"))?,
                    };

                    match name.as_str() {
                        "--bus" => options.bus = PathBuf::from(value),
                        "--settings" => options.settings = PathBuf::from(value),
                        _ => options.config = PathBuf::from(value),
                    }
                }
                "--print-css" => options.print_css = true,
                "--help" | "-h" => options.help = true,
                "--version" | "-v" | "-V" => options.version = true,
                other => return Err(format!("unknown argument '{other}' (try --help)")),
            }
        }

        Ok(options)
    }
}

/// The directory the shell keeps its socket and its snapshots in.  The three
/// spellings are the ones the shell itself tries, in the same order, so a bar
/// started by hand reads the same files the running shell wrote.
fn runtime_directory() -> PathBuf {
    if let Some(value) = std::env::var_os("WHELK_RUNTIME_DIR") {
        return PathBuf::from(value);
    }

    if let Some(value) = std::env::var_os("XDG_RUNTIME_DIR") {
        return PathBuf::from(value).join("whelk");
    }

    let temporary = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));

    // SAFETY: `geteuid` takes no arguments and cannot fail.
    let uid = unsafe { libc::geteuid() };

    temporary.join(format!("whelk-{uid}"))
}

// ---------------------------------------------------------------------------
// The running bar
// ---------------------------------------------------------------------------

struct Surface {
    application: gtk::Application,
    bus: PathBuf,
    settings: PathBuf,
    config: PathBuf,
    /// The Guile runtime, created once on the main thread.  `None` when Guile
    /// could not start; the bar then draws a snapshot or its default clock.
    guile: Option<Settings>,
    /// The settings file's own watch, so a session-started bar picks up a save
    /// without a shell to tell it.  Dropping the monitor stops the watch.
    config_watch: RefCell<Option<(gtk::gio::FileMonitor, gtk::glib::SignalHandlerId)>>,
    session: Session,
    state: RefCell<State>,
}

#[derive(Default)]
struct State {
    client: Option<Rc<BusClient>>,
    document: Option<Document>,
    /// The windows of the current generation.  Dropping one destroys the
    /// window, so a rebuild is a clear followed by a build.
    bars: Vec<BarWindow>,
    /// How many reconnections have failed in a row, for the backoff.
    attempt: u32,
}

impl Surface {
    fn new(
        application: gtk::Application,
        bus: PathBuf,
        settings: PathBuf,
        config: PathBuf,
    ) -> Self {
        let guile = match Settings::open() {
            Ok(settings) => Some(settings),
            Err(error) => {
                eprintln!("sill: {error}; a Scheme configuration cannot be read");

                None
            }
        };

        Self {
            application,
            bus,
            settings,
            config,
            guile,
            config_watch: RefCell::new(None),
            session: Session::detect(),
            state: RefCell::new(State::default()),
        }
    }

    fn activate(self: &Rc<Self>, _application: &gtk::Application) {
        // The reader thread answers through this, so the bar is reachable from
        // a callback that cannot hold an `Rc` of its own.
        install_current_surface(self);
        self.reload();
        self.watch_config();
        spawn_connect(self.bus.clone());
    }

    /// Read the snapshot and build what it describes.  A snapshot this program
    /// cannot use is reported and the bar keeps drawing what it has: the shell
    /// will announce another generation, and that is when this runs again.
    /// Reload when the settings file changes.  The watch is on the file, not on
    /// its directory: a renderer that renames a temporary file over it still
    /// lands as a change to the file itself.
    fn watch_config(self: &Rc<Self>) {
        if !self.config.is_file() {
            return;
        }

        let file = gtk::gio::File::for_path(&self.config);
        let monitor = match file.monitor_file(
            gtk::gio::FileMonitorFlags::NONE,
            None::<&gtk::gio::Cancellable>,
        ) {
            Ok(monitor) => monitor,
            Err(error) => {
                eprintln!(
                    "sill: cannot watch {}: {error}; a save needs a restart",
                    self.config.display()
                );

                return;
            }
        };
        let weak = Rc::downgrade(self);
        let handler = monitor.connect_changed(move |_, _, _, _| {
            if let Some(surface) = weak.upgrade() {
                surface.reload();
            }
        });

        *self.config_watch.borrow_mut() = Some((monitor, handler));
    }

    fn reload(&self) {
        let options = Options {
            bus: self.bus.clone(),
            settings: self.settings.clone(),
            config: self.config.clone(),
            help: false,
            version: false,
            print_css: false,
        };

        match self.document(&options) {
            Ok(document) => self.build(document),
            Err(message) => eprintln!("sill: {message}; the bar keeps what it has"),
        }
    }

    /// Where this bar's settings come from: the shell's snapshot when there is
    /// one, the program's own Scheme otherwise, and a default clock when
    /// neither exists.  A snapshot always wins, because a shell that wrote one
    /// evaluated the same file and applied the user's GUI overrides to it.
    fn document(&self, options: &Options) -> Result<Document, String> {
        if options.settings.is_file() {
            return document::read(&options.settings);
        }

        let Some(guile) = self.guile.as_ref() else {
            return Ok(settings::default_document(&options.config));
        };

        if !options.config.is_file() {
            return Ok(settings::default_document(&options.config));
        }

        guile.read(&options.config)
    }

    fn build(&self, document: Document) {
        let mut state = self.state.borrow_mut();

        state.bars.clear();

        if document.bars.is_empty() {
            eprintln!(
                "sill: generation {} describes no bars; nothing to draw",
                document.generation
            );
            state.document = Some(document);

            return;
        }

        let (monitors, connectors) = monitor_snapshot();
        let settings: Vec<BarSettings> = document
            .bars
            .iter()
            .map(|bar| bar.settings.clone())
            .collect();
        let label = label(&self.settings, &document);
        let mut built = 0;

        for placement in plan_bars(&settings, &connectors) {
            let Some(bar) = document.bars.get(placement.bar_index) else {
                continue;
            };
            let monitor = placement_monitor(&placement, &monitors);
            let host = Rc::new(SnapshotHost::new(bar.clone(), self.session));

            state.bars.push(sill::surface::build(
                &self.application,
                &bar.settings,
                monitor,
                &bar.widget_id,
                &label,
                host,
            ));
            built += 1;
        }

        if built == 0 {
            eprintln!(
                "sill: none of generation {}'s {} bar(s) matches the current outputs; \
                 waiting for one that does",
                document.generation,
                document.bars.len()
            );
        }

        state.document = Some(document);
    }

    /// One frame from the shell.  An event this build does not know is logged
    /// and otherwise ignored: a newer shell may address a surface with a verb
    /// this one has never heard of, and that is not a reason to stop drawing.
    fn event(&self, event: Event) {
        match event.event.as_str() {
            "config-changed" => {
                let generation = event.data.get_integer("generation").unwrap_or_default();

                eprintln!("sill: the shell published generation {generation}");

                self.reload();
            }
            "bar.reveal" => sill::autohide::reveal_all(),
            "quit" => {
                eprintln!("sill: the shell is going away");

                self.application.quit();
            }
            // A `command` frame is the shell asking a surface to run one of the
            // launcher's verbs.  The bar's commands are its own clicks, so
            // there is nothing here to do.
            "command" => {}
            other => eprintln!("sill: the shell sent an event this build does not know: '{other}'"),
        }
    }

    fn bus_ready(self: &Rc<Self>, client: Option<BusClient>) {
        let Some(client) = client else {
            self.retry();

            return;
        };
        let client = Rc::new(client);
        let missing = {
            let mut state = self.state.borrow_mut();

            state.client = Some(Rc::clone(&client));
            state.attempt = 0;
            state.document.is_none()
        };

        client::install_commands(Some(client));

        // A snapshot that could not be read before the shell was up is worth
        // one more look now; nothing else is re-read, because a new generation
        // arrives as an event.
        if missing {
            self.reload();
        }
    }

    fn bus_closed(self: &Rc<Self>) {
        let was_connected = {
            let mut state = self.state.borrow_mut();

            let was_connected = state.client.take().is_some();

            state.attempt = 0;

            was_connected
        };

        client::install_commands(None);

        // A reader whose connection never became the program's -- because
        // `hello` failed -- reports its close too, and the failed attempt has
        // already scheduled the next one.  Only a connection this bar was using
        // is worth starting a second retry chain for.
        if !was_connected {
            return;
        }

        self.retry();
    }

    /// Try the socket again after a short, growing wait: the shell may be
    /// restarting, and the bar it left behind keeps drawing meanwhile.
    fn retry(self: &Rc<Self>) {
        let attempt = {
            let mut state = self.state.borrow_mut();

            state.attempt = state.attempt.saturating_add(1);

            state.attempt
        };
        let delay = backoff(attempt);
        let surface = Rc::clone(self);

        eprintln!(
            "sill: the bus at {} is not answering; trying again in {:?}",
            self.bus.display(),
            delay
        );

        gtk::glib::timeout_add_local_once(delay, move || {
            spawn_connect(surface.bus.clone());
        });
    }
}

/// How long to wait before attempt number `attempt` (counting from one).
fn backoff(attempt: u32) -> Duration {
    let doublings = attempt.saturating_sub(1).min(8);

    RECONNECT_DELAY
        .saturating_mul(1 << doublings)
        .min(RECONNECT_LIMIT)
}

/// Connect, say hello and introduce the bar's role, on a thread of its own: a
/// socket that is there but not answering must not freeze the bars that are
/// already on screen.
fn spawn_connect(bus: PathBuf) {
    let context = gtk::glib::MainContext::default();

    std::thread::spawn(move || {
        let (on_event, on_closed) = handlers();
        let result = BusClient::connect(&bus, on_event, on_closed).and_then(|client| {
            let answer = client.hello(ROLE)?;

            eprintln!(
                "sill: hello answered: shell {}, generation {}, socket {}",
                answer.get_str("version").unwrap_or("unknown"),
                answer.get_integer("generation").unwrap_or_default(),
                answer.get_str("socket").unwrap_or("unknown")
            );

            Ok(client)
        });
        let client = match result {
            Ok(client) => Some(client),
            Err(message) => {
                eprintln!("sill: {message}");

                None
            }
        };

        context.invoke(move || {
            if let Some(surface) = current_surface() {
                surface.bus_ready(client);
            }
        });
    });
}

/// The two callbacks the reader thread runs.  Both only carry data across the
/// thread boundary; the work itself happens on the main loop, where the widgets
/// live.
fn handlers() -> (client::EventHandler, client::ClosedHandler) {
    let events = gtk::glib::MainContext::default();
    let on_event: client::EventHandler = Box::new(move |event| {
        events.invoke(move || {
            if let Some(surface) = current_surface() {
                surface.event(event);
            }
        });
    });

    let closed = gtk::glib::MainContext::default();
    let on_closed: client::ClosedHandler = Box::new(move || {
        closed.invoke(move || {
            if let Some(surface) = current_surface() {
                surface.bus_closed();
            }
        });
    });

    (on_event, on_closed)
}

thread_local! {
    /// The bar the reader thread talks to.  A thread cannot hold an `Rc` of a
    /// GTK owner, so the callback marshals itself onto the main loop and looks
    /// the surface up here.
    static SURFACE: RefCell<Option<Weak<Surface>>> = const { RefCell::new(None) };
}

fn install_current_surface(surface: &Rc<Surface>) {
    SURFACE.with(|current| *current.borrow_mut() = Some(Rc::downgrade(surface)));
}

fn current_surface() -> Option<Rc<Surface>> {
    SURFACE.with(|current| current.borrow().as_ref().and_then(Weak::upgrade))
}

/// The host this program hands the bar engine: the snapshot's own stylesheet,
/// this crate's modules, and a preference that goes back to the shell.
struct SnapshotHost {
    standard: StandardHost,
    document: BarDocument,
}

impl SnapshotHost {
    fn new(document: BarDocument, session: Session) -> Self {
        let standard = StandardHost::new(&document.settings, session);

        Self { standard, document }
    }
}

impl BarHost for SnapshotHost {
    fn module(&self, spec: &ModuleSpec) -> Option<gtk::Box> {
        // The standard host is the factory: every kind this crate knows, and a
        // diagnostic for the ones it does not.
        self.standard.module(spec)
    }

    fn css(&self, bar: &BarSettings, widget_id: &str) -> String {
        // The palette, the material and the module rhythm are the shell's
        // business -- it evaluated the Scheme that chose them -- so its sheet
        // is used as it arrived.  A snapshot that carries none gets the
        // engine's own restrained skin rather than an unstyled bar.
        if self.document.host_css.trim().is_empty() {
            return self.standard.css(bar, widget_id);
        }

        self.document.host_css.clone()
    }

    fn save_overflow(&self, expanded: bool) {
        // The shelf's state is part of the user's settings, and the shell is
        // the program that owns that file.
        client::send_preference("bar-overflow-expanded?", Json::Bool(expanded));
    }
}

/// The bar's tooltip: which snapshot is drawn, and which generation of it.
fn label(settings: &Path, document: &Document) -> String {
    let config = if document.config.is_empty() {
        settings.display().to_string()
    } else {
        document.config.clone()
    };

    format!(
        "{config} · generation {} · sill {}",
        document.generation,
        sill::VERSION
    )
}

/// The outputs GTK knows about, and their connector names, in the same order:
/// a bar's monitor rule speaks in connector names and the engine places windows
/// by index.
fn monitor_snapshot() -> (Vec<gtk::gdk::Monitor>, Vec<String>) {
    let Some(display) = gtk::gdk::Display::default() else {
        return (Vec::new(), Vec::new());
    };
    let model = display.monitors();
    let mut monitors = Vec::new();
    let mut connectors = Vec::new();

    for index in 0..model.n_items() {
        let Some(monitor) = model.item(index).and_downcast::<gtk::gdk::Monitor>() else {
            continue;
        };

        connectors.push(monitor.connector().unwrap_or_default().to_string());
        monitors.push(monitor);
    }

    (monitors, connectors)
}

fn placement_monitor<'a>(
    placement: &BarPlacement,
    monitors: &'a [gtk::gdk::Monitor],
) -> Option<&'a gtk::gdk::Monitor> {
    if placement.monitor == DEFAULT_MONITOR {
        return None;
    }

    monitors.get(placement.monitor as usize)
}

// ---------------------------------------------------------------------------
// Termination
// ---------------------------------------------------------------------------

/// The signal the handler recorded, or zero.  A handler may only touch what is
/// async-signal-safe, so it writes this slot and nothing else.
static PENDING: AtomicI32 = AtomicI32::new(0);

extern "C" fn record(signal: libc::c_int) {
    PENDING.store(signal, Ordering::SeqCst);
}

/// Ask for SIGTERM, which is the signal the shell sends when it stops.
fn install_sigterm() -> Result<(), String> {
    // SAFETY: `sigaction` is a plain C struct for which all-zero is a valid
    // initial value; every field the call reads is assigned below.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };

    action.sa_sigaction = record as *const () as usize;
    action.sa_flags = libc::SA_RESTART;

    // SAFETY: `action.sa_mask` points into `action`, which is fully initialized
    // above and alive for the call, and `sigemptyset` initializes it in place.
    // The old-action pointer is deliberately null: nothing needs the previous
    // handler.
    unsafe {
        if libc::sigemptyset(&mut action.sa_mask) != 0 {
            return Err(format!(
                "could not prepare the SIGTERM handler: {}",
                std::io::Error::last_os_error()
            ));
        }

        if libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) != 0 {
            return Err(format!(
                "could not handle SIGTERM: {}",
                std::io::Error::last_os_error()
            ));
        }
    }

    Ok(())
}

/// Turn a recorded signal into an ordinary quit, so the windows are destroyed on
/// the main loop instead of the process being dropped in the middle of a paint.
/// The Rust GLib bindings do not expose `g_unix_signal_add`, so this polls the
/// slot the handler wrote; a tenth of a second is the shell's shutdown, not a
/// user-facing delay.
fn quit_on_signal(application: &gtk::Application) {
    let application = application.clone();

    gtk::glib::timeout_add_local(Duration::from_millis(100), move || {
        let signal = PENDING.swap(0, Ordering::SeqCst);

        if signal == 0 {
            return gtk::glib::ControlFlow::Continue;
        }

        eprintln!("sill: signal {signal} received: shutting down");
        application.quit();

        gtk::glib::ControlFlow::Break
    });
}
