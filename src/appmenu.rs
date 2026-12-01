// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The leftmost key: a small system menu and a field that starts anything.
//!
//! A wall of every `.desktop` entry is not a menu.  The reader still has to
//! find the program in it, and the list grows with every package installed, so
//! the thing that was the bar's launcher ends up being the least scannable
//! widget on the bar.  This module is arranged the way macOS arranges its own
//! mark: a compact set of the session's verbs -- settings, lock, sleep,
//! restart, shut down, log out -- and a search field at the top that filters
//! the applications and the menu's own system actions as they are typed, like
//! Spotlight.  Nothing is listed until it is searched for.
//!
//! Restarting, shutting down and ending the session ask first, on a second page
//! of the same popover, because a bar misclick must not cost an unsaved
//! document.  Everything else acts at once.
//!
//! The menu's own icons are the bar's bundled set ([`crate::icons`]); the
//! results wear each application's own icon, which belongs to that application,
//! not to the bar.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::a11y;
use crate::actions;
use crate::bar::{BarSettings, ModuleSpec};
use crate::barmodule::{self, ModuleHost};
use crate::command;
use crate::desktop;
use crate::format;
use crate::icons;
use crate::menuapps;
use crate::modules::ModuleContext;
use crate::power;

const DEFAULT_TOOLTIP: &str = "Bálkr menu";
const SEARCH_HINT: &str = "Search apps and actions";
const NO_RESULTS: &str = "Nothing found";
const PAGE_MENU: &str = "menu";
const PAGE_CONFIRM: &str = "confirm";
const PAGE_ABOUT: &str = "about";
/// The width of the popover: a menu, not a window.  Results truncate rather
/// than widening it.
const MENU_WIDTH: i32 = 300;
/// The most results a search shows: a short answer, not a scroll view.
const MAX_RESULTS: usize = 8;

/// One launchable desktop entry, as a search sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Application {
    pub name: String,
    pub command: String,
    pub icon: Option<String>,
    /// The words a search may match besides the name: the entry's
    /// `GenericName` and `Keywords`.
    pub terms: Vec<String>,
}

/// Every launchable desktop entry in `directories`, in name order.  A duplicate
/// name is shown once; the first directory wins, as it does for a desktop id.
pub fn applications_in_dirs(directories: &[PathBuf]) -> Vec<Application> {
    let mut applications = Vec::new();
    let mut seen = HashSet::new();

    for directory in directories {
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        let mut files = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "desktop")
            })
            .collect::<Vec<_>>();

        files.sort();

        for path in files {
            let Some(application) = application_from_path(&path) else {
                continue;
            };

            if !seen.insert(application.name.to_lowercase()) {
                continue;
            }

            applications.push(application);
        }
    }

    applications.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.name.cmp(&right.name))
    });
    applications
}

fn application_from_path(path: &Path) -> Option<Application> {
    let text = std::fs::read_to_string(path).ok()?;
    let filename = path.file_name()?.to_string_lossy();
    let entry = menuapps::parse_desktop_entry(&text, &filename)?;
    let command = menuapps::strip_field_codes(&entry.exec)?;
    let mut terms = entry.keywords.clone();

    if let Some(generic_name) = entry.generic_name.clone() {
        terms.push(generic_name);
    }

    Some(Application {
        name: entry.name,
        command,
        icon: entry.icon,
        terms,
    })
}

/// How well `application` answers `query`, lower being a better answer, and
/// `None` not an answer at all.
///
/// The name is judged first, then the words an entry publishes for launchers,
/// and the command last: typing `fire` should put Firefox above anything whose
/// executable happens to contain those letters.
pub fn rank(application: &Application, query: &str) -> Option<u8> {
    let query = query.trim().to_lowercase();

    if query.is_empty() {
        return None;
    }

    let name = application.name.to_lowercase();

    if name.starts_with(&query) {
        return Some(0);
    }

    if name.contains(&query) {
        return Some(1);
    }

    let terms = || application.terms.iter().map(|term| term.to_lowercase());

    if terms().any(|term| term.starts_with(&query)) {
        return Some(2);
    }

    if terms().any(|term| term.contains(&query)) {
        return Some(3);
    }

    if application.command.to_lowercase().contains(&query) {
        return Some(4);
    }

    None
}

/// The best `limit` answers to `query`, best first.  An empty query is not a
/// search and lists nothing.
pub fn search_applications(
    applications: &[Application],
    query: &str,
    limit: usize,
) -> Vec<Application> {
    search_with_actions(applications, &[], query, limit)
}

/// The best answers to `query` across the desktop entries and the menu's own
/// system actions, best first and with a name shown once.
///
/// The system actions sit beside the applications rather than in a second
/// search: typing `term` should find the terminal whether the desktop entry
/// exists or the bar is opening the one the session already uses.
pub fn search_with_actions(
    applications: &[Application],
    actions: &[Application],
    query: &str,
    limit: usize,
) -> Vec<Application> {
    if limit == 0 {
        return Vec::new();
    }

    let mut matches = applications
        .iter()
        .chain(actions)
        .filter_map(|application| rank(application, query).map(|rank| (rank, application)))
        .collect::<Vec<_>>();

    matches.sort_by(|(left_rank, left), (right_rank, right)| {
        left_rank.cmp(right_rank).then_with(|| {
            left.name
                .to_lowercase()
                .cmp(&right.name.to_lowercase())
                .then_with(|| left.name.cmp(&right.name))
        })
    });

    let mut seen = HashSet::new();
    let mut found = Vec::new();

    for (_, application) in matches {
        if !seen.insert(application.name.to_lowercase()) {
            continue;
        }

        found.push(application.clone());

        if found.len() == limit {
            break;
        }
    }

    found
}

/// The bar's own system actions, searched beside the applications.
///
/// These are the entries a desktop's system menu has and a launcher search
/// usually hides: the two settings files, the network and Bluetooth panels,
/// the home folder, a terminal, the system monitor and the software centre.
/// They are searchable, not an always-visible list, and they use the same
/// program chains as the readings' clicks.
pub fn builtin_actions(config: &Path) -> Vec<Application> {
    let actions = [
        (
            "Bálkr Settings",
            actions::settings_line(config),
            icons::SETTINGS,
            &["balkr", "settings", "configuration", "preferences"][..],
        ),
        (
            "System Settings",
            actions::SYSTEM_SETTINGS_COMMAND.to_owned(),
            icons::SYSTEM_SETTINGS,
            &[
                "settings",
                "control center",
                "desktop",
                "display",
                "sound",
                "power",
            ][..],
        ),
        (
            "Network Settings",
            actions::NETWORK_COMMAND.to_owned(),
            icons::WIFI_OFF,
            &["network", "wifi", "wi-fi", "connections", "internet"][..],
        ),
        (
            "Bluetooth Settings",
            actions::BLUETOOTH_COMMAND.to_owned(),
            icons::BLUETOOTH,
            &["bluetooth", "devices", "pair"][..],
        ),
        (
            "Home Folder",
            actions::HOME_COMMAND.to_owned(),
            icons::HOME,
            &["files", "file manager", "home", "documents"][..],
        ),
        (
            "Terminal",
            actions::TERMINAL_COMMAND.to_owned(),
            icons::TERMINAL,
            &["shell", "console", "command line"][..],
        ),
        (
            "System Monitor",
            actions::SYSTEM_MONITOR_COMMAND.to_owned(),
            icons::SYSTEM_MONITOR,
            &["activity", "processes", "task manager", "resources"][..],
        ),
        (
            "Software",
            actions::SOFTWARE_COMMAND.to_owned(),
            icons::SOFTWARE,
            &["app store", "package manager", "updates", "install"][..],
        ),
        (
            "Lock Screen",
            power::Action::Lock.command().to_owned(),
            icons::LOCK,
            &["lock", "security", "session"][..],
        ),
        (
            "Sleep",
            power::Action::Suspend.command().to_owned(),
            icons::SLEEP,
            &["sleep", "suspend", "power"][..],
        ),
    ];

    actions
        .into_iter()
        .map(|(name, command, icon, terms)| Application {
            name: name.to_owned(),
            command,
            icon: Some(icon.to_owned()),
            terms: terms.iter().map(|term| (*term).to_owned()).collect(),
        })
        .collect()
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    // The search field's leading mark is a bundled icon too; make the theme
    // known before any widget looks a name up.
    icons::install();

    let module = module.clone();
    let (root, host) = ModuleHost::new(&module, 0, context.spacing, context.icon_font.as_deref());

    let button = gtk::MenuButton::new();

    let tooltip = module
        .text("tooltip")
        .unwrap_or_else(|| DEFAULT_TOOLTIP.to_owned());

    button.set_has_frame(false);
    button.add_css_class("flat");
    button.add_css_class("whelk-start-button");
    button.set_child(Some(&start_child(&module, context)));
    button.set_valign(gtk::Align::Center);
    button.set_tooltip_text(Some(&tooltip));
    a11y::describe(&button, "start", "", Some(&tooltip), true);

    let applications = Rc::new(applications_in_dirs(&desktop::desktop_dirs()));
    let system_actions = Rc::new(builtin_actions(&context.config));
    let popover = gtk::Popover::new();

    popover.add_css_class("whelk-start-popover");
    popover.set_has_arrow(false);
    popover.set_size_request(MENU_WIDTH, -1);

    let stack = gtk::Stack::new();

    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_transition_duration(120);
    // The question is a short page, and a homogeneous stack would keep the
    // menu's full height for it, leaving a blank panel under two lines.
    stack.set_vhomogeneous(false);

    let page = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let search = gtk::Entry::new();
    let results = gtk::Box::new(gtk::Orientation::Vertical, 1);
    let results_scroller = gtk::ScrolledWindow::new();
    let divider = gtk::Separator::new(gtk::Orientation::Horizontal);

    page.add_css_class("whelk-menu");
    page.add_css_class("whelk-start-page");
    search.set_placeholder_text(Some(SEARCH_HINT));
    search.set_icon_from_icon_name(gtk::EntryIconPosition::Primary, Some(icons::SEARCH));
    search.add_css_class("whelk-start-search");
    search.set_width_chars(18);
    results.add_css_class("whelk-start-results");
    results_scroller.add_css_class("whelk-start-results-scroll");
    results_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    results_scroller.set_propagate_natural_height(true);
    results_scroller.set_max_content_height(6 * 30);
    results_scroller.set_child(Some(&results));
    results_scroller.set_visible(false);
    divider.add_css_class("whelk-start-divider");
    divider.set_visible(false);
    page.append(&search);
    page.append(&results_scroller);
    page.append(&divider);

    stack.add_named(&page, Some(PAGE_MENU));
    popover.set_child(Some(&stack));

    let selected = Rc::new(Cell::new(0usize));
    let matches = Rc::new(RefCell::new(Vec::<Application>::new()));
    let launch: Rc<dyn Fn(Application)> = {
        let popover = popover.clone();

        Rc::new(move |application: Application| {
            command::spawn(&application.command);
            // The hide handler clears the field and rebuilds the list, so the
            // row that was clicked is not removed inside its own handler.
            popover.popdown();
        })
    };
    let refresh: Rc<dyn Fn()> = {
        let search = search.clone();
        let results = results.clone();
        let results_scroller = results_scroller.clone();
        let divider = divider.clone();
        let selected = Rc::clone(&selected);
        let matches = Rc::clone(&matches);
        let applications = Rc::clone(&applications);
        let system_actions = Rc::clone(&system_actions);
        let launch = Rc::clone(&launch);

        Rc::new(move || {
            let query = search.text().to_string();
            let found = search_with_actions(&applications, &system_actions, &query, MAX_RESULTS);

            selected.set(0);
            fill_results(
                &results,
                &results_scroller,
                &divider,
                &found,
                &query,
                &launch,
            );
            highlight(&results, 0);
            results_scroller.vadjustment().set_value(0.0);
            *matches.borrow_mut() = found;
        })
    };

    {
        let refresh = Rc::clone(&refresh);

        search.connect_changed(move |_| refresh());
    }

    // The key controller sits on the popover, not the field: it sees every key
    // while the menu is open, whichever child holds focus, and it sees them
    // first, so an arrow moves the result list instead of a text cursor.
    let keys = gtk::EventControllerKey::new();

    keys.set_propagation_phase(gtk::PropagationPhase::Capture);

    {
        let search = search.clone();
        let popover = popover.clone();
        let stack = stack.clone();
        let results = results.clone();
        let results_scroller = results_scroller.clone();
        let matches = Rc::clone(&matches);
        let selected = Rc::clone(&selected);

        keys.connect_key_pressed(move |_, key, _, _| match key {
            gtk::gdk::Key::Down | gtk::gdk::Key::Up => {
                if stack.visible_child_name().as_deref() != Some(PAGE_MENU) {
                    return gtk::glib::Propagation::Proceed;
                }

                let direction = if key == gtk::gdk::Key::Down { 1 } else { -1 };

                move_selection(&matches, &results, &results_scroller, &selected, direction);
                gtk::glib::Propagation::Stop
            }
            gtk::gdk::Key::Escape => {
                if stack
                    .visible_child_name()
                    .is_some_and(|page| page != PAGE_MENU)
                {
                    // A question or the About page steps back to the menu;
                    // closing the menu itself is a second Escape.
                    stack.set_visible_child_name(PAGE_MENU);
                    search.grab_focus();
                } else if search.text().is_empty() {
                    popover.popdown();
                } else {
                    search.set_text("");
                }

                gtk::glib::Propagation::Stop
            }
            _ => gtk::glib::Propagation::Proceed,
        });
    }
    popover.add_controller(keys);

    {
        let matches = Rc::clone(&matches);
        let selected = Rc::clone(&selected);
        let launch = Rc::clone(&launch);

        search.connect_activate(move |_| {
            let application = matches.borrow().get(selected.get()).cloned();

            if let Some(application) = application {
                launch(application);
            }
        });
    }

    // About, the two settings pages, then the session verbs, in the order
    // macOS lists its own rows.
    let about = barmodule::menu_row(icons::ABOUT, "About Bálkr");

    {
        let stack = stack.clone();
        let search = search.clone();

        about.connect_clicked(move |_| {
            show_about(&stack, &search);
        });
    }

    let settings = barmodule::menu_row(icons::SETTINGS, "Bálkr Settings…");

    settings.set_tooltip_text(Some("Edit Bálkr's settings"));

    {
        let popover = popover.clone();
        let config = context.config.clone();

        settings.connect_clicked(move |_| {
            actions::open_settings(&config);
            popover.popdown();
        });
    }

    let system_settings = barmodule::menu_row(icons::SYSTEM_SETTINGS, "System Settings…");

    system_settings.set_tooltip_text(Some("Open the desktop's settings"));

    {
        let popover = popover.clone();

        system_settings.connect_clicked(move |_| {
            actions::open_system_settings();
            popover.popdown();
        });
    }

    let lock = barmodule::menu_row(icons::LOCK, "Lock Screen");

    {
        let popover = popover.clone();

        lock.connect_clicked(move |_| {
            actions::lock();
            popover.popdown();
        });
    }

    let sleep = barmodule::menu_row(icons::SLEEP, "Sleep");

    {
        let popover = popover.clone();

        sleep.connect_clicked(move |_| {
            command::spawn(power::Action::Suspend.command());
            popover.popdown();
        });
    }

    let restart = barmodule::menu_row(icons::RESTART, "Restart…");
    let shut_down = barmodule::menu_row(icons::SHUT_DOWN, "Shut Down…");
    let log_out = barmodule::menu_row(icons::LOG_OUT, "Log Out…");

    for (row, question, detail, label, action) in [
        (
            &restart,
            "Restart the computer?",
            "Every program will be asked to quit, and the machine will come back up.",
            "Restart",
            power::Action::Restart,
        ),
        (
            &shut_down,
            "Shut down the computer?",
            "Every program will be asked to quit, and the machine will turn off.",
            "Shut Down",
            power::Action::ShutDown,
        ),
        (
            &log_out,
            "Log out of this session?",
            "Every program in this session will be asked to quit.",
            "Log Out",
            power::Action::LogOut,
        ),
    ] {
        let stack = stack.clone();
        let popover = popover.clone();
        let search = search.clone();

        row.connect_clicked(move |_| {
            show_confirm(
                &stack,
                &popover,
                &search,
                question,
                detail,
                label,
                action.command(),
            );
        });
    }

    page.append(&about);
    page.append(&settings);
    page.append(&system_settings);
    page.append(&separator());
    page.append(&lock);
    page.append(&sleep);
    page.append(&restart);
    page.append(&shut_down);
    page.append(&log_out);
    button.set_popover(Some(&popover));
    barmodule::attach_exclusive_popover(&button, &popover);
    root.append(&button);

    {
        let search = search.clone();

        popover.connect_map(move |_| {
            let search = search.clone();

            gtk::glib::idle_add_local_once(move || {
                search.grab_focus();
                search.select_region(0, -1);
            });
        });
    }

    {
        let stack = stack.clone();
        let search = search.clone();

        popover.connect_hide(move |_| {
            search.set_text("");
            stack.set_visible_child_name(PAGE_MENU);
        });
    }

    if let Some(provider) = install_css(&context.bar) {
        root.connect_destroy(move |_| {
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_remove_provider_for_display(&display, &provider);
            }
        });
    }

    drop(host);

    Some(root)
}

/// The key's own face: a bundled icon when the configuration named one (by
/// default the bar's mark), or a glyph in the bar's icon font.
fn start_child(module: &ModuleSpec, context: &ModuleContext) -> gtk::Widget {
    let value = module
        .text("icon")
        .or_else(|| module.text("label"))
        .unwrap_or_else(|| icons::START.to_owned());

    if icons::is_icon_name(&value) {
        if icons::has_icon(&value) {
            return icons::image(&value).upcast();
        }

        // The bundled theme could not be installed, or a configuration named
        // an icon this build does not carry: a word still opens the menu.
        let label = gtk::Label::new(Some("Menu"));

        label.add_css_class("whelk-start-fallback");

        return label.upcast();
    }

    let label = gtk::Label::new(None);

    label.set_markup(&format::icon_markup(&value, context.icon_font.as_deref()));

    label.upcast()
}

/// One search result.  Its icon is the application's own; a program that ships
/// none wears the bar's mark rather than a blank square.
fn result_row(application: &Application, launch: &Rc<dyn Fn(Application)>) -> gtk::Button {
    let button = gtk::Button::new();

    button.add_css_class("flat");
    button.add_css_class("whelk-menu-row");
    button.add_css_class("whelk-start-result");
    button.set_focus_on_click(false);

    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let text = gtk::Label::new(Some(&application.name));

    text.set_xalign(0.0);
    text.set_hexpand(true);
    text.set_ellipsize(gtk::pango::EllipsizeMode::End);
    content.append(&application_image(application));
    content.append(&text);
    button.set_child(Some(&content));
    button.set_tooltip_text(Some(&application.command));

    let launch = Rc::clone(launch);
    let application = application.clone();

    button.connect_clicked(move |_| launch(application.clone()));

    button
}

fn application_image(application: &Application) -> gtk::Image {
    icons::application(application.icon.as_deref())
}

/// Rebuild the result list for `query`.  An empty query shows nothing at all:
/// the menu is the session's verbs until something is searched for.
fn fill_results(
    results: &gtk::Box,
    scroller: &gtk::ScrolledWindow,
    divider: &gtk::Separator,
    found: &[Application],
    query: &str,
    launch: &Rc<dyn Fn(Application)>,
) {
    while let Some(child) = results.first_child() {
        results.remove(&child);
    }

    if query.trim().is_empty() {
        scroller.set_visible(false);
        divider.set_visible(false);

        return;
    }

    if found.is_empty() {
        let empty = gtk::Label::new(Some(NO_RESULTS));

        empty.set_xalign(0.0);
        empty.add_css_class("whelk-start-detail");
        empty.set_margin_start(8);
        empty.set_margin_end(8);
        empty.set_margin_top(4);
        empty.set_margin_bottom(4);
        results.append(&empty);
    } else {
        for application in found {
            results.append(&result_row(application, launch));
        }
    }

    scroller.set_visible(true);
    divider.set_visible(true);
}

/// Mark row `index` of the results as the one Return would start.
fn highlight(results: &gtk::Box, index: usize) {
    let mut child = results.first_child();
    let mut current = 0;

    while let Some(widget) = child {
        if widget.has_css_class("whelk-start-result") {
            if current == index {
                widget.add_css_class("selected");
            } else {
                widget.remove_css_class("selected");
            }

            current += 1;
        }

        child = widget.next_sibling();
    }
}

/// Move the highlighted result, staying inside the list, and scroll it into
/// view so Return never starts a row the reader cannot see.
fn move_selection(
    matches: &RefCell<Vec<Application>>,
    results: &gtk::Box,
    scroller: &gtk::ScrolledWindow,
    selected: &Cell<usize>,
    delta: i64,
) {
    let count = matches.borrow().len();

    if count == 0 {
        return;
    }

    let next = (selected.get().min(count - 1) as i64 + delta).clamp(0, count as i64 - 1) as usize;

    selected.set(next);
    highlight(results, next);
    reveal(results, scroller, next);
}

/// Bring row `index` into the scroller's window when the arrows walked past
/// its edge.
fn reveal(results: &gtk::Box, scroller: &gtk::ScrolledWindow, index: usize) {
    let mut child = results.first_child();
    let mut current = 0;

    while let Some(widget) = child {
        if widget.has_css_class("whelk-start-result") {
            if current == index {
                let Some(bounds) = widget.compute_bounds(results) else {
                    return;
                };
                let top = bounds.y() as f64;
                let bottom = top + bounds.height() as f64;
                let adjustment = scroller.vadjustment();
                let value = adjustment.value();
                let page = adjustment.page_size();

                if top < value {
                    adjustment.set_value(top);
                } else if bottom > value + page {
                    adjustment.set_value(bottom - page);
                }

                return;
            }

            current += 1;
        }

        child = widget.next_sibling();
    }
}

/// A second page of the same popover, for the verbs that cannot be taken back.
fn show_confirm(
    stack: &gtk::Stack,
    popover: &gtk::Popover,
    search: &gtk::Entry,
    question: &str,
    detail: &str,
    confirm_label: &str,
    command_line: &'static str,
) {
    if let Some(previous) = stack.child_by_name(PAGE_CONFIRM) {
        stack.remove(&previous);
    }

    let page = gtk::Box::new(gtk::Orientation::Vertical, 8);

    page.add_css_class("whelk-start-confirm");
    page.set_size_request(MENU_WIDTH - 12, -1);
    page.set_margin_start(8);
    page.set_margin_end(8);
    page.set_margin_top(6);
    page.set_margin_bottom(6);

    let question_label = gtk::Label::new(Some(question));
    let detail_label = gtk::Label::new(Some(detail));
    let choices = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let cancel = gtk::Button::with_label("Cancel");
    let go = gtk::Button::with_label(confirm_label);

    question_label.set_xalign(0.0);
    question_label.add_css_class("whelk-start-question");
    detail_label.set_xalign(0.0);
    detail_label.set_wrap(true);
    detail_label.set_max_width_chars(30);
    detail_label.add_css_class("whelk-start-detail");
    choices.set_halign(gtk::Align::End);
    cancel.add_css_class("flat");
    go.add_css_class("destructive-action");
    choices.append(&cancel);
    choices.append(&go);
    page.append(&question_label);
    page.append(&detail_label);
    page.append(&choices);
    stack.add_named(&page, Some(PAGE_CONFIRM));
    stack.set_visible_child_name(PAGE_CONFIRM);

    {
        let stack = stack.clone();
        let search = search.clone();

        cancel.connect_clicked(move |_| {
            stack.set_visible_child_name(PAGE_MENU);
            search.grab_focus();
        });
    }

    {
        let popover = popover.clone();

        go.connect_clicked(move |_| {
            command::spawn(command_line);
            popover.popdown();
        });
    }

    cancel.grab_focus();
}

/// The About page: the name, the version this binary carries, the licence and
/// where the project lives.  It is a page of the same popover, not a second
/// window, so the menu keeps its keyboard and its parent surface.
fn show_about(stack: &gtk::Stack, search: &gtk::Entry) {
    if let Some(previous) = stack.child_by_name(PAGE_ABOUT) {
        stack.remove(&previous);
    }

    let page = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let title = gtk::Label::new(Some("Bálkr"));
    let version = gtk::Label::new(Some(concat!("Version ", env!("CARGO_PKG_VERSION"))));
    let description = gtk::Label::new(Some(
        "A small, sharp status bar for Wayland.\nRust, GTK4 and a little Scheme.\nMIT licensed.",
    ));
    let link =
        gtk::LinkButton::with_label("https://github.com/jjba23/balkr", "github.com/jjba23/balkr");
    let close = gtk::Button::with_label("Close");

    page.add_css_class("whelk-start-about");
    page.set_size_request(MENU_WIDTH - 12, -1);
    page.set_margin_start(8);
    page.set_margin_end(8);
    page.set_margin_top(10);
    page.set_margin_bottom(10);
    title.set_xalign(0.0);
    title.add_css_class("whelk-start-question");
    version.set_xalign(0.0);
    version.add_css_class("whelk-start-detail");
    description.set_xalign(0.0);
    description.set_wrap(true);
    description.set_max_width_chars(30);
    description.add_css_class("whelk-start-detail");
    link.set_halign(gtk::Align::Start);
    close.set_halign(gtk::Align::End);
    close.add_css_class("flat");
    page.append(&title);
    page.append(&version);
    page.append(&description);
    page.append(&link);
    page.append(&close);
    stack.add_named(&page, Some(PAGE_ABOUT));
    stack.set_visible_child_name(PAGE_ABOUT);

    {
        let stack = stack.clone();
        let search = search.clone();

        close.connect_clicked(move |_| {
            stack.set_visible_child_name(PAGE_MENU);
            search.grab_focus();
        });
    }

    close.grab_focus();
}

/// A hairline between two groups of rows.
fn separator() -> gtk::Separator {
    let separator = gtk::Separator::new(gtk::Orientation::Horizontal);

    separator.add_css_class("whelk-start-divider");

    separator
}

fn install_css(bar: &BarSettings) -> Option<gtk::CssProvider> {
    let display = gtk::gdk::Display::default()?;
    let css = gtk::CssProvider::new();
    let (foreground, background) = crate::style::surface_palette(bar);
    let border = bar
        .border_color
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("alpha({foreground}, 0.18)"));
    let accent = bar
        .accent
        .as_deref()
        .filter(|value| !value.is_empty())
        .unwrap_or("#0a84ff");
    // The popover is the bar's own paper, so it carries the bar's ink itself.
    // Left to the GTK theme, its buttons and field would be painted with a
    // foreground meant for the theme's background -- dark ink on the bar's dark
    // paper, for one.  The key on the bar takes that ink, and its hover, only
    // when the configuration named a colour; without one, the theme's choice is
    // the bar's own choice too.
    let start_style = if bar.foreground.is_some() || bar.background.is_some() {
        format!(
            "menubutton.whelk-start-button > button {{\n  color: {foreground};\n  background: none;\n  box-shadow: none;\n  padding: 0 6px;\n  min-height: 0;\n}}\n\
             menubutton.whelk-start-button > button:hover {{ background-color: alpha({foreground}, 0.12); }}\n\
             menubutton.whelk-start-button > button:active,\n\
             menubutton.whelk-start-button > button:checked {{ background-color: alpha({foreground}, 0.20); }}\n"
        )
    } else {
        "menubutton.whelk-start-button > button {\n  padding: 0 6px;\n  min-height: 0;\n}\n"
            .to_owned()
    };

    css.load_from_string(&format!(
        "{start_style}\
         popover.whelk-start-popover > contents {{\n\
           padding: 6px;\n\
           color: {foreground};\n\
           background-color: {background};\n\
           border: 1px solid {border};\n\
           border-radius: 12px;\n\
         }}\n\
         .whelk-start-search {{\n\
           margin: 1px 2px 6px;\n\
           padding: 4px 8px;\n\
           min-height: 26px;\n\
           border-radius: 8px;\n\
           color: {foreground};\n\
           caret-color: {foreground};\n\
           background-color: alpha({foreground}, 0.08);\n\
           border: 1px solid alpha({foreground}, 0.12);\n\
         }}\n\
         .whelk-start-search:focus {{ border-color: {accent}; }}\n\
         .whelk-start-search > text > placeholder {{ color: alpha({foreground}, 0.55); }}\n\
         .whelk-start-popover .whelk-menu-row {{\n\
           padding: 5px 8px;\n\
           min-height: 0;\n\
           border-radius: 7px;\n\
           color: {foreground};\n\
         }}\n\
         .whelk-start-popover .whelk-menu-row:hover {{ background-color: alpha({foreground}, 0.10); }}\n\
         .whelk-start-popover .whelk-menu-row.selected {{ background-color: alpha({foreground}, 0.16); }}\n\
         .whelk-start-popover .whelk-menu-row:disabled {{ color: alpha({foreground}, 0.45); }}\n\
         .whelk-start-divider {{\n\
           min-height: 1px;\n\
           margin: 5px 6px;\n\
           background-color: alpha({foreground}, 0.12);\n\
         }}\n\
         .whelk-start-results-scroll,\n\
         .whelk-start-results-scroll > viewport {{ background: none; }}\n\
         .whelk-start-question {{ color: {foreground}; font-weight: 600; }}\n\
         .whelk-start-detail {{ color: {foreground}; opacity: 0.72; }}\n\
         .whelk-start-confirm button {{ color: {foreground}; min-height: 0; }}\n\
         .whelk-start-confirm button.destructive-action {{ color: #ffffff; }}\n\
         .whelk-start-fallback {{ color: {foreground}; font-weight: 600; }}\n"
    ));
    gtk::style_context_add_provider_for_display(
        &display,
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    Some(css)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn application(name: &str, terms: &[&str]) -> Application {
        Application {
            name: name.to_owned(),
            command: name.to_lowercase(),
            icon: None,
            terms: terms.iter().map(|term| (*term).to_owned()).collect(),
        }
    }

    #[test]
    fn applications_are_read_sorted_and_deduplicated() {
        let directory = tempfile::tempdir().expect("temp dir");
        let first = directory.path().join("zeta.desktop");
        let second = directory.path().join("alpha.desktop");
        let duplicate = directory.path().join("ignored.desktop");

        fs::write(
            &first,
            "[Desktop Entry]\nType=Application\nName=Zeta\nExec=zeta %u\nIcon=zeta\n",
        )
        .expect("write");
        fs::write(
            &second,
            "[Desktop Entry]\nType=Application\nName=Alpha\nGenericName=Text Editor\n\
             Keywords=write;edit;\nExec=alpha\n",
        )
        .expect("write");
        fs::write(
            &duplicate,
            "[Desktop Entry]\nType=Application\nName=Alpha\nExec=elsewhere\n",
        )
        .expect("write");

        let applications = applications_in_dirs(&[directory.path().to_path_buf()]);

        assert_eq!(
            applications,
            vec![
                Application {
                    name: "Alpha".to_owned(),
                    command: "alpha".to_owned(),
                    icon: None,
                    terms: vec![
                        "write".to_owned(),
                        "edit".to_owned(),
                        "Text Editor".to_owned()
                    ],
                },
                Application {
                    name: "Zeta".to_owned(),
                    command: "zeta".to_owned(),
                    icon: Some("zeta".to_owned()),
                    terms: Vec::new(),
                },
            ]
        );
    }

    #[test]
    fn the_name_answers_before_the_words_and_the_command() {
        let applications = vec![
            application("Firefox", &["Web Browser", "navigate"]),
            application("Profile Editor", &["fire"]),
            application("Ember", &["campfire"]),
        ];

        let found = search_applications(&applications, "fire", MAX_RESULTS);

        assert_eq!(
            found
                .iter()
                .map(|application| application.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Firefox", "Profile Editor", "Ember"]
        );
    }

    #[test]
    fn an_empty_query_lists_nothing() {
        let applications = vec![application("Firefox", &[])];

        assert!(search_applications(&applications, "", MAX_RESULTS).is_empty());
        assert!(search_applications(&applications, "   ", MAX_RESULTS).is_empty());
    }

    #[test]
    fn a_search_stops_at_its_limit() {
        let applications = (0..20)
            .map(|index| application(&format!("App {index:02}"), &[]))
            .collect::<Vec<_>>();

        assert_eq!(search_applications(&applications, "app", 5).len(), 5);
        assert!(search_applications(&applications, "app", 0).is_empty());
    }

    #[test]
    fn the_system_actions_are_searchable_with_the_applications() {
        let actions = builtin_actions(Path::new("/home/me/.config/balkr/settings.scm"));

        for (query, expected) in [
            ("system set", "System Settings"),
            ("terminal", "Terminal"),
            ("home", "Home Folder"),
            ("bluetooth", "Bluetooth Settings"),
            ("monitor", "System Monitor"),
            ("software", "Software"),
        ] {
            let found = search_with_actions(&[], &actions, query, MAX_RESULTS);

            assert_eq!(
                found.first().map(|entry| entry.name.as_str()),
                Some(expected)
            );
        }

        let lock = search_with_actions(&[], &actions, "lock", MAX_RESULTS);

        assert_eq!(lock[0].name, "Lock Screen");
        assert!(lock[0].command.contains("loka --lock"));
    }

    #[test]
    fn a_name_is_shown_once_when_an_action_and_an_entry_share_it() {
        let application = application("Terminal", &[]);
        let actions = builtin_actions(Path::new("/home/me/settings.scm"));
        let found = search_with_actions(&[application], &actions, "terminal", MAX_RESULTS);

        assert_eq!(
            found
                .iter()
                .filter(|entry| entry.name == "Terminal")
                .count(),
            1
        );
    }

    #[test]
    fn a_name_that_shares_a_words_letters_still_ranks_by_its_own() {
        let firefox = application("Firefox", &[]);
        let profiler = application("Profiler", &[]);

        assert_eq!(rank(&firefox, "fox"), Some(1));
        assert_eq!(rank(&profiler, "fox"), None);
    }
}
