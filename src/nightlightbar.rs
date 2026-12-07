// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The night-light (`kveld`) bar module and its quick controls popover.
//!
//! Talks directly to `kveld`'s per-user control socket on a worker thread so a
//! quiet or absent daemon never stalls the bar's main loop.  Clicking the tile
//! opens a popover with an enable/disable checkbox, a colour-temperature slider
//! (1000 K – 6500 K), and schedule/mode info; right-clicking toggles `kveld`
//! directly, and scrolling steps the colour temperature.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{self, TryRecvError};
use std::time::Duration;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::bar::{BarSettings, ModuleSpec};
use crate::barmodule::{self, ModuleHost, WeakModuleHost};
use crate::command;
use crate::icons;
use crate::kveld::{
    self, DEFAULT_TEMPERATURE, MAX_TEMPERATURE, MIN_TEMPERATURE, Status, TEMPERATURE_STEP,
};
use crate::modules::ModuleContext;
use crate::session;
use crate::sources;
use crate::style;

pub const DEFAULT_INTERVAL_SECONDS: u32 = 5;
pub const DEFAULT_FORMAT: &str = "{icon}";
const DEFAULT_TOOLTIP: &str =
    "Night light: {temperature} K ({state})\nClick: controls · Right-click: toggle";
const TEMP_DEBOUNCE: Duration = Duration::from_millis(50);
const SETTLE_DELAY: Duration = Duration::from_millis(200);

pub fn subtitle(status: &Status) -> String {
    if !status.running {
        return "kveld is not running".to_owned();
    }

    if !status.supports_extended {
        return "Running (restart kveld for live controls)".to_owned();
    }

    if !status.enabled {
        return format!("Off · {} K", status.temperature);
    }

    if status.active {
        let strength = (status.strength * 100.0).round() as i32;

        if status.mode == "always" {
            return format!("Always warm · {} K", status.temperature);
        }

        if strength < 100 {
            return format!("Fading ({strength}%) · {} K", status.temperature);
        }

        return format!("Warm · {} K", status.temperature);
    }

    if status.mode == "scheduled" {
        return format!("Scheduled {}–{} (inactive now)", status.start, status.end);
    }

    format!("On · {} K", status.temperature)
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let (root, host) = ModuleHost::new(
        module,
        DEFAULT_INTERVAL_SECONDS,
        context.spacing,
        context.icon_font.as_deref(),
    );

    host.add_label();

    let status_state = Rc::new(RefCell::new(Status::default()));
    let pending_refresh = Rc::new(Cell::new(false));
    let panel_enabled =
        host.settings().actions.primary.is_none() && module.boolean("panel?").unwrap_or(true);
    let panel = panel_enabled.then(|| {
        NightLightPanel::new(
            &root,
            &host,
            context,
            Rc::clone(&status_state),
            Rc::clone(&pending_refresh),
        )
    });

    {
        let status_state = Rc::clone(&status_state);
        let pending_refresh = Rc::clone(&pending_refresh);
        let panel = panel.clone();

        host.start(move |host| {
            refresh(host, &status_state, &pending_refresh, panel.as_ref());
        });
    }

    attach_controls(
        &root,
        &host,
        &status_state,
        &pending_refresh,
        panel.as_ref(),
    );

    Some(root)
}

#[derive(Clone)]
struct NightLightPanel {
    popover: gtk::Popover,
    subtitle_label: gtk::Label,
    enabled_check: gtk::CheckButton,
    temp_value_label: gtk::Label,
    temp_scale: gtk::Scale,
    footer_box: gtk::Box,
    schedule_label: gtk::Label,
    mode_button: gtk::Button,
    start_button: gtk::Button,
    notice_label: gtk::Label,
    updating: Rc<Cell<bool>>,
    pending_temp: Rc<RefCell<Option<gtk::glib::SourceId>>>,
    current_mode: Rc<RefCell<String>>,
}

impl NightLightPanel {
    fn new(
        root: &gtk::Box,
        host: &ModuleHost,
        context: &ModuleContext,
        status_state: Rc<RefCell<Status>>,
        pending_refresh: Rc<Cell<bool>>,
    ) -> Self {
        let popover = gtk::Popover::new();
        let scope = popover_scope(&context.widget_id);

        popover.set_has_arrow(false);
        popover.add_css_class("balkr-kveld-panel");

        if !context.widget_id.is_empty() {
            popover.add_css_class(&scope);
        }

        popover.set_parent(root);
        barmodule::watch_popover(&popover);
        barmodule::attach_escape(&popover);

        let popover_weak = popover.downgrade();

        root.connect_destroy(move |_| {
            if let Some(popover) = popover_weak.upgrade() {
                popover.popdown();
                popover.unparent();
            }
        });

        if let Some(provider) = install_css(&context.bar, &context.widget_id) {
            root.connect_destroy(move |_| {
                if let Some(display) = gtk::gdk::Display::default() {
                    gtk::style_context_remove_provider_for_display(&display, &provider);
                }
            });
        }

        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);

        content.add_css_class("balkr-kveld-body");
        content.set_margin_start(12);
        content.set_margin_end(12);
        content.set_margin_top(10);
        content.set_margin_bottom(10);
        content.set_width_request(280);

        let title_label = gtk::Label::new(Some("Night light"));

        title_label.set_xalign(0.0);
        title_label.add_css_class("balkr-kveld-title");

        let subtitle_label = gtk::Label::new(Some("Checking kveld…"));

        subtitle_label.set_xalign(0.0);
        subtitle_label.set_wrap(true);
        subtitle_label.set_max_width_chars(34);
        subtitle_label.add_css_class("balkr-kveld-subtitle");

        let enabled_check = gtk::CheckButton::with_label("Enable night light");

        enabled_check.add_css_class("balkr-kveld-check");

        let temp_section = gtk::Box::new(gtk::Orientation::Vertical, 4);

        temp_section.add_css_class("balkr-kveld-slider-box");

        let temp_header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let temp_title = gtk::Label::new(Some("Temperature"));
        let temp_value_label = gtk::Label::new(Some(&format!("{DEFAULT_TEMPERATURE} K")));

        temp_title.set_xalign(0.0);
        temp_title.set_hexpand(true);
        temp_title.add_css_class("balkr-kveld-label");
        temp_value_label.set_xalign(1.0);
        temp_value_label.add_css_class("balkr-kveld-value");
        temp_header.append(&temp_title);
        temp_header.append(&temp_value_label);

        let temp_scale = gtk::Scale::with_range(
            gtk::Orientation::Horizontal,
            f64::from(MIN_TEMPERATURE),
            f64::from(MAX_TEMPERATURE),
            50.0,
        );

        temp_scale.set_draw_value(false);
        temp_scale.set_hexpand(true);
        temp_scale.set_value(f64::from(DEFAULT_TEMPERATURE));

        let range_hints = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let warm_hint = gtk::Label::new(Some("1000 K (warm)"));
        let cool_hint = gtk::Label::new(Some("6500 K (neutral)"));

        warm_hint.set_xalign(0.0);
        warm_hint.set_hexpand(true);
        warm_hint.add_css_class("balkr-kveld-hint");
        cool_hint.set_xalign(1.0);
        cool_hint.add_css_class("balkr-kveld-hint");
        range_hints.append(&warm_hint);
        range_hints.append(&cool_hint);

        temp_section.append(&temp_header);
        temp_section.append(&temp_scale);
        temp_section.append(&range_hints);

        let footer_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);

        footer_box.add_css_class("balkr-kveld-footer");

        let schedule_label = gtk::Label::new(None);

        schedule_label.set_xalign(0.0);
        schedule_label.set_hexpand(true);
        schedule_label.add_css_class("balkr-kveld-hint");

        let mode_button = gtk::Button::with_label("Always warm");

        mode_button.add_css_class("flat");
        mode_button.add_css_class("balkr-kveld-action");

        footer_box.append(&schedule_label);
        footer_box.append(&mode_button);

        let start_button = gtk::Button::with_label("Start kveld");

        start_button.add_css_class("flat");
        start_button.add_css_class("balkr-kveld-action");
        start_button.set_visible(false);

        let notice_label = gtk::Label::new(None);

        notice_label.set_xalign(0.0);
        notice_label.set_wrap(true);
        notice_label.set_max_width_chars(34);
        notice_label.add_css_class("balkr-kveld-hint");
        notice_label.set_visible(false);

        content.append(&title_label);
        content.append(&subtitle_label);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&enabled_check);
        content.append(&temp_section);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&footer_box);
        content.append(&start_button);
        content.append(&notice_label);

        popover.set_child(Some(&content));

        let updating = Rc::new(Cell::new(false));
        let pending_temp: Rc<RefCell<Option<gtk::glib::SourceId>>> = Rc::new(RefCell::new(None));
        let current_mode = Rc::new(RefCell::new("scheduled".to_owned()));

        let panel = Self {
            popover,
            subtitle_label,
            enabled_check,
            temp_value_label,
            temp_scale,
            footer_box,
            schedule_label,
            mode_button,
            start_button,
            notice_label,
            updating,
            pending_temp,
            current_mode,
        };

        panel.wire(root, host, status_state, pending_refresh);

        panel
    }

    fn wire(
        &self,
        root: &gtk::Box,
        host: &ModuleHost,
        status_state: Rc<RefCell<Status>>,
        pending_refresh: Rc<Cell<bool>>,
    ) {
        let pending_for_destroy = Rc::clone(&self.pending_temp);

        root.connect_destroy(move |_| {
            if let Some(source) = pending_for_destroy.borrow_mut().take() {
                sources::remove(source);
            }
        });

        {
            let updating = Rc::clone(&self.updating);
            let weak_host = host.downgrade();
            let status_state = Rc::clone(&status_state);
            let pending_refresh = Rc::clone(&pending_refresh);
            let panel = self.clone();

            self.enabled_check.connect_toggled(move |check| {
                if updating.get() {
                    return;
                }

                let active = check.is_active();
                let weak_host = weak_host.clone();
                let status_state = Rc::clone(&status_state);
                let pending_refresh = Rc::clone(&pending_refresh);
                let panel = panel.clone();

                run_kveld_task(
                    move || {
                        let _ = kveld::set_enabled(active);
                    },
                    move || {
                        if let Some(host) = weak_host.upgrade() {
                            refresh(&host, &status_state, &pending_refresh, Some(&panel));
                        }
                    },
                );
            });
        }

        {
            let updating = Rc::clone(&self.updating);
            let pending_temp = Rc::clone(&self.pending_temp);
            let temp_value_label = self.temp_value_label.clone();
            let weak_host = host.downgrade();
            let status_state = Rc::clone(&status_state);
            let pending_refresh = Rc::clone(&pending_refresh);
            let panel = self.clone();

            self.temp_scale.connect_value_changed(move |scale| {
                if updating.get() {
                    return;
                }

                let kelvin = (scale.value().round() as i32).clamp(MIN_TEMPERATURE, MAX_TEMPERATURE);

                temp_value_label.set_text(&format!("{kelvin} K"));

                if let Some(previous) = pending_temp.borrow_mut().take() {
                    sources::remove(previous);
                }

                let pending_clear = Rc::clone(&pending_temp);
                let weak_host = weak_host.clone();
                let status_state = Rc::clone(&status_state);
                let pending_refresh = Rc::clone(&pending_refresh);
                let panel = panel.clone();

                let source = gtk::glib::timeout_add_local_once(TEMP_DEBOUNCE, move || {
                    *pending_clear.borrow_mut() = None;

                    let weak_host = weak_host.clone();
                    let status_state = Rc::clone(&status_state);
                    let pending_refresh = Rc::clone(&pending_refresh);
                    let panel = panel.clone();

                    run_kveld_task(
                        move || {
                            let _ = kveld::set_temperature(kelvin);
                        },
                        move || {
                            if let Some(host) = weak_host.upgrade() {
                                refresh(&host, &status_state, &pending_refresh, Some(&panel));
                            }
                        },
                    );
                });

                *pending_temp.borrow_mut() = Some(source);
            });
        }

        {
            let current_mode = Rc::clone(&self.current_mode);
            let weak_host = host.downgrade();
            let status_state = Rc::clone(&status_state);
            let pending_refresh = Rc::clone(&pending_refresh);
            let panel = self.clone();

            self.mode_button.connect_clicked(move |_| {
                let next = if current_mode.borrow().as_str() == "always" {
                    "scheduled"
                } else {
                    "always"
                };
                let weak_host = weak_host.clone();
                let status_state = Rc::clone(&status_state);
                let pending_refresh = Rc::clone(&pending_refresh);
                let panel = panel.clone();

                run_kveld_task(
                    move || {
                        let _ = kveld::set_mode(next);
                    },
                    move || {
                        if let Some(host) = weak_host.upgrade() {
                            refresh(&host, &status_state, &pending_refresh, Some(&panel));
                        }
                    },
                );
            });
        }

        {
            let weak_host = host.downgrade();
            let status_state = Rc::clone(&status_state);
            let pending_refresh = Rc::clone(&pending_refresh);
            let panel = self.clone();

            self.start_button.connect_clicked(move |_| {
                if let Some(program) = session::program_in_path("kveld") {
                    command::spawn(&program);
                    refresh_later(&weak_host, &status_state, &pending_refresh, Some(&panel));
                }
            });
        }

        {
            let weak_host = host.downgrade();
            let status_state = Rc::clone(&status_state);
            let pending_refresh = Rc::clone(&pending_refresh);
            let panel = self.clone();

            self.popover.connect_map(move |_| {
                panel.paint(&status_state.borrow());

                if let Some(host) = weak_host.upgrade() {
                    refresh(&host, &status_state, &pending_refresh, Some(&panel));
                }
            });
        }

        let gesture = gtk::GestureClick::new();
        let popover = self.popover.downgrade();

        gesture.set_button(gtk::gdk::BUTTON_PRIMARY);
        gesture.connect_pressed(move |_, _, _, _| {
            if let Some(popover) = popover.upgrade() {
                barmodule::toggle_popover(&popover);
            }
        });
        root.add_controller(gesture);
        root.set_cursor_from_name(Some("pointer"));

        let popover = self.popover.downgrade();

        host.on_activate(move || {
            let Some(popover) = popover.upgrade() else {
                return false;
            };

            barmodule::toggle_popover(&popover);

            true
        });
    }

    fn paint(&self, status: &Status) {
        self.subtitle_label.set_text(&subtitle(status));
        *self.current_mode.borrow_mut() = status.mode.clone();

        self.updating.set(true);
        self.enabled_check.set_active(status.enabled);
        self.enabled_check.set_sensitive(status.running);
        self.temp_scale
            .set_sensitive(status.running && status.supports_extended);

        if self.pending_temp.borrow().is_none() {
            self.temp_scale.set_value(f64::from(status.temperature));
            self.temp_value_label
                .set_text(&format!("{} K", status.temperature));
        }

        self.updating.set(false);

        let extended = status.running && status.supports_extended;

        self.footer_box.set_visible(extended);

        if extended {
            if status.mode == "always" {
                self.schedule_label.set_text("Mode: always warm");
                self.mode_button.set_label("Follow schedule");
            } else {
                self.schedule_label
                    .set_text(&format!("Schedule: {}–{}", status.start, status.end));
                self.mode_button.set_label("Always warm");
            }
        }

        let installed = session::program_in_path("kveld").is_some();

        self.start_button.set_visible(!status.running && installed);

        if !status.running && !installed {
            self.notice_label
                .set_text("kveld is not installed on PATH.");
            self.notice_label.set_visible(true);
        } else if status.running && !status.supports_extended {
            self.notice_label.set_text(
                "Running kveld only supports toggle; restart kveld for temperature control.",
            );
            self.notice_label.set_visible(true);
        } else {
            self.notice_label.set_visible(false);
        }
    }
}

fn attach_controls(
    root: &gtk::Box,
    host: &ModuleHost,
    status_state: &Rc<RefCell<Status>>,
    pending_refresh: &Rc<Cell<bool>>,
    panel: Option<&NightLightPanel>,
) {
    let actions = &host.settings().actions;
    let mut pointer = panel.is_some();

    if actions.secondary.is_none() {
        let gesture = gtk::GestureClick::new();
        let weak_host = host.downgrade();
        let status_state = Rc::clone(status_state);
        let pending_refresh = Rc::clone(pending_refresh);
        let panel = panel.cloned();

        gesture.set_button(gtk::gdk::BUTTON_SECONDARY);
        gesture.connect_pressed(move |_, _, _, _| {
            let weak_host = weak_host.clone();
            let status_state = Rc::clone(&status_state);
            let pending_refresh = Rc::clone(&pending_refresh);
            let panel = panel.clone();

            run_kveld_task(
                move || {
                    let _ = kveld::toggle();
                },
                move || {
                    if let Some(host) = weak_host.upgrade() {
                        refresh(&host, &status_state, &pending_refresh, panel.as_ref());
                    }
                },
            );
        });
        root.add_controller(gesture);
        pointer = true;
    }

    if !actions.has_scroll() {
        let controller = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let weak_host = host.downgrade();
        let status_state = Rc::clone(status_state);
        let pending_refresh = Rc::clone(pending_refresh);
        let panel = panel.cloned();

        controller.connect_scroll(move |_, _, dy| {
            let delta = if dy < 0.0 {
                TEMPERATURE_STEP
            } else if dy > 0.0 {
                -TEMPERATURE_STEP
            } else {
                0
            };

            if delta == 0 {
                return gtk::glib::Propagation::Proceed;
            }

            let target = {
                let status = status_state.borrow();

                if !status.running || !status.supports_extended {
                    return gtk::glib::Propagation::Stop;
                }

                (status.temperature + delta).clamp(MIN_TEMPERATURE, MAX_TEMPERATURE)
            };

            let weak_host = weak_host.clone();
            let status_state = Rc::clone(&status_state);
            let pending_refresh = Rc::clone(&pending_refresh);
            let panel = panel.clone();

            run_kveld_task(
                move || {
                    let _ = kveld::set_temperature(target);
                },
                move || {
                    if let Some(host) = weak_host.upgrade() {
                        refresh(&host, &status_state, &pending_refresh, panel.as_ref());
                    }
                },
            );

            gtk::glib::Propagation::Stop
        });
        root.add_controller(controller);
        pointer = true;
    }

    if pointer {
        root.set_cursor_from_name(Some("pointer"));
    }
}

fn refresh(
    host: &ModuleHost,
    status_state: &Rc<RefCell<Status>>,
    pending: &Rc<Cell<bool>>,
    panel: Option<&NightLightPanel>,
) {
    if pending.replace(true) {
        return;
    }

    let (sender, receiver) = mpsc::channel();

    std::thread::spawn(move || {
        let _ = sender.send(kveld::query_status());
    });

    let weak = host.downgrade();
    let status_state = Rc::clone(status_state);
    let pending = Rc::clone(pending);
    let panel = panel.cloned();

    gtk::glib::timeout_add_local(Duration::from_millis(30), move || {
        let status = match receiver.try_recv() {
            Ok(status) => status,
            Err(TryRecvError::Empty) => return gtk::glib::ControlFlow::Continue,
            Err(TryRecvError::Disconnected) => {
                pending.set(false);

                return gtk::glib::ControlFlow::Break;
            }
        };

        pending.set(false);
        *status_state.borrow_mut() = status.clone();

        if let Some(host) = weak.upgrade() {
            paint(&host, &status);
        }

        if let Some(panel) = panel.as_ref() {
            panel.paint(&status);
        }

        gtk::glib::ControlFlow::Break
    });
}

fn refresh_later(
    weak_host: &WeakModuleHost,
    status_state: &Rc<RefCell<Status>>,
    pending: &Rc<Cell<bool>>,
    panel: Option<&NightLightPanel>,
) {
    let weak_host = weak_host.clone();
    let status_state = Rc::clone(status_state);
    let pending = Rc::clone(pending);
    let panel = panel.cloned();

    gtk::glib::timeout_add_local_once(SETTLE_DELAY, move || {
        if let Some(host) = weak_host.upgrade() {
            refresh(&host, &status_state, &pending, panel.as_ref());
        }
    });
}

fn run_kveld_task<W, D>(work: W, done: D)
where
    W: FnOnce() + Send + 'static,
    D: FnOnce() + 'static,
{
    let (sender, receiver) = mpsc::channel();

    std::thread::spawn(move || {
        work();
        let _ = sender.send(());
    });

    let mut done = Some(done);

    gtk::glib::timeout_add_local(Duration::from_millis(25), move || {
        match receiver.try_recv() {
            Ok(()) | Err(TryRecvError::Disconnected) => {
                if let Some(done) = done.take() {
                    done();
                }

                gtk::glib::ControlFlow::Break
            }
            Err(TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
        }
    });
}

fn paint(host: &ModuleHost, status: &Status) {
    for class in ["active", "enabled", "off"] {
        host.remove_class(class);
    }

    if !status.running || !status.enabled {
        host.add_class("off");
    } else if status.active {
        host.add_class("active");
    } else {
        host.add_class("enabled");
    }

    let temperature = status.temperature.to_string();
    let state = status.state_label();
    let strength = format!("{}%", (status.strength * 100.0).round() as i32);
    let values = [
        ("temperature", temperature.as_str()),
        ("state", state),
        ("mode", status.mode.as_str()),
        ("strength", strength.as_str()),
        ("start", status.start.as_str()),
        ("end", status.end.as_str()),
    ];

    host.present_default(DEFAULT_FORMAT, icons::NIGHT_LIGHT, DEFAULT_TOOLTIP, &values);
}

fn popover_scope(widget_id: &str) -> String {
    if widget_id.is_empty() {
        "balkr-kveld-panel".to_owned()
    } else {
        format!("balkr-kveld-{widget_id}")
    }
}

fn install_css(bar: &BarSettings, widget_id: &str) -> Option<gtk::CssProvider> {
    let display = gtk::gdk::Display::default()?;
    let (foreground, background) = style::surface_palette(bar);
    let scope = popover_scope(widget_id);
    let menu_radius = bar.menu_radius;
    let module_radius = bar.module_radius;
    let accent = bar
        .accent
        .as_deref()
        .filter(|value| !value.is_empty())
        .unwrap_or("#0a84ff");
    let border = bar
        .border_color
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("alpha({foreground}, 0.14)"));

    let css = format!(
        "popover.{scope} > contents {{
            padding: 0;
            color: {foreground};
            background-color: {background};
            border: 1px solid {border};
            border-radius: {menu_radius}px;
            box-shadow: 0 8px 24px rgba(0, 0, 0, 0.22);
        }}
        .{scope} .balkr-kveld-title {{
            font-weight: 700;
            font-size: 1.05em;
        }}
        .{scope} .balkr-kveld-subtitle {{
            font-size: 0.9em;
            opacity: 0.74;
        }}
        .{scope} .balkr-kveld-check {{
            color: {foreground};
        }}
        .{scope} .balkr-kveld-check check {{
            border-radius: 4px;
            border: 1px solid alpha({foreground}, 0.38);
            background-color: alpha({foreground}, 0.08);
        }}
        .{scope} .balkr-kveld-check check:checked {{
            background-color: {accent};
            border-color: {accent};
            color: #1c1c1e;
        }}
        .{scope} .balkr-kveld-label {{
            font-weight: 600;
        }}
        .{scope} .balkr-kveld-value {{
            font-weight: 700;
            font-feature-settings: \"tnum\";
            color: {accent};
        }}
        .{scope} .balkr-kveld-hint {{
            font-size: 0.84em;
            opacity: 0.68;
        }}
        .{scope} .balkr-kveld-slider-box scale trough {{
            min-height: 6px;
            border-radius: 999px;
            background-color: alpha({foreground}, 0.16);
        }}
        .{scope} .balkr-kveld-slider-box scale highlight {{
            min-height: 6px;
            border-radius: 999px;
            background-color: {accent};
        }}
        .{scope} .balkr-kveld-slider-box scale slider {{
            min-width: 14px;
            min-height: 14px;
            border-radius: 999px;
            background-color: {foreground};
        }}
        .{scope} .balkr-kveld-action {{
            min-height: 26px;
            padding: 2px 8px;
            border-radius: {module_radius}px;
            color: {foreground};
        }}
        .{scope} .balkr-kveld-action:hover {{
            background-color: alpha({foreground}, 0.10);
        }}
        .{scope} separator {{
            background-color: alpha({foreground}, 0.12);
            min-height: 1px;
            margin: 2px 0;
        }}"
    );

    let provider = gtk::CssProvider::new();

    provider.load_from_string(&css);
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

    #[test]
    fn subtitle_describes_every_kveld_state() {
        assert_eq!(subtitle(&Status::default()), "kveld is not running");

        let legacy = Status {
            running: true,
            supports_extended: false,
            ..Status::default()
        };
        assert!(subtitle(&legacy).contains("restart kveld"));

        let active = Status {
            running: true,
            supports_extended: true,
            enabled: true,
            mode: "scheduled".to_owned(),
            temperature: 2800,
            active: true,
            strength: 1.0,
            ..Status::default()
        };
        assert_eq!(subtitle(&active), "Warm · 2800 K");

        let daytime = Status {
            running: true,
            supports_extended: true,
            enabled: true,
            mode: "scheduled".to_owned(),
            temperature: 3400,
            active: false,
            start: "19:00".to_owned(),
            end: "07:00".to_owned(),
            ..Status::default()
        };
        assert_eq!(subtitle(&daytime), "Scheduled 19:00–07:00 (inactive now)");

        let off = Status {
            running: true,
            supports_extended: true,
            enabled: false,
            temperature: 3400,
            ..Status::default()
        };
        assert_eq!(subtitle(&off), "Off · 3400 K");
    }
}
