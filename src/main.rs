// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The `balkr` program: the bars, the snapshot and the clicks.
//!
//! This is a complete program, not a shell's helper.  It reads its own Scheme
//! configuration (`--config`, or `$XDG_CONFIG_HOME/balkr/settings.scm`), loads
//! the global-menu corpus that ships in its own `scheme/balkr/`, builds one
//! surface per bar for the output its monitor rule selects, and starts the
//! programs its clicks ask for.  There is no shell process and no control
//! socket: SIGTERM, a click on the context menu, or the session ending are all
//! it waits for.
//!
//! A `--settings` snapshot is still understood, for a host that writes one, and
//! it wins over the Scheme file when both exist.  A snapshot that is missing or
//! unreadable is reported and the bar keeps drawing what it has; it is never a
//! reason to exit before the bar has drawn anything.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use gtk::prelude::*;
use gtk4 as gtk;

use balkr::actions;
use balkr::bar::{BarSettings, ModuleSpec};
use balkr::barmonitors::{BarPlacement, DEFAULT_MONITOR, plan_bars};
use balkr::display;
use balkr::document::{self, BarDocument, Document};
use balkr::menuapps::MenuSources;
use balkr::modules::StandardHost;
use balkr::session::Session;
use balkr::settings::{self, Settings};
use balkr::state;
use balkr::surface::{BarHost, BarWindow};

const USAGE: &str = "\
balkr -- a standalone GTK4 layer-shell bar for Wayland

Usage: balkr [OPTIONS]

Options:
  --settings PATH  Read this bar snapshot instead of a Scheme file
                   (default: $XDG_RUNTIME_DIR/balkr/bar.json)
  --config PATH    Read this Scheme settings file
                   (default: $XDG_CONFIG_HOME/balkr/settings.scm)
  --print-css      Print the stylesheet each bar carries and exit, without
                   needing a display
  --print-config   Print the bars the configuration resolves to and exit,
                   without needing a display
  --print-menu     Print how many dictionary and Orbit applications the
                   global-menu corpus holds and exit, without needing a display
  --version, -v, -V
                   Print the version and exit
  -h, --help       Print this help and exit

The bar reads its configuration itself and loads the menu corpus that ships
with it.  A settings file that says nothing draws one clock on the right.  The
bar exits when the session sends SIGTERM or the context menu asks it to quit.
";

/// The GApplication id.  Two bars are two processes, so the flags say so: a
/// second `balkr` must not hand its windows to the first one and quit.
const APPLICATION_ID: &str = "org.balkr.Balkr";

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("balkr: {message}");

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
        println!("balkr {}", balkr::VERSION);

        return Ok(ExitCode::SUCCESS);
    }

    if options.print_css {
        return print_css(&options);
    }

    if options.print_config {
        return print_config(&options);
    }

    if options.print_menu {
        return print_menu();
    }

    let application = gtk::Application::builder()
        .application_id(APPLICATION_ID)
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();

    let surface = Rc::new(Surface::new(
        application.clone(),
        options.settings,
        options.config,
    ));
    let activate = Rc::clone(&surface);

    application.connect_activate(move |application| activate.activate(application));

    // A GTK application lives only as long as something holds it, and a window
    // is the usual holder.  A bar with no windows -- because the settings file
    // is missing, or because its monitor rule matches no output yet -- must
    // still be here when a save asks for a rebuild, so the program holds the
    // application itself until it is told to stop.
    let _hold = application.hold();

    if let Err(error) = install_sigterm() {
        eprintln!("balkr: {error}");
    }

    quit_on_signal(&application);

    // The arguments are this program's own -- `--settings` and the rest -- and
    // GApplication would refuse the ones it does not know, so it is given the
    // program's name and nothing else.
    let code = application.run_with_args::<&str>(&["balkr"]);

    Ok(match code.get() {
        0 => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    })
}

/// Where the settings come from, for a run that has no GTK loop yet:
/// a `--settings` snapshot, the program's own Scheme, or a default clock.
fn source_document(options: &Options) -> Result<Document, String> {
    if options.settings.is_file() {
        return document::read(&options.settings);
    }

    if !options.config.is_file() {
        return Ok(settings::default_document(&options.config));
    }

    Settings::open()?.read(&options.config)
}

/// The `--print-css` half: the stylesheet each bar carries, under a comment
/// naming the bar it belongs to.
fn print_css(options: &Options) -> Result<ExitCode, String> {
    let path = &options.settings;
    let document = source_document(options)?;

    if document.bars.is_empty() {
        eprintln!("balkr: {} describes no bars", path.display());
    }

    for (index, bar) in document.bars.iter().enumerate() {
        if index > 0 {
            println!();
        }

        println!(
            "/* balkr {}: bar \"{}\", window {} */",
            balkr::VERSION,
            bar.settings.name,
            bar.widget_id
        );
        println!("{}", bar.host_css);
    }

    Ok(ExitCode::SUCCESS)
}

/// The `--print-config` half: the bars the configuration resolves to, one line
/// each, without a display.  It is the quick answer to "what will this file
/// draw?".
fn print_config(options: &Options) -> Result<ExitCode, String> {
    let document = source_document(options)?;
    let source = if document.config.is_empty() {
        options.settings.display().to_string()
    } else {
        document.config.clone()
    };

    println!(
        "balkr {}: {} bar(s) from {}",
        balkr::VERSION,
        document.bars.len(),
        source
    );

    for bar in &document.bars {
        println!(
            "bar \"{}\" edge {:?} monitor {}: left={} center={} right={} overflow={}",
            bar.settings.name,
            bar.settings.edge,
            bar.settings.monitor,
            kinds(&bar.settings.left),
            kinds(&bar.settings.center),
            kinds(&bar.settings.right),
            kinds(&bar.settings.overflow)
        );
    }

    Ok(ExitCode::SUCCESS)
}

/// The module kinds of one section, for `--print-config`.
fn kinds(modules: &[ModuleSpec]) -> String {
    if modules.is_empty() {
        return "-".to_owned();
    }

    modules
        .iter()
        .map(|module| module.kind.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

/// The `--print-menu` half: how much the shipped global-menu corpus holds.
/// It is the headless proof that `(balkr menu)` loads, which the bar itself can
/// only show on a display.
fn print_menu() -> Result<ExitCode, String> {
    let sources = match Settings::open().and_then(|settings| settings.menu_sources()) {
        Ok(sources) => sources,
        Err(error) => {
            eprintln!("balkr: {error}; no menu corpus is available");

            MenuSources::default()
        }
    };

    println!("dictionary: {}", sources.dictionary.len());
    println!("orbit: {}", sources.orbit.len());

    Ok(ExitCode::SUCCESS)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Options {
    settings: PathBuf,
    config: PathBuf,
    help: bool,
    version: bool,
    print_css: bool,
    print_config: bool,
    print_menu: bool,
}

impl Options {
    fn parse<I: Iterator<Item = String>>(arguments: I) -> Result<Self, String> {
        let runtime = runtime_directory();
        let mut options = Self {
            settings: runtime.join("bar.json"),
            config: settings::default_config_path(),
            help: false,
            version: false,
            print_css: false,
            print_config: false,
            print_menu: false,
        };
        let mut arguments = arguments;

        while let Some(argument) = arguments.next() {
            let (name, inline) = match argument.split_once('=') {
                Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
                None => (argument, None),
            };

            match name.as_str() {
                "--settings" | "--config" => {
                    let value = match inline {
                        Some(value) if !value.is_empty() => value,
                        _ => arguments
                            .next()
                            .filter(|value| !value.is_empty())
                            .ok_or_else(|| format!("'{name}' needs a path"))?,
                    };

                    match name.as_str() {
                        "--settings" => options.settings = PathBuf::from(value),
                        _ => options.config = PathBuf::from(value),
                    }
                }
                "--print-css" => options.print_css = true,
                "--print-config" => options.print_config = true,
                "--print-menu" => options.print_menu = true,
                "--help" | "-h" => options.help = true,
                "--version" | "-v" | "-V" => options.version = true,
                other => return Err(format!("unknown argument '{other}' (try --help)")),
            }
        }

        Ok(options)
    }
}

/// The default directory for a `--settings` snapshot.  A snapshot is still
/// understood for a host that writes one, and this is where such a host has
/// always put it: `$BALKR_RUNTIME_DIR`, then `$XDG_RUNTIME_DIR/balkr`, then
/// `$TMPDIR/balkr-$UID`.  A bar configured by its own Scheme does not read it.
fn runtime_directory() -> PathBuf {
    if let Some(value) = std::env::var_os("BALKR_RUNTIME_DIR") {
        return PathBuf::from(value);
    }

    if let Some(value) = std::env::var_os("XDG_RUNTIME_DIR") {
        return PathBuf::from(value).join("balkr");
    }

    let temporary = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));

    // SAFETY: `geteuid` takes no arguments and cannot fail.
    let uid = unsafe { libc::geteuid() };

    temporary.join(format!("balkr-{uid}"))
}

// ---------------------------------------------------------------------------
// The running bar
// ---------------------------------------------------------------------------

struct Surface {
    application: gtk::Application,
    settings: PathBuf,
    config: PathBuf,
    /// The Guile runtime, created once on the main thread.  `None` when Guile
    /// could not start; the bar then draws a snapshot or its default clock.
    guile: Option<Settings>,
    /// The shipped global-menu corpus, read through the same runtime.  It is
    /// replaced on every reload, so the bars built from that reload see the
    /// corpus as it is on disk now.
    menu_sources: RefCell<Rc<MenuSources>>,
    /// The overflow shelf's state, kept by this program.
    overflow: Rc<state::State>,
    /// The settings file's own watch, so a save is picked up without another
    /// program to tell the bar.  Dropping the monitor stops the watch.
    config_watch: RefCell<Option<(gtk::gio::FileMonitor, gtk::glib::SignalHandlerId)>>,
    /// The outputs' own watch.  Dropping it disconnects the display and cancels
    /// an answer that has not been delivered, so a bar that is shutting down is
    /// never told about a hotplug.
    display_watch: RefCell<Option<display::Watch>>,
    /// Whether the two application actions have been installed.  `activate`
    /// can run more than once; adding an action twice would warn.
    actions_installed: Cell<bool>,
    session: Session,
    state: RefCell<BarState>,
}

#[derive(Default)]
struct BarState {
    /// The windows of the current configuration.  Dropping one destroys the
    /// window, so a rebuild is a clear followed by a build.
    bars: Vec<BarWindow>,
    /// The configuration those windows were built from.  A screen that is
    /// plugged in or unplugged places the same bars on another output; keeping
    /// the document means that is a re-plan, not another evaluation of Scheme.
    document: Option<Document>,
}

impl Surface {
    fn new(application: gtk::Application, settings: PathBuf, config: PathBuf) -> Self {
        let guile = match Settings::open() {
            Ok(settings) => Some(settings),
            Err(error) => {
                eprintln!("balkr: {error}; a Scheme configuration cannot be read");

                None
            }
        };

        Self {
            application,
            settings,
            config,
            guile,
            menu_sources: RefCell::new(Rc::new(MenuSources::default())),
            overflow: Rc::new(state::State::load()),
            config_watch: RefCell::new(None),
            display_watch: RefCell::new(None),
            actions_installed: Cell::new(false),
            session: Session::detect(),
            state: RefCell::new(BarState::default()),
        }
    }

    fn activate(self: &Rc<Self>, _application: &gtk::Application) {
        self.install_actions();
        self.watch_display();
        self.reload();
        self.watch_config();
    }

    /// The two rows of the bar's own context menu.  "Edit settings" starts the
    /// user's editor on this program's settings file; "Reload settings" is
    /// this program's own reload.  Neither asks anyone else to do anything.
    fn install_actions(self: &Rc<Self>) {
        if self.actions_installed.replace(true) {
            return;
        }

        let edit = gtk::gio::SimpleAction::new("settings", None);
        let config = self.config.clone();

        edit.connect_activate(move |_, _| actions::open_settings(&config));
        self.application.add_action(&edit);

        let reload = gtk::gio::SimpleAction::new("reload", None);
        let surface = Rc::downgrade(self);

        reload.connect_activate(move |_, _| {
            if let Some(surface) = surface.upgrade() {
                surface.reload();
            }
        });
        self.application.add_action(&reload);
    }

    /// Reload when the settings file changes.  The watch is on the file, not on
    /// its directory: a renderer that renames a temporary file over it still
    /// lands as a change to the file itself.  The menu corpus is read again on
    /// every reload, so a save is also how an edit to `orbit.scm` or
    /// `menudict.scm` is picked up.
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
                    "balkr: cannot watch {}: {error}; a save needs a restart",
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

    /// Follow the outputs for as long as the program runs.
    ///
    /// A screen that is plugged in, unplugged, rotated, resized or rescaled is
    /// reported by the display, and [`display::Watch`] has already waited for
    /// the compositor to settle and decided the smallest thing that changed.
    /// The watch is installed before the first build so a hotplug during the
    /// first map is not missed, and only once: `activate` can run again.
    fn watch_display(self: &Rc<Self>) {
        if self.display_watch.borrow().is_some() {
            return;
        }

        let Some(display) = gtk::gdk::Display::default() else {
            return;
        };
        let weak = Rc::downgrade(self);
        let watch = display::Watch::install(&display, move |change, outputs| {
            if let Some(surface) = weak.upgrade() {
                surface.display_changed(change, outputs);
            }
        });

        *self.display_watch.borrow_mut() = Some(watch);
    }

    /// The outputs settled into a new arrangement.
    ///
    /// This runs on the main loop, never from inside a compositor's configure
    /// emission, so it is a safe place to destroy a window or resize one.  A
    /// different set of screens is a re-plan; the same screens at another
    /// extent only need their surfaces sized again, which keeps every reading's
    /// timer and its state.
    fn display_changed(&self, change: display::Change, outputs: &[display::Output]) {
        match change {
            display::Change::Same => {}
            display::Change::Geometry => {
                eprintln!(
                    "balkr: the outputs are now {}; sizing the bars again",
                    display::describe(outputs)
                );

                for bar in &self.state.borrow().bars {
                    bar.refresh_geometry();
                }
            }
            display::Change::Layout => {
                eprintln!(
                    "balkr: the outputs changed to {}; placing the bars again",
                    display::describe(outputs)
                );
                self.replan();
            }
        }
    }

    /// Place the bars again for the outputs attached now, from the
    /// configuration already read: a hotplug is about the screens, and the
    /// settings file has a watch of its own for its own changes.  A run that has
    /// not built anything yet reads the configuration as at start.
    fn replan(&self) {
        let document = self.state.borrow().document.clone();

        let Some(document) = document else {
            self.reload();

            return;
        };

        self.build(document);
    }

    /// Read the configuration and the menu corpus and build what they
    /// describe.  A file this program cannot use is reported and the bar keeps
    /// drawing what it has.
    fn reload(&self) {
        self.reload_menu_sources();

        let options = Options {
            settings: self.settings.clone(),
            config: self.config.clone(),
            help: false,
            version: false,
            print_css: false,
            print_config: false,
            print_menu: false,
        };

        match self.document(&options) {
            Ok(document) => self.build(document),
            Err(message) => eprintln!("balkr: {message}; the bar keeps what it has"),
        }
    }

    /// Read the shipped corpus again.  A corpus that cannot be read leaves the
    /// previous one in place, so a typo in a menu file does not empty the menu
    /// until the next successful reload.
    fn reload_menu_sources(&self) {
        let Some(guile) = self.guile.as_ref() else {
            // Guile could not start at all; the empty corpus is what the menu
            // module already has, and the bar still draws.
            return;
        };

        match guile.menu_sources() {
            Ok(sources) => *self.menu_sources.borrow_mut() = Rc::new(sources),
            Err(error) => eprintln!(
                "balkr: {error}; the bar uses the menu corpus it already has ({} dictionary, {} Orbit app(s))",
                self.menu_sources.borrow().dictionary.len(),
                self.menu_sources.borrow().orbit.len()
            ),
        }
    }

    /// Where this bar's settings come from: a `--settings` snapshot when there
    /// is one, the program's own Scheme otherwise, and a default clock when
    /// neither exists.  A snapshot wins, because it is a complete description
    /// written for this bar; it is not re-derived from the Scheme file.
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

    fn build(&self, mut document: Document) {
        let mut state = self.state.borrow_mut();

        state.bars.clear();

        // The shelf's state is the program's, not the file's: a bar rebuilt
        // after a save opens the way the user last left it.
        if let Some(expanded) = self.overflow.expanded() {
            for bar in &mut document.bars {
                bar.settings.overflow_expanded = expanded;
            }
        }

        // Keep what was built so a screen that is plugged in later is planned
        // again from this document rather than from a second evaluation of the
        // settings file.  A configuration that describes no bars is kept too:
        // nothing about a hotplug turns it into a configuration with bars.
        state.document = Some(document.clone());

        if document.bars.is_empty() {
            eprintln!("balkr: the configuration describes no bars; nothing to draw");

            return;
        }

        let (monitors, connectors) = monitor_snapshot();
        let settings: Vec<BarSettings> = document
            .bars
            .iter()
            .map(|bar| bar.settings.clone())
            .collect();
        let label = label(&self.settings, &document);
        let sources = Rc::clone(&self.menu_sources.borrow());
        let mut built = 0;

        for placement in plan_bars(&settings, &connectors) {
            let Some(bar) = document.bars.get(placement.bar_index) else {
                continue;
            };
            let monitor = placement_monitor(&placement, &monitors);
            let host = Rc::new(SnapshotHost::new(
                bar.clone(),
                self.session,
                Rc::clone(&sources),
                Rc::clone(&self.overflow),
                self.config.clone(),
            ));

            state.bars.push(balkr::surface::build(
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
                "balkr: none of the configuration's {} bar(s) matches the current outputs; \
                 waiting for one that does",
                document.bars.len()
            );
        }
    }
}

/// The host this program hands the bar engine: this crate's modules, the
/// shipped menu corpus and the program's own overflow state.
struct SnapshotHost {
    standard: StandardHost,
    document: BarDocument,
    /// The shelf's state, kept by this program: a click writes it, a rebuild
    /// reads it, and nothing else is asked to remember it.
    overflow: Rc<state::State>,
}

impl SnapshotHost {
    fn new(
        document: BarDocument,
        session: Session,
        menu_sources: Rc<MenuSources>,
        overflow: Rc<state::State>,
        config: PathBuf,
    ) -> Self {
        let standard = StandardHost::new(&document.settings, session)
            .with_menu_sources(menu_sources)
            .with_config(config)
            .with_widget_id(document.widget_id.clone());

        Self {
            standard,
            document,
            overflow,
        }
    }
}

impl BarHost for SnapshotHost {
    fn module(&self, spec: &ModuleSpec) -> Option<gtk::Box> {
        // The standard host is the factory: every kind this crate knows, and a
        // diagnostic for the ones it does not.
        self.standard.module(spec)
    }

    fn css(&self, bar: &BarSettings, widget_id: &str) -> String {
        // The palette, the material and the module rhythm were chosen by the
        // Scheme that built this bar, so its sheet is used as it arrived.  A
        // document that carries none gets the engine's own restrained skin
        // rather than an unstyled bar.
        if self.document.host_css.trim().is_empty() {
            return self.standard.css(bar, widget_id);
        }

        self.document.host_css.clone()
    }

    fn save_overflow(&self, expanded: bool) {
        self.overflow.set(expanded);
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
        "{config} · generation {} · balkr {}",
        document.generation,
        balkr::VERSION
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

/// Ask for SIGTERM, which a session manager (or the user's compositor) sends
/// when the session stops.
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
/// slot the handler wrote; a tenth of a second is the session's shutdown, not a
/// user-facing delay.
fn quit_on_signal(application: &gtk::Application) {
    let application = application.clone();

    gtk::glib::timeout_add_local(Duration::from_millis(100), move || {
        let signal = PENDING.swap(0, Ordering::SeqCst);

        if signal == 0 {
            return gtk::glib::ControlFlow::Continue;
        }

        eprintln!("balkr: signal {signal} received: shutting down");
        application.quit();

        gtk::glib::ControlFlow::Break
    });
}
