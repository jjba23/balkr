// balkr -- a Wayland shell written in Rust, GTK4 and GNU Guile Scheme
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The global `menu` bar module, ported from `modules/menu.c`.
//!
//! The bar shows the focused application's menus where a traditional desktop
//! keeps a menu bar.  The data comes from the first producer that answers:
//!
//! 1. `#:menu-command`, a configuration's own `Menu<TAB>Item<TAB>…` program;
//! 2. `org.gtk.Menus` on the application's bus name;
//! 3. `com.canonical.dbusmenu`, including the X11 registrar's exact object path;
//! 4. the application's accessibility tree, read through AT-SPI;
//! 5. the curated application dictionary, Orbit corpus, desktop-entry actions
//!    and the shared shortcut/window fallback.
//!
//! Every row is owned Rust data ([`crate::menubar`]); the GTK layer only turns a
//! row into a button and switches between the top-level menus.  The D-Bus calls
//! are asynchronous and carry a generation token, so an answer for the previous
//! application can never replace the current application's menu.  AT-SPI runs
//! on its own worker thread and follows accessibility object events.
//!
//! Production is followed live: `org.gtk.Menus.Changed` and DBusMenu
//! `LayoutUpdated`/`ItemsPropertiesUpdated` cost one debounced re-read, and a
//! tree identical to the one on screen is not rebuilt.  What that decision is
//! is [`crate::menuwatch`]; this module owns the subscriptions and the reads.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::gio;
use gtk::glib;
use gtk::glib::prelude::*;
use gtk::prelude::*;
use gtk4 as gtk;

use crate::atspi;
use crate::bar::{BarSettings, ModuleSpec};
use crate::barmodule::{self, ModuleHost};
use crate::chord::ChordStyle;
use crate::command;
use crate::menuapps::{self, MenuSources};
use crate::menubar::{self, Menu, MenuAction, MenuEntry};
use crate::menuprobe;
use crate::menusearch;
use crate::menuwatch;
use crate::modules::ModuleContext;
use crate::session::{self, FocusedPaths, Session, WindowActions};
use crate::sources;
use crate::style;
use crate::windowactions;

pub const DEFAULT_INTERVAL_SECONDS: u32 = 1;
const START_TIMEOUT_MS: i32 = 1500;
const REGISTRAR_TIMEOUT_MS: i32 = 1200;
const LAYOUT_TIMEOUT_MS: i32 = 1500;

/// One top-level menu on the bar.  The entries are kept beside the button so
/// the overflow menu can offer a menu that no longer fits.
#[derive(Clone)]
struct TopMenu {
    button: gtk::MenuButton,
    label: String,
    entries: Vec<MenuEntry>,
}

struct MenuState {
    row: gtk::Box,
    /// The module root, which is the direct child of the bar's start row.
    /// Fitting measures the row's siblings from here.  It is weak because the
    /// host callback owns this state: a strong root here would keep the module
    /// alive after its bar is gone.
    root: glib::WeakRef<gtk::Box>,
    session: Session,
    show_shortcuts: bool,
    show_app_name: bool,
    style: ChordStyle,
    shortcut_tool: Option<String>,
    menu_command: Option<String>,
    sources: Rc<MenuSources>,
    command_timeout: Duration,
    bus: Option<gio::DBusConnection>,
    app_id: String,
    paths: FocusedPaths,
    pid: i32,
    app_name: String,
    actions: WindowActions,
    /// The focused application's desktop entry, when one was found: the
    /// application menu reads its declared startup actions from it.
    desktop: Option<menuapps::DesktopEntry>,
    menus: Vec<Menu>,
    rows: Vec<TopMenu>,
    buttons: Vec<gtk::MenuButton>,
    /// The chevron that holds the top-level menus which did not fit.  It is
    /// rebuilt with every render and shown only while something is hidden.
    more: Option<gtk::MenuButton>,
    /// The bar's CSS inset, so the fit subtracts the same padding the bar does.
    padding: i32,
    /// The CSS class every popover of this bar carries.  Popovers are separate
    /// toplevels, so the bar's window id cannot reach them.
    scope: String,
    /// The `#:menu-command` child.  Keeping the handle is what makes the
    /// deadline real: dropping a `CommandHandle` cancels its child.
    script: RefCell<Option<command::CommandHandle>>,
    /// The accessibility producer, when the protocol producers found nothing.
    /// Dropping the watch stops its worker.
    atspi: Option<atspi::Watch>,
    /// The live follow-up to the protocol producer that answered.  Dropping it
    /// unsubscribes the change signal and ends an `org.gtk.Menus` group.
    watch: Option<Watch>,
    generation: u64,
    initialized: bool,
}

impl MenuState {
    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    fn clear_row(&mut self) {
        while let Some(child) = self.row.first_child() {
            self.row.remove(&child);
        }

        self.buttons.clear();
        self.rows.clear();
        self.more = None;
    }

    fn close_menus(&self) {
        for button in &self.buttons {
            button.popdown();
        }

        if let Some(more) = &self.more {
            more.popdown();
        }
    }

    fn current_generation(&self, generation: u64) -> bool {
        self.generation == generation
    }
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let session = context.session;
    let show_shortcuts = module
        .boolean("shortcuts?")
        .or_else(|| module.boolean("shortcuts"))
        .unwrap_or(true);
    let show_app_name = module
        .boolean("app-name?")
        .or_else(|| module.boolean("app-name"))
        .unwrap_or(true);
    let chord_style = ChordStyle::from_name(module.text("accelerator-style").as_deref());
    let shortcut_tool = match module.text("shortcut-tool") {
        Some(requested) if !requested.is_empty() => session::program_in_path(&requested),
        _ => session.shortcut_tool(),
    };
    let menu_command = module
        .text("menu-command")
        .filter(|value| !value.is_empty());
    let (root, host) = ModuleHost::new(
        module,
        DEFAULT_INTERVAL_SECONDS,
        context.spacing,
        context.icon_font.as_deref(),
    );
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let command_timeout = host.settings().command_timeout;
    let bus = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>).ok();

    row.add_css_class("whelk-menu-bar");
    row.set_visible(false);
    root.append(&row);

    let state = Rc::new(RefCell::new(MenuState {
        row: row.clone(),
        root: root.downgrade(),
        session,
        show_shortcuts,
        show_app_name,
        style: chord_style,
        shortcut_tool,
        menu_command,
        sources: Rc::clone(&context.menu_sources),
        command_timeout,
        bus,
        app_id: String::new(),
        paths: FocusedPaths::default(),
        pid: 0,
        app_name: String::new(),
        actions: WindowActions::default(),
        desktop: None,
        menus: Vec::new(),
        rows: Vec::new(),
        buttons: Vec::new(),
        more: None,
        padding: context.bar.padding.max(0),
        scope: popover_scope(&context.widget_id),
        script: RefCell::new(None),
        atspi: None,
        watch: None,
        generation: 0,
        initialized: false,
    }));

    if let Some(provider) = install_css(&context.bar, &context.widget_id) {
        root.connect_destroy(move |_| {
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_remove_provider_for_display(&display, &provider);
            }
        });
    }

    let update_state = Rc::clone(&state);

    host.start(move |host| update(host, &update_state, session));

    // The bar is allocated by the compositor, so the row learns its real width
    // only after it is mapped; it then refits on every surface resize.  The
    // centre and end rows are watched too: the right row folding is exactly the
    // event that gives the menus more room (or takes it away).
    let mapped = Rc::new(Cell::new(false));
    let fit_state = Rc::downgrade(&state);

    root.connect_map(move |root| {
        if mapped.replace(true) {
            return;
        }

        let Some(state) = fit_state.upgrade() else {
            return;
        };

        if let Some(bar) = root
            .ancestor(gtk::CenterBox::static_type())
            .and_downcast::<gtk::CenterBox>()
        {
            for sibling in [bar.center_widget(), bar.end_widget()]
                .into_iter()
                .flatten()
            {
                let weak = Rc::downgrade(&state);

                sibling.connect_notify_local(Some("width"), move |_, _| {
                    if let Some(state) = weak.upgrade() {
                        fit_row(&state);
                    }
                });
            }
        }

        if let Some(surface) = root
            .ancestor(gtk::ApplicationWindow::static_type())
            .and_downcast::<gtk::ApplicationWindow>()
            .and_then(|window| window.surface())
        {
            let weak = Rc::downgrade(&state);

            surface.connect_width_notify(move |_| {
                if let Some(state) = weak.upgrade() {
                    fit_row(&state);
                }
            });
        }

        // Map happens before the first allocation; one short turn later the
        // widths exist, and the same fit runs when a menu rebuilds.
        let weak = Rc::downgrade(&state);

        glib::timeout_add_local_once(Duration::from_millis(100), move || {
            if let Some(state) = weak.upgrade() {
                fit_row(&state);
            }
        });
    });

    Some(root)
}

fn update(host: &ModuleHost, state: &Rc<RefCell<MenuState>>, session: Session) {
    if !host.is_alive() {
        return;
    }

    let Some(command_line) = session.focused_window_command() else {
        // No query verb (River, plain Wayland): there is still a fallback
        // application menu and the user's own `#:menu-command`.
        show_fallback_menu_if_uninitialized(state);

        return;
    };
    let state = Rc::clone(state);

    host.run_command(&command_line, move |text| {
        let Some(text) = text else {
            show_fallback_menu_if_uninitialized(&state);

            return;
        };

        on_focused_window(&state, &text);
    });
}

fn on_focused_window(state: &Rc<RefCell<MenuState>>, text: &str) {
    let session = state.borrow().session;
    let Some(window) = session.parse_focused(text) else {
        show_fallback_menu_if_uninitialized(state);

        return;
    };
    let paths = session.parse_focused_paths(text);
    let pid = session.focused_pid(text);

    if state.borrow().initialized
        && state.borrow().app_id == window.app_id
        && state.borrow().paths == paths
        && state.borrow().pid == pid
    {
        return;
    }

    rebuild(state, &window.app_id, paths, pid);
}

/// Put the fallback menu on the bar when no application has been shown yet.
///
/// An empty answer is not the same thing as a different application: the
/// compositor reports no focused window while the desktop, the overview or one
/// of balkr's own surfaces holds the keyboard -- which is exactly the case
/// while the user is clicking one of these menus.  Rebuilding there would
/// replace the application's menus with the fallback and destroy the popover
/// that opened in the first place, so the row is left alone; the next answer
/// that names a window updates it.
fn show_fallback_menu_if_uninitialized(state: &Rc<RefCell<MenuState>>) {
    if !state.borrow().initialized {
        rebuild(state, "", FocusedPaths::default(), 0);
    }
}

fn rebuild(state: &Rc<RefCell<MenuState>>, app_id: &str, paths: FocusedPaths, pid: i32) {
    let (generation, menu_command) = {
        let mut state = state.borrow_mut();

        state.invalidate();
        state.initialized = true;
        state.script.take();
        state.atspi.take();
        state.watch.take();
        state.app_id = app_id.to_owned();
        state.paths = paths;
        state.pid = pid;
        state.actions = state.session.window_actions();

        let desktop = menuapps::desktop_entry_for_app_id(app_id);
        let built = menuapps::build_menus(
            &state.sources,
            app_id,
            desktop.as_ref(),
            &state.actions,
            state.shortcut_tool.as_deref(),
            state.show_shortcuts,
            state.style,
        );

        state.app_name = built.app_name;
        state.menus = built.menus;
        state.desktop = desktop;
        (state.generation, state.menu_command.clone())
    };

    render(state);

    if let Some(command_line) = menu_command {
        start_script(state, &command_line, generation);

        return;
    }

    probe_gtk(state, generation);
}

fn render(state: &Rc<RefCell<MenuState>>) {
    let (menus, help, app_name, actions, desktop, show_app_name) = {
        let mut menu_state = state.borrow_mut();

        menu_state.close_menus();
        menu_state.clear_row();

        let context = menusearch::ActionContext {
            bus_name: menu_state
                .paths
                .bus_name
                .clone()
                .filter(|name| gio::dbus_is_name(name))
                .or_else(|| {
                    gio::dbus_is_name(&menu_state.app_id).then(|| menu_state.app_id.clone())
                }),
            app_path: menu_state
                .paths
                .app_path
                .clone()
                .filter(|path| glib::Variant::is_object_path(path))
                .or_else(|| app_path_for(&menu_state.app_id)),
        };
        let menus = menu_state.menus.clone();
        let app_name = menu_state.app_name.clone();
        // Help is a menu of the bar, so the launcher's menu search finds its
        // rows too.
        let help = menuapps::help_menu(&menus);
        let mut searchable = menus.clone();

        if let Some(help) = &help {
            searchable.push(help.clone());
        }

        menusearch::publish(menusearch::flatten(&app_name, &context, &searchable));

        (
            menus,
            help,
            app_name,
            menu_state.actions.clone(),
            menu_state.desktop.clone(),
            menu_state.show_app_name,
        )
    };

    // The application menu is built from whatever menus are on screen now, so a
    // producer that answers after the desktop lookup (GTK's app menu, DBusMenu,
    // AT-SPI, a menu command) still lends its About and Preferences rows.
    let application = menuapps::application_menu(&app_name, &menus, desktop.as_ref(), &actions);

    if show_app_name && !app_name.is_empty() && MenuEntry::has_items(&application.entries) {
        add_top_button(state, &application, "whelk-menu-app-button", &app_name);
    }

    // A menu with no label is a producer's placeholder, not a menu: it gets no
    // button, and its rows are not a menu the user can open.
    for menu in menus
        .iter()
        .filter(|menu| !menu.entries.is_empty() && !menu.label.trim().is_empty())
    {
        add_top_button(state, menu, "whelk-menu-button", &menu.label);
    }

    // Help is the last menu, where the platform this bar follows keeps it: the
    // application's own help row when it publishes one but no Help menu.
    if let Some(help) = &help {
        add_top_button(state, help, "whelk-menu-button", "Help");
    }

    let more = gtk::MenuButton::new();
    let more_label = gtk::Label::new(Some("»"));
    let more_popover = menu_popover(state);

    more.set_has_frame(false);
    more.set_child(Some(&more_label));
    more.add_css_class("flat");
    more.add_css_class("whelk-menu-more");
    more.set_tooltip_text(Some("More menus"));
    attach_keys(&more_popover, state);
    more.set_popover(Some(&more_popover));
    barmodule::attach_exclusive_popover(&more, &more_popover);

    more_popover.connect_map(|popover| {
        let popover = popover.clone();

        glib::idle_add_local_once(move || focus_first(&popover));
    });

    let (row, visible) = {
        let mut menu_state = state.borrow_mut();

        menu_state.more = Some(more.clone());
        (menu_state.row.clone(), !menu_state.rows.is_empty())
    };

    // Appending to a mapped row and showing it map its children right here,
    // and a menu button's map handler reads the state.  Neither widget call
    // may run while the state is mutably borrowed, or that handler panics with
    // "RefCell already mutably borrowed".
    row.append(&more);
    row.set_visible(visible);

    // A rebuild replaces every button, so the fit has to run again; the
    // allocation itself may already be there.
    let weak = Rc::downgrade(state);

    glib::timeout_add_local_once(Duration::from_millis(60), move || {
        if let Some(state) = weak.upgrade() {
            fit_row(&state);
        }
    });
}

/// A popover that wears this bar's menu paper.  The scoped class is the only
/// handle a stylesheet has on a toplevel that is not a child of the bar.
fn menu_popover(state: &Rc<RefCell<MenuState>>) -> gtk::Popover {
    let popover = gtk::Popover::new();

    popover.add_css_class(&state.borrow().scope);
    popover.set_has_arrow(false);

    popover
}

fn add_top_button(state: &Rc<RefCell<MenuState>>, menu: &Menu, css_class: &str, label_text: &str) {
    let button = gtk::MenuButton::new();
    let label = gtk::Label::new(Some(label_text));
    let popover = menu_popover(state);

    button.set_has_frame(false);
    button.set_child(Some(&label));
    button.add_css_class("flat");
    button.add_css_class(css_class);

    label.set_ellipsize(gtk::pango::EllipsizeMode::End);

    if css_class == "whelk-menu-app-button" {
        label.set_max_width_chars(22);
    } else {
        // A producer can name a menu with a whole sentence; the overflow menu
        // still offers it in full, but the bar gets a bounded button.
        label.set_max_width_chars(24);
    }

    fill_popover(state, &popover, &menu.entries);
    attach_keys(&popover, state);
    button.set_popover(Some(&popover));
    // The bar has one grabbing popup at a time: a menu opened on top of the
    // start menu or a tray menu would be refused, so the others go first.
    barmodule::attach_exclusive_popover(&button, &popover);

    let map_button = Rc::downgrade(state);

    popover.connect_map(|popover| {
        // A popover's children exist but are not laid out at map time; wait one
        // main-loop turn before moving keyboard focus into the first row.
        let popover = popover.clone();

        glib::idle_add_local_once(move || focus_first(&popover));
    });
    button.connect_map(move |button| {
        if let Some(state) = map_button.upgrade() {
            let any_open = state
                .borrow()
                .buttons
                .iter()
                .any(|button| button.is_active());

            if any_open && !button.is_active() {
                barmodule::close_popovers(None);
                button.popup();
            }
        }
    });

    let weak = Rc::downgrade(state);
    let motion = gtk::EventControllerMotion::new();
    let motion_button = button.clone();

    motion.connect_enter(move |_, _, _| {
        let Some(state) = weak.upgrade() else {
            return;
        };
        let any_open = state
            .borrow()
            .buttons
            .iter()
            .any(|button| button.is_active());

        if any_open && !motion_button.is_active() {
            // The menu bar follows the pointer: leaving one menu for another
            // opens the other, and the one it left is dismissed first.
            barmodule::close_popovers(None);
            motion_button.popup();
        }
    });
    button.add_controller(motion);

    let row = {
        let mut menu_state = state.borrow_mut();

        menu_state.rows.push(TopMenu {
            button: button.clone(),
            label: label_text.to_owned(),
            entries: menu.entries.clone(),
        });
        menu_state.buttons.push(button.clone());
        menu_state.row.clone()
    };

    // The append maps the button when the row is already on screen, so it has
    // to happen after the borrow above is released.
    row.append(&button);
}

/// How many top-level buttons fit before the overflow chevron.
///
/// `widths` are in row order.  The whole row is kept when it fits; otherwise
/// the longest prefix that leaves room for the chevron is kept.  Zero means
/// even the first menu goes into the overflow -- the chevron itself is the row.
pub fn visible_prefix(widths: &[i32], spacing: i32, available: i32, overflow: i32) -> usize {
    let count = widths.len();

    if count == 0 {
        return 0;
    }

    let spacing = spacing.max(0);
    let whole = widths.iter().copied().sum::<i32>() + spacing * (count as i32 - 1);

    if whole <= available {
        return count;
    }

    let mut kept = 0;
    let mut prefix = 0;

    for candidate in 0..count {
        if candidate > 0 {
            prefix += widths[candidate - 1];
        }

        // The gaps are the ones between the kept buttons plus the one before
        // the chevron.
        let total = prefix + spacing * candidate as i32 + overflow;

        if total <= available {
            kept = candidate;
        }
    }

    kept
}

fn natural_width(widget: &gtk::Widget) -> i32 {
    let (_, natural, _, _) = widget.measure(gtk::Orientation::Horizontal, -1);

    natural.max(0)
}

fn top_width(menu: &TopMenu) -> i32 {
    let measured = natural_width(menu.button.upcast_ref::<gtk::Widget>());

    if measured > 0 {
        return measured;
    }

    // A hidden button can report no natural width on some GTK versions; fall
    // back to the label's length so a narrow bar does not suddenly show a row
    // that does not fit.
    (menu.label.chars().count() as i32 * 8 + 20).min(220)
}

/// Keep as many top-level menus as the bar can hold and put the rest behind
/// the chevron.  The app menu is first in row order, so it is the first one
/// kept; when even it does not fit, the chevron carries it too.
fn fit_row(state: &Rc<RefCell<MenuState>>) {
    let (root, row, rows, more, padding) = {
        let state = state.borrow();

        (
            state.root.upgrade(),
            state.row.clone(),
            state.rows.clone(),
            state.more.clone(),
            state.padding,
        )
    };
    let (Some(root), Some(more)) = (root, more) else {
        return;
    };

    if rows.is_empty() {
        row.set_visible(false);

        return;
    }

    let Some(bar) = root
        .ancestor(gtk::CenterBox::static_type())
        .and_downcast::<gtk::CenterBox>()
    else {
        return;
    };
    let width = bar.width();

    // No allocation yet: leave the row whole rather than hiding everything.
    if width <= 1 {
        return;
    }

    let mut used = 2 * padding.max(0) + 16;

    if let Some(start) = root.parent().and_downcast::<gtk::Box>() {
        let root_widget = root.clone().upcast::<gtk::Widget>();
        let mut sibling = start.first_child();

        while let Some(widget) = sibling {
            if widget != root_widget {
                used += natural_width(&widget) + start.spacing().max(0);
            }

            sibling = widget.next_sibling();
        }
    }

    if let Some(center) = bar.center_widget() {
        used += natural_width(&center);
    }

    if let Some(end) = bar.end_widget() {
        used += natural_width(&end);
    }

    let available = (width - used).max(0);
    let widths: Vec<i32> = rows.iter().map(top_width).collect();
    let overflow = natural_width(more.upcast_ref::<gtk::Widget>()).max(26);
    let kept = visible_prefix(&widths, 2, available, overflow);

    for (index, menu) in rows.iter().enumerate() {
        if index >= kept && menu.button.is_active() {
            menu.button.popdown();
        }

        menu.button.set_visible(index < kept);
    }

    let hidden = kept < rows.len();

    if hidden {
        let entries: Vec<MenuEntry> = rows[kept..]
            .iter()
            .map(|menu| MenuEntry::Item {
                label: menu.label.clone(),
                enabled: true,
                accel: None,
                action: None,
                submenu: menu.entries.clone(),
            })
            .collect();

        if let Some(popover) = more.popover() {
            fill_popover(state, &popover, &entries);
        }

        more.set_tooltip_text(Some(&format!(
            "{} more menu{} · click to open",
            rows.len() - kept,
            if rows.len() - kept == 1 { "" } else { "s" }
        )));
        more.set_visible(true);
    } else {
        more.popdown();
        more.set_visible(false);
    }

    row.set_visible(true);
}

fn fill_popover(state: &Rc<RefCell<MenuState>>, popover: &gtk::Popover, entries: &[MenuEntry]) {
    let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);

    menu.add_css_class("whelk-menu");
    popover.set_child(Some(&menu));

    for entry in entries {
        add_entry(state, &menu, entry, popover);
    }
}

fn add_entry(
    state: &Rc<RefCell<MenuState>>,
    menu: &gtk::Box,
    entry: &MenuEntry,
    parent: &gtk::Popover,
) {
    match entry {
        MenuEntry::Separator => {
            menu.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        MenuEntry::Item {
            label,
            enabled,
            submenu,
            ..
        } if !submenu.is_empty() => {
            let button = gtk::MenuButton::new();
            let popover = menu_popover(state);

            button.set_has_frame(false);
            button.set_label(label);
            button.set_direction(gtk::ArrowType::Right);
            button.add_css_class("flat");
            button.add_css_class("whelk-menu-item");
            button.set_halign(gtk::Align::Fill);
            button.set_sensitive(*enabled);
            fill_popover(state, &popover, submenu);
            attach_keys(&popover, state);
            button.set_popover(Some(&popover));
            menu.append(&button);
        }
        MenuEntry::Item {
            label,
            enabled,
            accel,
            action,
            ..
        } => {
            let button = gtk::Button::new();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 24);

            row.set_hexpand(true);

            let text = gtk::Label::new(Some(label));

            text.set_xalign(0.0);
            text.set_hexpand(true);
            row.append(&text);

            if let Some(accel) = accel.as_deref().filter(|value| !value.is_empty()) {
                let shortcut = gtk::Label::new(Some(accel));

                shortcut.add_css_class("whelk-menu-accel");
                row.append(&shortcut);
            }

            button.set_child(Some(&row));
            button.add_css_class("flat");
            button.add_css_class("whelk-menu-item");
            button.set_halign(gtk::Align::Fill);
            button.set_has_frame(false);
            button.set_sensitive(*enabled && action.is_some());

            if let Some(action) = action.clone() {
                let weak = Rc::downgrade(state);
                let popover = parent.downgrade();

                button.connect_clicked(move |_| {
                    if let Some(popover) = popover.upgrade() {
                        popover.popdown();
                    }

                    let Some(state) = weak.upgrade() else {
                        return;
                    };
                    let action = action.clone();

                    after_popover_close(move || activate_action(&state, &action));
                });
            }

            menu.append(&button);
        }
    }
}

/// Run a chosen row's action once the popover is down and the application has
/// the keyboard again.
fn after_popover_close<F: FnOnce() + 'static>(action: F) {
    glib::timeout_add_local_once(barmodule::ACTION_GRACE, action);
}

fn activate_action(state: &Rc<RefCell<MenuState>>, action: &MenuAction) {
    match action {
        MenuAction::Command(command_line) => command::spawn(command_line),
        MenuAction::DBusMenu { service, path, id } => {
            let Some(bus) = state.borrow().bus.clone() else {
                return;
            };
            let parameters = (*id, "clicked", 0i32.to_variant(), 0u32).to_variant();

            bus.call(
                Some(service),
                path,
                "com.canonical.dbusmenu",
                "Event",
                Some(&parameters),
                None,
                gio::DBusCallFlags::NONE,
                -1,
                None::<&gio::Cancellable>,
                |_| {},
            );
        }
        MenuAction::GtkAction {
            service,
            app_path,
            name,
            target,
            window,
        } => {
            if *window {
                activate_window_action(state, service, app_path, name, target.as_deref());
            } else {
                activate_gtk_action(state, service, app_path, name, target.as_deref());
            }
        }
        MenuAction::GtkActionName(action) => {
            let Some(target) = focused_action_target(state) else {
                return;
            };
            let (prefix, name) = action
                .split_once('.')
                .filter(|(_, name)| !name.is_empty())
                .unwrap_or((action, action));

            if prefix == "win" {
                activate_window_action(state, &target.service, &target.app_path, name, None);
            } else {
                activate_gtk_action(state, &target.service, &target.app_path, name, None);
            }
        }
        MenuAction::DesktopAction { command, .. } => command::spawn(command),
        MenuAction::Atspi {
            service,
            path,
            action,
        } => atspi::activate(service, path, *action),
    }
}

/// Activate an action that lives on the application's own action group.
fn activate_gtk_action(
    state: &Rc<RefCell<MenuState>>,
    service: &str,
    path: &str,
    name: &str,
    target: Option<&str>,
) {
    let Some(bus) = state.borrow().bus.clone() else {
        return;
    };

    windowactions::activate(&bus, service, path, name, target);
}

/// Activate a `win.*` action, which lives on the focused window's action group
/// rather than on the application's.
///
/// The window path cannot be guessed: GTK exports the groups under
/// `{app_path}/window/{id}` with ids that count from 1, so the module asks the
/// application which groups it has and activates on the window it names (see
/// [`windowactions`]).  A session that names the focused window itself (X11)
/// settles which one.
fn activate_window_action(
    state: &Rc<RefCell<MenuState>>,
    service: &str,
    app_path: &str,
    name: &str,
    target: Option<&str>,
) {
    let (bus, focused) = {
        let state = state.borrow();

        (state.bus.clone(), state.paths.window_path.clone())
    };
    let Some(bus) = bus else {
        return;
    };

    windowactions::activate_on_window(&bus, service, app_path, name, target, focused.as_deref());
}

/// The service and application path an action name is resolved against.
struct ActionTarget {
    service: String,
    app_path: String,
}

fn focused_action_target(state: &Rc<RefCell<MenuState>>) -> Option<ActionTarget> {
    let state = state.borrow();
    let service = state
        .paths
        .bus_name
        .clone()
        .filter(|name| gio::dbus_is_name(name))
        .or_else(|| gio::dbus_is_name(&state.app_id).then(|| state.app_id.clone()))?;
    let app_path = state
        .paths
        .app_path
        .clone()
        .filter(|path| glib::Variant::is_object_path(path))
        .or_else(|| app_path_for(&state.app_id))?;

    Some(ActionTarget { service, app_path })
}

// ---------------------------------------------------------------------------
// The producers
// ---------------------------------------------------------------------------

fn start_script(state: &Rc<RefCell<MenuState>>, command_line: &str, generation: u64) {
    let weak = Rc::downgrade(state);
    let style = state.borrow().style;
    let timeout = state.borrow().command_timeout;
    let handle = command::run_with_timeout(command_line, timeout, move |text| {
        let Some(state) = weak.upgrade() else {
            return;
        };

        // The child is complete; releasing the handle here cannot cancel it.
        state.borrow_mut().script.take();

        let Some(text) = text else {
            return;
        };

        if !state.borrow().current_generation(generation) {
            return;
        }

        let menus = menubar::from_text(&text, style);

        if !menus.is_empty() {
            replace_menus(&state, menus);
        }
    });

    if let Some(handle) = handle
        && state.borrow().current_generation(generation)
    {
        *state.borrow_mut().script.borrow_mut() = Some(handle);
    }
}

struct Probe {
    state: Weak<RefCell<MenuState>>,
    generation: u64,
    bus: gio::DBusConnection,
    service: String,
    app_path: Option<String>,
    paths: Vec<String>,
    index: usize,
    dbus_paths: Vec<String>,
    dbus_index: usize,
    registrar_tried: bool,
    registrar_service: Option<String>,
}

fn probe_gtk(state: &Rc<RefCell<MenuState>>, generation: u64) {
    let (bus, app_id, paths) = {
        let state = state.borrow();

        (state.bus.clone(), state.app_id.clone(), state.paths.clone())
    };
    let Some(bus) = bus else {
        return;
    };
    let service = paths
        .bus_name
        .clone()
        .filter(|name| !name.is_empty())
        .or_else(|| gio::dbus_is_name(&app_id).then(|| app_id.clone()));
    let app_path = paths
        .app_path
        .clone()
        .filter(|path| glib::Variant::is_object_path(path))
        .or_else(|| app_path_for(&app_id));
    let valid_bus = service.as_deref().is_some_and(gio::dbus_is_name);

    if !valid_bus && paths.window_id == 0 {
        // A Wayland application whose id is not a bus name ("Alacritty",
        // "Freebuff") has no protocol menus, but it may still publish one to
        // AT-SPI.  Start the accessibility producer instead of giving up on
        // application menus before the fallback table.
        start_atspi(state, generation);

        return;
    }

    let order = menuprobe::order_new(Some(&paths), valid_bus, app_path.as_deref());
    let probe = Rc::new(RefCell::new(Probe {
        state: Rc::downgrade(state),
        generation,
        bus,
        service: service.unwrap_or_default(),
        app_path,
        paths: order.gtk_paths,
        index: 0,
        dbus_paths: order.dbus_paths,
        dbus_index: 0,
        registrar_tried: false,
        registrar_service: None,
    }));

    probe_gtk_next(probe);
}

fn probe_gtk_next(probe: Rc<RefCell<Probe>>) {
    let next = {
        let mut probe = probe.borrow_mut();

        if probe.index >= probe.paths.len() {
            None
        } else {
            let path = probe.paths[probe.index].clone();

            probe.index += 1;
            Some((
                probe.state.clone(),
                probe.generation,
                path,
                probe.service.clone(),
                probe.app_path.clone(),
                probe.bus.clone(),
            ))
        }
    };
    let Some((state, generation, path, service, app_path, bus)) = next else {
        probe_registrar(probe);

        return;
    };
    let Some(state) = state.upgrade() else {
        return;
    };

    if !state.borrow().current_generation(generation) {
        return;
    }

    let Some(reply_type) = glib::VariantTy::new("(a(uuaa{sv}))").ok() else {
        return;
    };
    let callback_probe = Rc::clone(&probe);
    let service = service.clone();
    let callback_service = service.clone();
    let watch_path = path.clone();
    let app_path = app_path.clone();

    bus.call(
        Some(&service),
        &path,
        "org.gtk.Menus",
        "Start",
        Some(&(vec![0u32],).to_variant()),
        Some(reply_type),
        gio::DBusCallFlags::NONE,
        START_TIMEOUT_MS,
        None::<&gio::Cancellable>,
        move |result| {
            let Ok(reply) = result else {
                probe_gtk_next(callback_probe);

                return;
            };
            let Some(state) = callback_probe.borrow().state.upgrade() else {
                return;
            };

            if !state.borrow().current_generation(generation) {
                return;
            }

            let body = reply.child_value(0);
            let menus = menubar::from_gtk(
                &body,
                &callback_service,
                app_path.as_deref(),
                state.borrow().style,
            );

            if menus.is_empty() {
                probe_gtk_next(callback_probe);
            } else {
                replace_menus(&state, menus);
                watch_gtk(&state, &callback_service, &watch_path, generation);
            }
        },
    );
}

fn probe_registrar(probe: Rc<RefCell<Probe>>) {
    let (state, generation, window_id, bus, tried) = {
        let probe = probe.borrow_mut();

        (
            probe.state.clone(),
            probe.generation,
            state_window_id(&probe),
            probe.bus.clone(),
            probe.registrar_tried,
        )
    };
    let Some(state) = state.upgrade() else {
        return;
    };

    if !state.borrow().current_generation(generation) {
        return;
    }

    if tried || window_id == 0 {
        probe_dbus_next(probe);

        return;
    }

    probe.borrow_mut().registrar_tried = true;

    let Some(reply_type) = glib::VariantTy::new("(so)").ok() else {
        return;
    };
    let callback_probe = Rc::clone(&probe);

    bus.call(
        Some("com.canonical.AppMenu.Registrar"),
        "/com/canonical/AppMenu/Registrar",
        "com.canonical.AppMenu.Registrar",
        "GetMenuForWindow",
        Some(&(window_id,).to_variant()),
        Some(reply_type),
        gio::DBusCallFlags::NONE,
        REGISTRAR_TIMEOUT_MS,
        None::<&gio::Cancellable>,
        move |result| {
            let Ok(reply) = result else {
                probe_dbus_next(callback_probe);

                return;
            };
            let Some(service) = reply
                .try_child_value(0)
                .and_then(|value| value.get::<String>())
            else {
                probe_dbus_next(callback_probe);

                return;
            };
            let Some(path) = reply
                .try_child_value(1)
                .and_then(|value| value.get::<String>())
            else {
                probe_dbus_next(callback_probe);

                return;
            };

            if !gio::dbus_is_name(&service) || !glib::Variant::is_object_path(&path) {
                probe_dbus_next(callback_probe);

                return;
            }

            {
                let mut probe = callback_probe.borrow_mut();

                menuprobe::use_registrar_path(&mut probe.dbus_paths, &path);
                probe.registrar_service = Some(service);
                probe.dbus_index = 0;
            }

            probe_dbus_next(callback_probe);
        },
    );
}

fn probe_dbus_next(probe: Rc<RefCell<Probe>>) {
    let (exhausted, service, state, generation, path, bus) = {
        let mut probe = probe.borrow_mut();

        if probe.dbus_index >= probe.dbus_paths.len() {
            (
                true,
                String::new(),
                probe.state.clone(),
                probe.generation,
                String::new(),
                probe.bus.clone(),
            )
        } else {
            let service = probe
                .registrar_service
                .clone()
                .or_else(|| (!probe.service.is_empty()).then(|| probe.service.clone()))
                .unwrap_or_default();
            let path = probe.dbus_paths[probe.dbus_index].clone();

            probe.dbus_index += 1;
            (
                false,
                service,
                probe.state.clone(),
                probe.generation,
                path,
                probe.bus.clone(),
            )
        }
    };

    if exhausted {
        start_atspi_probe(&probe);

        return;
    }

    if !gio::dbus_is_name(&service) {
        start_atspi_probe(&probe);

        return;
    }
    let Some(state) = state.upgrade() else {
        return;
    };

    if !state.borrow().current_generation(generation) {
        return;
    }

    let Some(reply_type) = glib::VariantTy::new("(u(ia{sv}av))").ok() else {
        return;
    };
    let callback_probe = Rc::clone(&probe);
    let callback_path = path.clone();
    let callback_service = service.clone();

    bus.call(
        Some(&service),
        &path,
        "com.canonical.dbusmenu",
        "GetLayout",
        Some(&(0i32, -1i32).to_variant()),
        Some(reply_type),
        gio::DBusCallFlags::NONE,
        LAYOUT_TIMEOUT_MS,
        None::<&gio::Cancellable>,
        move |result| {
            let Ok(reply) = result else {
                probe_dbus_next(callback_probe);

                return;
            };
            let Some(state) = callback_probe.borrow().state.upgrade() else {
                return;
            };

            if !state.borrow().current_generation(generation) {
                return;
            }

            let menus = menubar::from_dbusmenu(
                &reply,
                &callback_service,
                &callback_path,
                state.borrow().style,
            );

            if menus.is_empty() {
                probe_dbus_next(callback_probe);
            } else {
                replace_menus(&state, menus);
                watch_dbusmenu(&state, &callback_service, &callback_path, generation);
            }
        },
    );
}

fn start_atspi_probe(probe: &Rc<RefCell<Probe>>) {
    let (state, generation) = {
        let probe = probe.borrow();

        (probe.state.clone(), probe.generation)
    };

    let Some(state) = state.upgrade() else {
        return;
    };

    if !state.borrow().current_generation(generation) {
        return;
    }

    start_atspi(&state, generation);
}

fn start_atspi(state: &Rc<RefCell<MenuState>>, generation: u64) {
    let (app_name, pid, style) = {
        let state = state.borrow();

        if state.atspi.is_some() {
            return;
        }

        (state.app_name.clone(), state.pid, state.style)
    };
    let weak = Rc::downgrade(state);
    let Some(watch) = atspi::Watch::start(app_name, pid, style, move |menus| {
        if menus.is_empty() {
            return;
        }

        let Some(state) = weak.upgrade() else {
            return;
        };

        if !state.borrow().current_generation(generation) {
            return;
        }

        replace_menus(&state, menus);
    }) else {
        return;
    };

    let mut state = state.borrow_mut();

    if state.current_generation(generation) && state.atspi.is_none() {
        state.atspi = Some(watch);
    }
}

fn state_window_id(probe: &Probe) -> u32 {
    let state = probe.state.upgrade();

    state.map_or(0, |state| state.borrow().paths.window_id)
}

fn replace_menus(state: &Rc<RefCell<MenuState>>, menus: Vec<Menu>) {
    state.borrow_mut().menus = menus;
    render(state);
}

// ---------------------------------------------------------------------------
// Following the producer that answered
// ---------------------------------------------------------------------------

/// The live half of a producer: the change signal, the debounce it feeds and
/// the `org.gtk.Menus` group that has to be ended with it.
struct Watch {
    /// Dropping the subscription is what unsubscribes the change signal.
    _subscription: gio::SignalSubscription,
    /// The debounce timer, cancelled if the watch goes away mid-burst.
    timer: Rc<RefCell<Option<glib::SourceId>>>,
    /// The debounce state the signal and read callbacks share.
    refresh: Rc<RefCell<menuwatch::Refresh>>,
    /// The `(bus, service, path)` whose `Start` group the probe subscribed.
    /// The C watcher ends its group when it is freed; so does this one.
    end: Option<(gio::DBusConnection, String, String)>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(source) = self.timer.borrow_mut().take() {
            sources::remove(source);
        }

        if let Some((bus, service, path)) = self.end.take() {
            end_gtk_group(&bus, &service, &path);
        }
    }
}

/// `org.gtk.Menus.End` is fire-and-forget: its reply carries nothing and a
/// failure only means the application already dropped the group.
fn end_gtk_group(bus: &gio::DBusConnection, service: &str, path: &str) {
    bus.call(
        Some(service),
        path,
        "org.gtk.Menus",
        "End",
        Some(&(vec![0u32],).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        None::<&gio::Cancellable>,
        |_| {},
    );
}

fn watch_gtk(state: &Rc<RefCell<MenuState>>, service: &str, path: &str, generation: u64) {
    let Some(bus) = state.borrow().bus.clone() else {
        return;
    };
    let refresh = Rc::new(RefCell::new(menuwatch::Refresh::new(
        menuwatch::Protocol::GtkMenus,
    )));
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let weak = Rc::downgrade(state);
    let watch_service = service.to_owned();
    let watch_path = path.to_owned();

    let subscription = bus.subscribe_to_signal(
        Some(service),
        Some("org.gtk.Menus"),
        Some("Changed"),
        Some(path),
        None,
        gio::DBusSignalFlags::NONE,
        move |_signal| {
            let Some(state) = weak.upgrade() else {
                return;
            };

            on_signal(
                &state,
                menuwatch::Protocol::GtkMenus,
                &watch_service,
                &watch_path,
                generation,
            );
        },
    );

    state.borrow_mut().watch = Some(Watch {
        _subscription: subscription,
        timer,
        refresh,
        end: Some((bus, service.to_owned(), path.to_owned())),
    });

    // C subscribes before it calls `Start`, so a change emitted between the
    // two is not lost.  The probe already called `Start`, so this subscription
    // is the equivalent: read once now, and adopt the answer only if it says
    // something the tree on screen does not.
    read_gtk(state, service, path, generation);
}

fn watch_dbusmenu(state: &Rc<RefCell<MenuState>>, service: &str, path: &str, generation: u64) {
    let Some(bus) = state.borrow().bus.clone() else {
        return;
    };
    let refresh = Rc::new(RefCell::new(menuwatch::Refresh::new(
        menuwatch::Protocol::DBusMenu,
    )));
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let weak = Rc::downgrade(state);
    let watch_service = service.to_owned();
    let watch_path = path.to_owned();

    // Both signals on the object that published the layout: `LayoutUpdated`
    // says the ids may have moved, `ItemsPropertiesUpdated` says a row's label,
    // enabled state or toggle changed.  Either costs one `GetLayout`.
    let subscription = bus.subscribe_to_signal(
        Some(service),
        Some("com.canonical.dbusmenu"),
        None,
        Some(path),
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            if menuwatch::protocol_for_member(signal.interface_name, signal.signal_name)
                != Some(menuwatch::Protocol::DBusMenu)
            {
                return;
            }
            let Some(state) = weak.upgrade() else {
                return;
            };

            on_signal(
                &state,
                menuwatch::Protocol::DBusMenu,
                &watch_service,
                &watch_path,
                generation,
            );
        },
    );

    state.borrow_mut().watch = Some(Watch {
        _subscription: subscription,
        timer,
        refresh,
        end: None,
    });
}

fn on_signal(
    state: &Rc<RefCell<MenuState>>,
    protocol: menuwatch::Protocol,
    service: &str,
    path: &str,
    generation: u64,
) {
    let (refresh, timer) = {
        let state = state.borrow();

        if !state.current_generation(generation) {
            return;
        }

        let Some(watch) = state.watch.as_ref() else {
            return;
        };

        (Rc::clone(&watch.refresh), Rc::clone(&watch.timer))
    };

    if refresh.borrow_mut().signal() == menuwatch::Step::Coalesce {
        return;
    }

    // A burst is one read: the timer this signal replaces never fires.
    if let Some(source) = timer.borrow_mut().take() {
        sources::remove(source);
    }

    let weak = Rc::downgrade(state);
    let slot = Rc::clone(&timer);
    let service = service.to_owned();
    let path = path.to_owned();
    let source =
        glib::timeout_add_local_once(Duration::from_millis(menuwatch::DEBOUNCE_MS), move || {
            *slot.borrow_mut() = None;

            let Some(state) = weak.upgrade() else {
                return;
            };

            read(&state, protocol, &service, &path, generation);
        });

    *timer.borrow_mut() = Some(source);
}

/// What a re-read needs from the module: the bus, the debounce state it was
/// scheduled by, and the facts the parser records in the tree it builds.
struct ReadContext {
    bus: gio::DBusConnection,
    refresh: Rc<RefCell<menuwatch::Refresh>>,
    style: ChordStyle,
    app_path: Option<String>,
}

fn read_context(state: &Rc<RefCell<MenuState>>, generation: u64) -> Option<ReadContext> {
    let state = state.borrow();

    if !state.current_generation(generation) {
        return None;
    }

    let watch = state.watch.as_ref()?;

    Some(ReadContext {
        bus: state.bus.clone()?,
        refresh: Rc::clone(&watch.refresh),
        style: state.style,
        app_path: state.paths.app_path.clone(),
    })
}

fn read(
    state: &Rc<RefCell<MenuState>>,
    protocol: menuwatch::Protocol,
    service: &str,
    path: &str,
    generation: u64,
) {
    match protocol {
        menuwatch::Protocol::GtkMenus => read_gtk(state, service, path, generation),
        menuwatch::Protocol::DBusMenu => read_dbusmenu(state, service, path, generation),
    }
}

fn read_gtk(state: &Rc<RefCell<MenuState>>, service: &str, path: &str, generation: u64) {
    let Some(context) = read_context(state, generation) else {
        return;
    };
    let Some(reply_type) = glib::VariantTy::new("(a(uuaa{sv}))").ok() else {
        return;
    };

    if !context.refresh.borrow_mut().fire() {
        return;
    }

    let weak = Rc::downgrade(state);
    let refresh = context.refresh;
    let style = context.style;
    let app_path = context.app_path;
    let bus = context.bus;
    let callback_service = service.to_owned();
    let callback_path = path.to_owned();

    // `End` before `Start`, so the application never has two subscriptions
    // for the bar; the C watcher does the same for every refresh.
    end_gtk_group(&bus, service, path);
    bus.call(
        Some(service),
        path,
        "org.gtk.Menus",
        "Start",
        Some(&(vec![0u32],).to_variant()),
        Some(reply_type),
        gio::DBusCallFlags::NONE,
        START_TIMEOUT_MS,
        None::<&gio::Cancellable>,
        move |result| {
            let owed = refresh.borrow_mut().finish();
            let Some(state) = weak.upgrade() else {
                return;
            };
            let current = state.borrow().current_generation(generation);

            if let Ok(reply) = result
                && current
            {
                let menus = menubar::from_gtk(
                    &reply.child_value(0),
                    &callback_service,
                    app_path.as_deref(),
                    style,
                );

                adopt(&state, menuwatch::Protocol::GtkMenus, menus);
            }

            if owed {
                read_gtk(&state, &callback_service, &callback_path, generation);
            }
        },
    );
}

fn read_dbusmenu(state: &Rc<RefCell<MenuState>>, service: &str, path: &str, generation: u64) {
    let Some(context) = read_context(state, generation) else {
        return;
    };
    let Some(reply_type) = glib::VariantTy::new("(u(ia{sv}av))").ok() else {
        return;
    };

    if !context.refresh.borrow_mut().fire() {
        return;
    }

    let weak = Rc::downgrade(state);
    let refresh = context.refresh;
    let style = context.style;
    let bus = context.bus;
    let callback_service = service.to_owned();
    let callback_path = path.to_owned();

    bus.call(
        Some(service),
        path,
        "com.canonical.dbusmenu",
        "GetLayout",
        Some(&(0i32, -1i32).to_variant()),
        Some(reply_type),
        gio::DBusCallFlags::NONE,
        LAYOUT_TIMEOUT_MS,
        None::<&gio::Cancellable>,
        move |result| {
            let owed = refresh.borrow_mut().finish();
            let Some(state) = weak.upgrade() else {
                return;
            };
            let current = state.borrow().current_generation(generation);

            if let Ok(reply) = result
                && current
            {
                let menus =
                    menubar::from_dbusmenu(&reply, &callback_service, &callback_path, style);

                adopt(&state, menuwatch::Protocol::DBusMenu, menus);
            }

            if owed {
                read_dbusmenu(&state, &callback_service, &callback_path, generation);
            }
        },
    );
}

/// Adopt a fresh tree only when it says something different.  What counts as
/// different, and when an empty answer is not one, is [`menuwatch::replaces`].
fn adopt(state: &Rc<RefCell<MenuState>>, protocol: menuwatch::Protocol, menus: Vec<Menu>) {
    let replaces = {
        let state = state.borrow();

        menuwatch::replaces(protocol, &state.menus, &menus)
    };

    if replaces {
        replace_menus(state, menus);
    }
}

fn app_path_for(app_id: &str) -> Option<String> {
    let path = if app_id.is_empty() {
        "/org/gtk/Application/anonymous".to_owned()
    } else {
        format!("/{}", app_id.replace('.', "/"))
    };

    glib::Variant::is_object_path(&path).then_some(path)
}

// ---------------------------------------------------------------------------
// Keyboard and focus
// ---------------------------------------------------------------------------

fn attach_keys(popover: &gtk::Popover, state: &Rc<RefCell<MenuState>>) {
    let keys = gtk::EventControllerKey::new();
    let weak = popover.downgrade();
    let state = Rc::downgrade(state);

    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, key, _, _| {
        let Some(popover) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };

        if key == gtk::gdk::Key::Escape {
            popover.popdown();

            return glib::Propagation::Stop;
        }

        let focus = popover
            .root()
            .and_then(|root| root.focus())
            .filter(|focus| focus.is_ancestor(&popover));

        if (key == gtk::gdk::Key::Left || key == gtk::gdk::Key::Right)
            && let Some(state) = state.upgrade()
        {
            if key == gtk::gdk::Key::Right
                && let Some(button) = focus
                    .as_ref()
                    .and_then(|focus| focus.downcast_ref::<gtk::MenuButton>())
                && let Some(submenu) = button.popover()
            {
                submenu.popup();

                return glib::Propagation::Stop;
            }

            switch_top_level(&state, key == gtk::gdk::Key::Right);

            return glib::Propagation::Stop;
        }

        if key == gtk::gdk::Key::Home || key == gtk::gdk::Key::End {
            let Some(menu) = popover.child() else {
                return glib::Propagation::Proceed;
            };

            let target = if key == gtk::gdk::Key::Home {
                first_item(&menu)
            } else {
                last_item(&menu)
            };

            if let Some(target) = target {
                target.grab_focus();
            }

            return glib::Propagation::Stop;
        }

        if key != gtk::gdk::Key::Down && key != gtk::gdk::Key::Up {
            return glib::Propagation::Proceed;
        }

        let Some(menu) = popover.child() else {
            return glib::Propagation::Proceed;
        };

        if let Some(target) = neighbour_item(&menu, focus.as_ref(), key == gtk::gdk::Key::Down) {
            target.grab_focus();
        }

        glib::Propagation::Stop
    });
    popover.add_controller(keys);
}

fn switch_top_level(state: &Rc<RefCell<MenuState>>, forward: bool) {
    let buttons: Vec<gtk::MenuButton> = state
        .borrow()
        .buttons
        .iter()
        .filter(|button| button.is_visible())
        .cloned()
        .collect();

    if buttons.len() < 2 {
        return;
    }

    let Some(current) = buttons.iter().position(|button| button.is_active()) else {
        return;
    };
    let next = if forward {
        (current + 1) % buttons.len()
    } else {
        (current + buttons.len() - 1) % buttons.len()
    };

    buttons[current].popdown();
    buttons[next].popup();
}

fn focus_first(popover: &gtk::Popover) {
    let Some(menu) = popover.child() else {
        return;
    };

    if let Some(item) = first_item(&menu) {
        item.grab_focus();
    }
}

fn first_item(menu: &gtk::Widget) -> Option<gtk::Widget> {
    let mut child = menu.first_child();

    while let Some(widget) = child {
        if focusable(&widget) {
            return Some(widget);
        }

        child = widget.next_sibling();
    }

    None
}

fn last_item(menu: &gtk::Widget) -> Option<gtk::Widget> {
    let mut child = menu.first_child();
    let mut last = None;

    while let Some(widget) = child {
        if focusable(&widget) {
            last = Some(widget.clone());
        }

        child = widget.next_sibling();
    }

    last
}

fn neighbour_item(
    menu: &gtk::Widget,
    from: Option<&gtk::Widget>,
    down: bool,
) -> Option<gtk::Widget> {
    let mut items = Vec::new();
    let mut child = menu.first_child();

    while let Some(widget) = child {
        if focusable(&widget) {
            items.push(widget.clone());
        }

        child = widget.next_sibling();
    }

    if items.is_empty() {
        return None;
    }

    if let Some(from) = from
        && let Some(index) = items.iter().position(|item| item == from)
    {
        let count = items.len();

        return Some(
            items[if down {
                (index + 1) % count
            } else {
                (index + count - 1) % count
            }]
            .clone(),
        );
    }

    Some(if down {
        items[0].clone()
    } else {
        items[items.len() - 1].clone()
    })
}

fn focusable(widget: &gtk::Widget) -> bool {
    (widget.is::<gtk::Button>() || widget.is::<gtk::MenuButton>())
        && widget.is_sensitive()
        && widget.is_visible()
}

// ---------------------------------------------------------------------------
// Appearance
// ---------------------------------------------------------------------------

/// The class a bar's menu popovers carry.  A popover is its own toplevel, so the
/// bar's window id cannot scope it; the scope goes on the popover itself, or two
/// bars would repaint each other's menus.
pub fn popover_scope(widget_id: &str) -> String {
    if widget_id.is_empty() {
        "balkr-globalmenu".to_owned()
    } else {
        format!("balkr-globalmenu-{widget_id}")
    }
}

/// The menu's stylesheet: the bar's paper and ink, its radii, and flat rows.
///
/// The GTK theme paints a popover's paper on `popover > contents`, never on the
/// popover itself.  A colour on the popover node paints a second, square sheet
/// across the arrow-less box, and the bar's own paper is translucent, so those
/// corners show through behind the rounded ones.  Everything coloured here
/// therefore belongs to `> contents`.
pub fn menu_css(bar: &BarSettings, widget_id: &str) -> String {
    let (foreground, background) = style::surface_palette(bar);
    let menu_radius = bar.menu_radius;
    let module_radius = bar.module_radius;
    let scope = popover_scope(widget_id);
    let bar_scope = if widget_id.is_empty() {
        String::new()
    } else {
        format!("window#{widget_id} ")
    };

    format!(
        "popover.{scope} > contents {{\n\
           padding: 6px;\n\
           color: {foreground};\n\
           background-color: {background};\n\
           border: 1px solid alpha({foreground}, 0.14);\n\
           border-radius: {menu_radius}px;\n\
           box-shadow: 0 8px 24px rgba(0, 0, 0, 0.28);\n\
         }}\n\
         .{scope} .whelk-menu {{ padding: 2px; }}\n\
         .{scope} .whelk-menu separator {{\n\
           min-height: 1px;\n\
           margin: 5px 8px;\n\
           background-color: alpha({foreground}, 0.12);\n\
         }}\n\
         .{scope} button.whelk-menu-item,\n\
         .{scope} menubutton.whelk-menu-item > button {{\n\
           padding: 5px 10px;\n\
           min-height: 22px;\n\
           border: none;\n\
           background: none;\n\
           box-shadow: none;\n\
           border-radius: {module_radius}px;\n\
           color: {foreground};\n\
         }}\n\
         .{scope} button.whelk-menu-item:hover,\n\
         .{scope} menubutton.whelk-menu-item > button:hover {{\n\
           background-color: alpha({foreground}, 0.12);\n\
         }}\n\
         .{scope} menubutton.whelk-menu-item > button:checked {{\n\
           background-color: alpha({foreground}, 0.16);\n\
         }}\n\
         .{scope} button.whelk-menu-item:disabled {{ color: alpha({foreground}, 0.45); }}\n\
         .{scope} .whelk-menu-accel {{ opacity: 0.62; }}\n\
         {bar_scope}menubutton.whelk-menu-button > button,\n\
         {bar_scope}menubutton.whelk-menu-app-button > button,\n\
         {bar_scope}menubutton.whelk-menu-more > button {{\n\
           padding: 0 7px;\n\
           min-height: 22px;\n\
           border: none;\n\
           background: none;\n\
           box-shadow: none;\n\
           border-radius: {module_radius}px;\n\
           color: {foreground};\n\
         }}\n\
         {bar_scope}menubutton.whelk-menu-button > button:hover,\n\
         {bar_scope}menubutton.whelk-menu-app-button > button:hover,\n\
         {bar_scope}menubutton.whelk-menu-more > button:hover {{\n\
           background-color: alpha({foreground}, 0.12);\n\
         }}\n\
         {bar_scope}menubutton.whelk-menu-button > button:checked,\n\
         {bar_scope}menubutton.whelk-menu-app-button > button:checked,\n\
         {bar_scope}menubutton.whelk-menu-more > button:checked {{\n\
           background-color: alpha({foreground}, 0.20);\n\
         }}\n"
    )
}

fn install_css(bar: &BarSettings, widget_id: &str) -> Option<gtk::CssProvider> {
    let display = gtk::gdk::Display::default()?;
    let provider = gtk::CssProvider::new();

    provider.load_from_string(&menu_css(bar, widget_id));
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    Some(provider)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar() -> BarSettings {
        BarSettings {
            background: Some("rgba(20, 22, 28, 0.8)".to_owned()),
            foreground: Some("#f0f0f2".to_owned()),
            menu_radius: 14,
            module_radius: 6,
            ..BarSettings::default()
        }
    }

    #[test]
    fn the_menu_paper_is_painted_on_the_rounded_contents_node() {
        let css = menu_css(&bar(), "main");

        // The theme paints `popover > contents`.  A background on the popover
        // node paints a second, square sheet across the arrow-less box, which a
        // translucent paper shows as four square corners behind the rounded
        // ones -- and the bar's paper is translucent by default.
        assert!(
            css.contains("popover.balkr-globalmenu-main > contents {"),
            "{css}"
        );
        assert!(css.contains("border-radius: 14px;"), "{css}");
        assert!(css.contains("rgba(20, 22, 28, 0.940)"), "{css}");
        assert!(css.contains("box-shadow:"), "{css}");
        assert!(!css.contains("popover.balkr-globalmenu-main {"), "{css}");
    }

    #[test]
    fn the_rows_and_the_bar_buttons_are_flat_and_wear_the_bar_radii() {
        let css = menu_css(&bar(), "main");

        for selector in [
            ".balkr-globalmenu-main button.whelk-menu-item",
            ".balkr-globalmenu-main menubutton.whelk-menu-item > button",
            "window#main menubutton.whelk-menu-button > button",
            "window#main menubutton.whelk-menu-app-button > button",
            "window#main menubutton.whelk-menu-more > button",
        ] {
            assert!(css.contains(selector), "{selector} is missing from {css}");
        }

        assert!(css.contains("border-radius: 6px;"), "{css}");
        assert!(css.contains("background: none;"), "{css}");
        // The bar's ink is the menu's ink: the theme's foreground answers for
        // the theme's paper, not for this one.
        assert!(css.contains("color: #f0f0f2;"), "{css}");
    }

    #[test]
    fn a_bar_without_an_id_still_gets_a_scope_of_its_own() {
        assert_eq!(popover_scope(""), "balkr-globalmenu");
        assert_eq!(popover_scope("main"), "balkr-globalmenu-main");
        assert!(
            menu_css(&BarSettings::default(), "").contains("popover.balkr-globalmenu > contents {")
        );
    }

    #[test]
    fn app_paths_are_derived_only_when_they_are_object_paths() {
        assert_eq!(
            app_path_for("org.gnome.Nautilus").as_deref(),
            Some("/org/gnome/Nautilus")
        );
        assert_eq!(
            app_path_for("").as_deref(),
            Some("/org/gtk/Application/anonymous")
        );
        assert_eq!(app_path_for("has space").as_deref(), None);
    }
}
