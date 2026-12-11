// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! One bar surface, from a typed [`BarSettings`] to a presented window.
//!
//! The host supplies the parts that are not the bar's: the widgets a module
//! kind builds, the stylesheet for its palette, and where an overflow-shelf
//! choice is remembered.  Everything else -- the layer surface, the three rows,
//! the priority fold, the clock fallback, the context menu, auto-hide and the
//! keyboard path -- belongs to this project.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk4 as gtk;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::bar::{BarSettings, Edge as BarEdge, Layer as BarLayer, ModuleSpec};
use crate::{a11y, actions, autohide, barmodule, icons, sources, style};

/// One family verb in the bar's own menu: its icon, its label, the tooltip that
/// names the program, and the action a click runs.
type MenuVerb = (&'static str, &'static str, &'static str, fn());

/// The host half of a bar.
///
/// A host maps its own configuration and services onto this small boundary.  It
/// can build modules from any toolkit state it owns; the bar only asks for the
/// widget and gives it a place on the row.
pub trait BarHost {
    /// Build the widget for one configured module, or leave it out.
    fn module(&self, spec: &ModuleSpec) -> Option<gtk::Box>;

    /// The host's generated skin for this bar and window id.  The bar adds its
    /// own structural rules around it.
    fn css(&self, bar: &BarSettings, widget_id: &str) -> String;

    /// Remember whether the configured overflow row is open.
    fn save_overflow(&self, expanded: bool);
}

pub struct BarWindow {
    window: gtk::ApplicationWindow,
    clock_timer: Option<TimerSource>,
    fold_timer: Option<TimerSource>,
    css: Option<gtk::CssProvider>,
    /// What a later output change needs to size this surface again without
    /// building the window from scratch.
    shape: SurfaceShape,
    /// A one-shot that asks the fold again once GTK has re-allocated the rows
    /// at the new extent.
    fold_check: RefCell<Option<TimerSource>>,
}

/// The handful of things [`BarWindow::refresh_geometry`] needs: the bar's own
/// extent, the output it was placed on, and the fold whose measured widths
/// belong to the old allocation.
struct SurfaceShape {
    bar: BarSettings,
    content: gtk::CenterBox,
    monitor: Option<gtk::gdk::Monitor>,
    layer_shell: bool,
    fold: Option<Rc<FoldState>>,
}

/// How long the bar waits for GTK to re-allocate its rows before folding
/// against a new extent.  Long enough for the resize to land, short enough that
/// the fold is right before the reader looks at it.
const FOLD_AFTER_RESIZE_MS: u64 = 120;

impl BarWindow {
    pub fn window(&self) -> &gtk::ApplicationWindow {
        &self.window
    }

    /// Apply this surface's size again after the output it sits on changed its
    /// extent or scale.  The window, its readings and their timers are kept: a
    /// resolution change is not a reason to rebuild the bar.  A changed *set* of
    /// outputs is answered by a rebuild instead, because that moves windows
    /// between screens.
    pub fn refresh_geometry(&self) {
        let shape = &self.shape;

        if let Some(monitor) = shape.monitor.as_ref()
            && !monitor.is_valid()
        {
            // The screen this bar was placed on is gone.  The rebuild that
            // follows retires the window, and sizing it from an invalid extent
            // would only flash a wrong surface first.
            return;
        }

        if shape.layer_shell {
            if shape.bar.exclusive {
                // A vertical bar's thickness is measured content, and a scale
                // change moves it.
                self.window
                    .set_exclusive_zone(bar_thickness(&shape.bar, &shape.content));
            }

            apply_surface_size(
                &self.window,
                &shape.bar,
                &shape.content,
                shape.monitor.as_ref(),
            );
        } else {
            fallback_size(&self.window, &shape.bar, shape.monitor.as_ref());
        }

        self.refold();
    }

    /// Fold again, but only once GTK has re-allocated the rows.
    ///
    /// The rows' widths at this instant belong to the old extent, and the fold
    /// takes an overhang reserve from them; measuring now would reserve room for
    /// a screen that no longer exists and keep it.  The wait lets the allocation
    /// land, and the fold's first look after it ignores the reserve it took from
    /// the old measurement.
    fn refold(&self) {
        let Some(fold) = self.shape.fold.as_ref() else {
            return;
        };

        fold.remeasure.set(true);

        let timer = TimerSource::new();
        let source = Rc::clone(&timer.source);
        let alive = Rc::clone(&timer.alive);
        let fold = Rc::clone(fold);
        let id = gtk::glib::timeout_add_local_once(
            Duration::from_millis(FOLD_AFTER_RESIZE_MS),
            move || {
                if !alive.get() {
                    return;
                }

                collapse_end(&fold);
            },
        );

        *source.borrow_mut() = Some(id);
        // Replacing a pending check drops -- and so cancels -- the one before
        // it: a resize storm is one fold, not one per event.
        *self.fold_check.borrow_mut() = Some(timer);
    }
}

struct TimerSource {
    source: Rc<RefCell<Option<gtk::glib::SourceId>>>,
    alive: Rc<Cell<bool>>,
}

impl TimerSource {
    fn new() -> Self {
        Self {
            source: Rc::new(RefCell::new(None)),
            alive: Rc::new(Cell::new(true)),
        }
    }
}

impl Drop for TimerSource {
    fn drop(&mut self) {
        self.alive.set(false);

        if let Some(source) = self.source.borrow_mut().take() {
            sources::remove(source);
        }
    }
}

impl Drop for BarWindow {
    fn drop(&mut self) {
        drop(self.clock_timer.take());
        drop(self.fold_timer.take());
        self.fold_check.borrow_mut().take();

        if let Some(css) = self.css.take()
            && let Some(display) = gtk::gdk::Display::default()
        {
            gtk::style_context_remove_provider_for_display(&display, &css);
        }

        autohide::forget(&self.window);

        // Detach the CenterBox explicitly so the module roots receive their
        // destroy signal before the window itself goes away.
        self.window.set_child(None::<&gtk::Widget>);
        self.window.destroy();
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build(
    application: &gtk::Application,
    bar_settings: &BarSettings,
    monitor: Option<&gtk::gdk::Monitor>,
    widget_id: &str,
    config_label: &str,
    host: Rc<dyn BarHost>,
) -> BarWindow {
    let vertical = bar_settings.is_vertical();
    let orientation = if vertical {
        gtk::Orientation::Vertical
    } else {
        gtk::Orientation::Horizontal
    };
    let window = gtk::ApplicationWindow::builder()
        .application(application)
        .title("balkr")
        .build();

    window.set_widget_name(widget_id);
    window.add_css_class("whelk-surface");
    window.set_decorated(false);
    // A layer surface is sized by the compositor -- an exclusive zone, a scale
    // change or a margin all shrink or grow it -- and a non-resizable window
    // ignores those configure events, laying out at its first size instead.
    window.set_resizable(true);

    let bar = gtk::CenterBox::new();
    bar.add_css_class("balkr");
    bar.set_orientation(orientation);
    bar.set_size_request(
        if vertical {
            bar_settings.height.max(1)
        } else {
            -1
        },
        if vertical {
            -1
        } else {
            bar_settings.height.max(1)
        },
    );
    bar.set_tooltip_text(Some(config_label));

    let spacing = bar_settings.spacing.max(0);
    let start = gtk::Box::new(orientation, spacing);
    let center = gtk::Box::new(orientation, spacing);
    let end = gtk::Box::new(orientation, spacing);

    start.add_css_class("whelk-start");
    center.add_css_class("whelk-center");
    end.add_css_class("whelk-end");

    if vertical {
        start.set_halign(gtk::Align::Center);
        center.set_halign(gtk::Align::Center);
        end.set_halign(gtk::Align::Center);
    }

    append_modules(&start, &bar_settings.left, &*host);
    append_modules(&center, &bar_settings.center, &*host);

    let mut readings = append_modules(&end, &bar_settings.right, &*host);

    let configured_clock = bar_settings.module("clock").is_some()
        || bar_settings
            .overflow
            .iter()
            .any(|module| module.kind == "clock");
    let clock_timer = if !configured_clock {
        let clock = gtk::Label::new(None);
        let clock_format = bar_settings
            .clock_format()
            .unwrap_or_else(|| "%H:%M".to_owned());
        let weak_clock = clock.downgrade();
        let source = Rc::new(RefCell::new(None));
        let alive = Rc::new(Cell::new(true));
        let callback_source = source.clone();
        let callback_alive = alive.clone();
        let timer_format = clock_format.clone();

        let timer = gtk::glib::timeout_add_seconds_local(1, move || {
            if !callback_alive.get() {
                return gtk::glib::ControlFlow::Break;
            }

            let Some(clock) = weak_clock.upgrade() else {
                *callback_source.borrow_mut() = None;

                return gtk::glib::ControlFlow::Break;
            };

            update_clock(&clock, &timer_format);

            gtk::glib::ControlFlow::Continue
        });

        *source.borrow_mut() = Some(timer);

        clock.add_css_class("whelk-clock");
        clock.add_css_class("whelk-module");
        update_clock(&clock, &clock_format);
        end.append(&clock);
        readings.push((
            clock.clone().upcast::<gtk::Widget>(),
            crate::bar::KEEP_PRIORITY,
        ));

        Some(TimerSource { source, alive })
    } else {
        None
    };

    let overflow = append_overflow(&end, bar_settings, Rc::clone(&host), vertical);
    let more = build_folded_shelf(&end, vertical);

    bar.set_start_widget(Some(&start));
    bar.set_center_widget(Some(&center));
    bar.set_end_widget(Some(&end));
    window.set_child(Some(&bar));
    build_bar_context_menu(application, &bar, &start, &center, &end, widget_id);

    let css = install_css(bar_settings, widget_id, &*host);

    let use_layer_shell = layer_shell_available();

    if use_layer_shell {
        configure_layer_shell(&window, bar_settings, &bar, monitor);
    } else {
        fallback_size(&window, bar_settings, monitor);
    }

    if bar_settings.keyboard {
        a11y::install_keyboard_navigation(&window, &[start.clone(), center.clone(), end.clone()]);
    }

    let fold_monitor = if use_layer_shell {
        monitor.cloned().or_else(|| {
            gtk::gdk::Display::default()
                .and_then(|display| display.monitors().item(0))
                .and_downcast::<gtk::gdk::Monitor>()
        })
    } else {
        None
    };
    let (margin_start, margin_end) = if vertical {
        (bar_settings.margin_top, bar_settings.margin_bottom)
    } else {
        (bar_settings.margin_left, bar_settings.margin_right)
    };

    let fold_state = Rc::new(FoldState {
        bar: bar.clone(),
        start: start.clone(),
        center: center.clone(),
        end: end.clone(),
        overflow,
        more,
        readings,
        spacing: bar_settings.spacing,
        padding: bar_settings.padding,
        vertical,
        monitor: fold_monitor,
        margin_start,
        margin_end,
        fold_slack: Cell::new(0),
        slack_total: Cell::new(0),
        last_root: Cell::new(0),
        remeasure: Cell::new(false),
        last_fold: RefCell::new(None),
    });
    let fold_timer = fold_after_map(Rc::clone(&fold_state), &window, use_layer_shell);
    window.present();

    autohide::install(&window, bar_settings, monitor);

    BarWindow {
        window,
        clock_timer,
        fold_timer,
        css,
        shape: SurfaceShape {
            bar: bar_settings.clone(),
            content: bar,
            monitor: monitor.cloned(),
            layer_shell: use_layer_shell,
            fold: Some(fold_state),
        },
        fold_check: RefCell::new(None),
    }
}

fn configure_layer_shell(
    window: &gtk::ApplicationWindow,
    bar: &BarSettings,
    content: &gtk::CenterBox,
    monitor: Option<&gtk::gdk::Monitor>,
) {
    window.init_layer_shell();
    window.set_layer(layer_for(bar.layer));
    window.set_namespace(Some("balkr"));

    let edge = edge_for(bar.edge);

    window.set_anchor(edge, true);

    match bar.edge {
        BarEdge::Top | BarEdge::Bottom => {
            window.set_anchor(Edge::Left, true);
            window.set_anchor(Edge::Right, true);
        }
        BarEdge::Left | BarEdge::Right => {
            window.set_anchor(Edge::Top, true);
            window.set_anchor(Edge::Bottom, true);
        }
    }

    window.set_margin(Edge::Top, bar.margin_top);
    window.set_margin(Edge::Right, bar.margin_right);
    window.set_margin(Edge::Bottom, bar.margin_bottom);
    window.set_margin(Edge::Left, bar.margin_left);
    window.set_exclusive_zone(if bar.exclusive {
        bar_thickness(bar, content)
    } else {
        -1
    });
    window.set_keyboard_mode(if asks_for_keyboard(bar) {
        KeyboardMode::OnDemand
    } else {
        KeyboardMode::None
    });

    if let Some(monitor) = monitor {
        window.set_monitor(Some(monitor));
    }

    apply_surface_size(window, bar, content, monitor);
}

/// Whether the bar must be able to receive the keyboard.
///
/// `#:keyboard?` asks for it explicitly.  A `start` key needs it without being
/// asked: its popover opens on a search field.  A Wi-Fi or Bluetooth panel
/// needs it too while it is enabled: its second page is a password field or a
/// confirmation, and both are typed or pressed.  The request is made when the
/// surface is created rather than when the popover opens, because a compositor
/// grants on-demand focus on a click -- and the click that opens the panel is
/// the one that has to grant it.
fn asks_for_keyboard(bar: &BarSettings) -> bool {
    bar.keyboard
        || [&bar.left, &bar.center, &bar.right, &bar.overflow]
            .into_iter()
            .flatten()
            .any(|module| {
                module.kind == "start"
                    || (matches!(module.kind.as_str(), "wifi" | "bluetooth" | "network")
                        && module.boolean("panel?").unwrap_or(true))
            })
}

fn bar_thickness(bar: &BarSettings, content: &gtk::CenterBox) -> i32 {
    if !bar.is_vertical() {
        return bar.height.max(1);
    }

    let (_, natural, _, _) = content.measure(gtk::Orientation::Horizontal, -1);

    natural.max(bar.height).max(1)
}

/// Size an ordinary toplevel to the output.
///
/// Without layer shell the bar is not anchored to anything: it takes the
/// output's length for itself, so a host that cannot place a layer surface still
/// gets a bar across the screen instead of a 720 px one.  A display that is
/// resized therefore has to tell the window its new length; a layer surface is
/// resized by the compositor and only needs its default size kept in step.
fn fallback_size(
    window: &gtk::ApplicationWindow,
    bar: &BarSettings,
    monitor: Option<&gtk::gdk::Monitor>,
) {
    let vertical = bar.is_vertical();
    let (output_width, output_height) = sizing_monitor(monitor)
        .map(|monitor| monitor.geometry())
        .filter(|geometry| geometry.width() > 0 && geometry.height() > 0)
        .map(|geometry| (geometry.width(), geometry.height()))
        .unwrap_or((720, 720));

    window.set_default_size(
        if vertical {
            bar.height.max(32)
        } else {
            output_width
        },
        if vertical {
            output_height
        } else {
            bar.height.max(32)
        },
    );
}

/// The output a surface is sized against: the one the monitor rule placed it
/// on, or the display's first output when the compositor is choosing (a
/// `default` rule, or a start before any output has been announced).
///
/// An output that has just been unplugged keeps its object but loses its
/// extent, and is no answer at all: the rebuild that retires this bar comes
/// first, and until then the surface keeps the size it has.
fn sizing_monitor(monitor: Option<&gtk::gdk::Monitor>) -> Option<gtk::gdk::Monitor> {
    if let Some(monitor) = monitor {
        return monitor.is_valid().then(|| monitor.clone());
    }

    gtk::gdk::Display::default()
        .and_then(|display| display.monitors().item(0))
        .and_downcast::<gtk::gdk::Monitor>()
}

fn apply_surface_size(
    window: &gtk::ApplicationWindow,
    bar: &BarSettings,
    content: &gtk::CenterBox,
    monitor: Option<&gtk::gdk::Monitor>,
) {
    let Some(monitor) = sizing_monitor(monitor) else {
        return;
    };
    let geometry = monitor.geometry();

    if geometry.width() <= 0 || geometry.height() <= 0 {
        return;
    }

    let (width, height) = match bar.edge {
        BarEdge::Top | BarEdge::Bottom => {
            (geometry.width() - bar.margin_left - bar.margin_right, -1)
        }
        BarEdge::Left | BarEdge::Right => (
            bar_thickness(bar, content),
            geometry.height() - bar.margin_top - bar.margin_bottom,
        ),
    };

    window.set_default_size(width.max(1), if height < 0 { -1 } else { height.max(1) });
}

pub(crate) fn edge_for(edge: BarEdge) -> Edge {
    match edge {
        BarEdge::Top => Edge::Top,
        BarEdge::Bottom => Edge::Bottom,
        BarEdge::Left => Edge::Left,
        BarEdge::Right => Edge::Right,
    }
}

pub(crate) fn layer_for(layer: BarLayer) -> Layer {
    match layer {
        BarLayer::Background => Layer::Background,
        BarLayer::Bottom => Layer::Bottom,
        BarLayer::Top => Layer::Top,
        BarLayer::Overlay => Layer::Overlay,
    }
}

pub fn layer_shell_available() -> bool {
    let Some(display) = gtk::gdk::Display::default() else {
        return false;
    };

    display.backend().is_wayland() && gtk4_layer_shell::is_supported()
}

fn append_modules(
    section: &gtk::Box,
    modules: &[ModuleSpec],
    host: &dyn BarHost,
) -> Vec<(gtk::Widget, i32)> {
    let mut readings = Vec::new();

    for module in modules {
        if let Some(widget) = host.module(module) {
            section.append(&widget);
            readings.push((
                widget.upcast::<gtk::Widget>(),
                crate::bar::module_priority(module),
            ));
        }
    }

    readings
}

fn append_overflow(
    end: &gtk::Box,
    bar_settings: &BarSettings,
    host: Rc<dyn BarHost>,
    vertical: bool,
) -> Option<OverflowRow> {
    if bar_settings.overflow.is_empty() {
        return None;
    }

    let expanded = bar_settings.overflow_expanded;
    let orientation = if vertical {
        gtk::Orientation::Vertical
    } else {
        gtk::Orientation::Horizontal
    };
    let overflow = gtk::Box::new(orientation, bar_settings.spacing.max(0));
    overflow.add_css_class("whelk-overflow");

    if vertical {
        overflow.set_halign(gtk::Align::Center);
    } else {
        overflow.set_valign(gtk::Align::Center);
    }

    append_modules(&overflow, &bar_settings.overflow, &*host);

    let (closed_icon, open_icon) = if vertical {
        (crate::icons::CHEVRON_UP, crate::icons::CHEVRON_DOWN)
    } else {
        (crate::icons::CHEVRON_LEFT, crate::icons::CHEVRON_RIGHT)
    };
    let toggle = gtk::ToggleButton::new();
    let icon = crate::icons::image(closed_icon);

    toggle.set_child(Some(&icon));
    toggle.add_css_class("flat");
    toggle.add_css_class("whelk-overflow-toggle");

    if vertical {
        toggle.set_halign(gtk::Align::Center);
    } else {
        toggle.set_valign(gtk::Align::Center);
    }

    toggle.set_active(expanded);
    overflow.set_visible(expanded);
    crate::icons::show(&icon, if expanded { open_icon } else { closed_icon });
    toggle.set_tooltip_text(Some(if expanded {
        "Extra items · click to hide"
    } else {
        "Extra items · click to show"
    }));

    let overflow_for_toggle = overflow.clone();
    let icon_for_toggle = icon.clone();
    toggle.connect_toggled(move |button| {
        let expanded = button.is_active();

        overflow_for_toggle.set_visible(expanded);
        host.save_overflow(expanded);
        crate::icons::show(
            &icon_for_toggle,
            if expanded { open_icon } else { closed_icon },
        );
        button.set_tooltip_text(Some(if expanded {
            "Extra items · click to hide"
        } else {
            "Extra items · click to show"
        }));
    });

    end.append(&overflow);
    end.append(&toggle);

    Some(OverflowRow {
        shelf: overflow,
        toggle,
    })
}

struct OverflowRow {
    shelf: gtk::Box,
    toggle: gtk::ToggleButton,
}

struct FoldedShelf {
    button: gtk::MenuButton,
    count: gtk::Label,
    shelf: gtk::Box,
}

fn build_folded_shelf(end: &gtk::Box, vertical: bool) -> FoldedShelf {
    let shelf = gtk::Box::new(gtk::Orientation::Vertical, 4);

    shelf.add_css_class("whelk-overflow-box");

    let popover = gtk::Popover::new();

    popover.set_child(Some(&shelf));

    let count = gtk::Label::new(Some("+1"));

    count.add_css_class("whelk-folded-count");

    let button = gtk::MenuButton::new();

    button.set_child(Some(&count));
    button.add_css_class("flat");
    button.add_css_class("whelk-overflow-more");
    button.set_tooltip_text(Some("Readings that did not fit"));
    button.set_popover(Some(&popover));
    button.set_visible(false);

    if vertical {
        button.set_halign(gtk::Align::Center);
    }

    barmodule::attach_exclusive_popover(&button, &popover);
    end.append(&button);

    FoldedShelf {
        button,
        count,
        shelf,
    }
}

struct FoldState {
    bar: gtk::CenterBox,
    start: gtk::Box,
    center: gtk::Box,
    end: gtk::Box,
    overflow: Option<OverflowRow>,
    more: FoldedShelf,
    readings: Vec<(gtk::Widget, i32)>,
    spacing: i32,
    padding: i32,
    vertical: bool,
    /// The output whose logical extent bounds the bar.  The bar widget can
    /// measure wider than the output when its natural content is too large;
    /// the fit pass must use the output, not that over-wide measurement.
    monitor: Option<gtk::gdk::Monitor>,
    margin_start: i32,
    margin_end: i32,
    /// Extra room reserved after a measured overflow.  A layer surface lets a
    /// wide child overhang the output, so its first measurement can include the
    /// whole unfolded row; remembering that excess keeps the next fold from
    /// putting the same readings back.
    fold_slack: Cell<i32>,
    slack_total: Cell<i32>,
    last_root: Cell<i32>,
    /// Set when the output's extent changed: the allocation and the overhang
    /// measured at that instant belong to the old screen, so the next fold
    /// takes no reserve from them and reacquires one from the measurement that
    /// follows.
    remeasure: Cell<bool>,
    /// What the last applied fold was made from, so a timer can ask again
    /// without moving widgets when nothing about the fit changed -- including
    /// a label that grew without changing the kept set.
    last_fold: RefCell<Option<FoldSignature>>,
}

#[derive(PartialEq, Eq)]
struct FoldSignature {
    extent: i32,
    fixed: i32,
    total: i32,
    kept: Vec<usize>,
}

fn fold_after_map(
    state: Rc<FoldState>,
    window: &gtk::ApplicationWindow,
    follow_content: bool,
) -> Option<TimerSource> {
    let armed = Rc::new(Cell::new(false));
    let fold_timer = follow_content.then(TimerSource::new);
    let timer_source = fold_timer.as_ref().map(|timer| Rc::clone(&timer.source));
    let timer_alive = fold_timer.as_ref().map(|timer| Rc::clone(&timer.alive));

    let map_state = Rc::clone(&state);

    window.connect_map(move |_| {
        if armed.replace(true) {
            return;
        }

        // Readings fill in after the surface maps: `niri` can hand the bar a
        // width before the clock, network or battery label has measured its
        // final text.  The first fold runs shortly after map; a layer surface
        // then checks the fit again as readings arrive, while the fallback
        // window keeps the single fold so GTK's natural-width negotiation
        // cannot make a narrow bar oscillate.
        if let (Some(source), Some(alive)) = (&timer_source, &timer_alive) {
            let state = Rc::clone(&map_state);
            let alive = Rc::clone(alive);

            let timer = gtk::glib::timeout_add_seconds_local(1, move || {
                if !alive.get() {
                    return gtk::glib::ControlFlow::Break;
                }

                collapse_end(&state);

                gtk::glib::ControlFlow::Continue
            });

            *source.borrow_mut() = Some(timer);
        }

        let state = Rc::clone(&map_state);

        gtk::glib::timeout_add_local_once(Duration::from_millis(100), move || {
            collapse_end(&state);
        });
    });

    fold_timer
}

fn widget_extent(widget: &gtk::Widget, vertical: bool) -> i32 {
    if !widget.is_visible() {
        return 0;
    }

    let (extent, axis) = if vertical {
        (widget.height(), gtk::Orientation::Vertical)
    } else {
        (widget.width(), gtk::Orientation::Horizontal)
    };

    if extent > 0 {
        return extent;
    }

    let (_, natural, _, _) = widget.measure(axis, -1);

    natural.max(0)
}

fn reading_extent(widget: &gtk::Widget, vertical: bool) -> i32 {
    let extent = widget_extent(widget, vertical);

    if extent > 0 { extent } else { 24 }
}

/// The width a reading wants, measured even while it is folded into the
/// popover.  The fold budget uses [`reading_extent`] because a hidden widget
/// has no allocation; the content signature uses this so hiding a reading does
/// not look like the reading itself became narrower.
fn natural_extent(widget: &gtk::Widget, vertical: bool) -> i32 {
    let axis = if vertical {
        gtk::Orientation::Vertical
    } else {
        gtk::Orientation::Horizontal
    };
    let (_, natural, _, _) = widget.measure(axis, -1);

    natural.max(0)
}

fn collapse_end(state: &FoldState) {
    let measured = if state.vertical {
        state.bar.height()
    } else {
        state.bar.width()
    };
    let monitor_extent = state.monitor.as_ref().map(|monitor| {
        let geometry = monitor.geometry();

        if state.vertical {
            geometry.height() - state.margin_start - state.margin_end
        } else {
            geometry.width() - state.margin_start - state.margin_end
        }
    });
    // A layer surface can let its content make the bar widget wider than the
    // output; such a measurement must not be used as the space available, or
    // each fold would change the measurement and feed itself.  The compositor's
    // logical extent is the stable authority there.  The fallback has no
    // monitor in its fold state and keeps the measured window width.
    let root_extent = monitor_extent
        .filter(|extent| *extent > 1)
        .unwrap_or(measured);

    if root_extent <= 1 || state.readings.is_empty() {
        return;
    }

    // A changed extent invalidates both the bar's allocation and the overhang
    // measured from it.  Taking the reserve from this measurement would let a
    // bar that just got narrower keep room it no longer overhangs, so the
    // reserve is dropped here and reacquired from the next measurement.
    let remeasure = state.remeasure.replace(false);
    let root_changed = state.last_root.replace(root_extent) != root_extent;

    if remeasure || root_changed {
        state.fold_slack.set(0);
        state.slack_total.set(0);
    }

    let readings: Vec<crate::bar::Reading> = state
        .readings
        .iter()
        .map(|(widget, priority)| crate::bar::Reading {
            width: reading_extent(widget, state.vertical),
            priority: *priority,
        })
        .collect();
    // Measure the content the row would have without folding, so a title or a
    // custom label that grew and later shrank is visible as a content change,
    // not as a side effect of moving a reading into the popover.
    let total_width = state
        .readings
        .iter()
        .map(|(widget, _)| natural_extent(widget, state.vertical).max(24))
        .sum::<i32>()
        + state.spacing * (readings.len() as i32 - 1).max(0);

    let excess = if remeasure {
        0
    } else {
        (measured - root_extent).max(0)
    };
    let (slack, slack_total) = crate::bar::fit_reserve(
        state.fold_slack.get(),
        excess,
        total_width,
        state.slack_total.get(),
    );
    state.fold_slack.set(slack);
    state.slack_total.set(slack_total);

    let mut used_by_others = widget_extent(state.start.upcast_ref::<gtk::Widget>(), state.vertical)
        + widget_extent(state.center.upcast_ref::<gtk::Widget>(), state.vertical)
        + 2 * state.padding.max(0);

    if let Some(overflow) = &state.overflow {
        used_by_others += widget_extent(overflow.shelf.upcast_ref::<gtk::Widget>(), state.vertical)
            + widget_extent(overflow.toggle.upcast_ref::<gtk::Widget>(), state.vertical);
    }

    let available = (root_extent - used_by_others - 16 - state.fold_slack.get()).max(0);
    let kept = crate::bar::fold_visible(&readings, available, state.spacing);
    let signature = FoldSignature {
        extent: root_extent,
        fixed: used_by_others,
        total: total_width,
        kept: kept.clone(),
    };

    if state.last_fold.borrow().as_ref() == Some(&signature) {
        return;
    }

    while let Some(child) = state.more.shelf.first_child() {
        state.more.shelf.remove(&child);
    }

    let row = state.end.clone().upcast::<gtk::Widget>();

    for (widget, _) in &state.readings {
        if widget.parent().as_ref() == Some(&row) {
            state.end.remove(widget);
        }
    }

    for index in kept.iter().rev() {
        if let Some((widget, _)) = state.readings.get(*index) {
            state.end.prepend(widget);
        }
    }

    for (index, (widget, _)) in state.readings.iter().enumerate() {
        if !kept.contains(&index) {
            state.more.shelf.append(widget);
        }
    }

    let folded = state.readings.len() - kept.len();

    if folded > 0 {
        state.more.count.set_text(&format!("+{folded}"));
        state.more.button.set_tooltip_text(Some(&format!(
            "{folded} reading{} did not fit · click to see {}",
            if folded == 1 { "" } else { "s" },
            if folded == 1 { "it" } else { "them" }
        )));
    }

    state.more.button.set_visible(folded > 0);
    *state.last_fold.borrow_mut() = Some(signature);
}

fn build_bar_context_menu(
    application: &gtk::Application,
    bar: &gtk::CenterBox,
    start: &gtk::Box,
    center: &gtk::Box,
    end: &gtk::Box,
    widget_id: &str,
) {
    let popover = gtk::Popover::new();

    popover.set_autohide(true);
    popover.set_has_arrow(false);
    popover.add_css_class("balkr-menu-popover");

    if !widget_id.is_empty() {
        popover.add_css_class(&format!("balkr-menu-{widget_id}"));
    }

    popover.set_parent(bar);
    barmodule::watch_popover(&popover);

    let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);

    menu.add_css_class("balkr-menu");

    let heading = gtk::Label::new(Some("balkr"));
    heading.add_css_class("balkr-menu-heading");
    heading.set_xalign(0.0);
    heading.set_margin_start(8);
    heading.set_margin_end(8);
    heading.set_margin_top(4);
    heading.set_margin_bottom(4);

    // The family's verbs, in the order the menu shows them: the job, the icon,
    // and the one line that does it.
    let verbs: [MenuVerb; 5] = [
        (
            icons::SEARCH,
            "Search everything…",
            "Applications, files, windows and the web (hittir)",
            || actions::open_launcher(None),
        ),
        (
            icons::WALLPAPER,
            "Next wallpaper",
            "Step to the next picture (skyla)",
            actions::wallpaper,
        ),
        (
            icons::WIDGETS,
            "Widgets",
            "Show or hide the widget cards (gagn)",
            actions::widgets,
        ),
        (
            icons::NOTIFICATIONS,
            "Notifications",
            "Show or hide the notification centre (gna)",
            actions::notifications,
        ),
        (
            icons::SLEEP,
            "Night light",
            "Warm the screen at night (kveld)",
            actions::night_light,
        ),
    ];
    let divider = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let edit = barmodule::menu_row(icons::SETTINGS, "Edit settings…");
    let reload = barmodule::menu_row(icons::RESTART, "Reload settings");

    divider.add_css_class("balkr-menu-divider");
    menu.append(&heading);

    for (icon, label, tooltip, run) in verbs {
        let row = barmodule::menu_row(icon, label);
        let popover = popover.clone();

        row.set_tooltip_text(Some(tooltip));
        row.connect_clicked(move |_| {
            run();
            popover.popdown();
        });
        menu.append(&row);
    }

    menu.append(&divider);
    menu.append(&edit);
    menu.append(&reload);
    popover.set_child(Some(&menu));

    let application_for_edit = application.clone();
    let popover_for_edit = popover.clone();

    edit.connect_clicked(move |_| {
        application_for_edit.activate_action("settings", None);
        popover_for_edit.popdown();
    });

    let application_for_reload = application.clone();
    let popover_for_reload = popover.clone();

    reload.connect_clicked(move |_| {
        application_for_reload.activate_action("reload", None);
        popover_for_reload.popdown();
    });

    let gesture = gtk::GestureClick::new();

    gesture.set_button(gtk::gdk::BUTTON_SECONDARY);

    let bar_for_pick = bar.clone();
    let start = start.clone().upcast::<gtk::Widget>();
    let center = center.clone().upcast::<gtk::Widget>();
    let end = end.clone().upcast::<gtk::Widget>();

    gesture.connect_pressed(move |_, _, x, y| {
        let root = bar_for_pick.clone().upcast::<gtk::Widget>();
        let target = bar_for_pick.pick(x, y, gtk::PickFlags::DEFAULT);
        let structural = target.as_ref().is_some_and(|target| {
            target == &root
                || target == &start
                || target == &center
                || target == &end
                || within(target, &start)
        });

        if !structural {
            return;
        }

        barmodule::close_popovers(Some(&popover));
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.popup();
    });
    bar.add_controller(gesture);
}

/// Whether `widget` is `ancestor` or lives inside it.  The start key is a
/// button inside its box, so a right-click on the key has to walk up to the
/// box the menu's hit test knows.
fn within(widget: &gtk::Widget, ancestor: &gtk::Widget) -> bool {
    let mut current = Some(widget.clone());

    while let Some(widget) = current {
        if &widget == ancestor {
            return true;
        }

        current = widget.parent();
    }

    false
}

fn update_clock(label: &gtk::Label, format: &str) {
    let text = gtk::glib::DateTime::now_local()
        .and_then(|now| now.format(format))
        .map(|formatted| formatted.to_string())
        .unwrap_or_else(|_| "--:--".to_owned());

    label.set_text(&text);
}

fn install_css(bar: &BarSettings, widget_id: &str, host: &dyn BarHost) -> Option<gtk::CssProvider> {
    let display = gtk::gdk::Display::default()?;
    let base = "
        .whelk-surface {
            background-color: transparent;
        }
        .whelk-clock {
            font-weight: 600;
            font-feature-settings: \"tnum\";
        }
        .whelk-menu-row {
            padding: 6px 10px;
            min-height: 22px;
            border-radius: 6px;
        }
        .whelk-menu-row:hover {
            background-color: alpha(currentColor, 0.10);
        }
        .balkr-menu-divider {
            min-height: 1px;
            margin: 4px 6px;
            background-color: alpha(currentColor, 0.12);
        }
        .whelk-overflow-box {
            padding: 6px;
        }
        .whelk-module {
            min-height: 22px;
            border-radius: 6px;
            transition: background-color 120ms ease-in-out;
        }
        .whelk-module:hover {
            background-color: alpha(currentColor, 0.10);
        }
        /* A key that paints its own hover, or a group of keys that each do,
           must not also light up the pill around them: two nested highlights
           read as a smudge rather than a button. */
        .whelk-module.whelk-start:hover,
        .whelk-module.whelk-media-controls:hover {
            background-color: transparent;
        }
        .whelk-label {
            font-feature-settings: \"tnum\";
        }
        .whelk-battery.warning {
            color: #ffb340;
        }
        .whelk-battery.critical {
            color: #ff5f56;
            font-weight: bold;
        }
        .whelk-wifi.off, .whelk-bluetooth.off, .whelk-network.off, .whelk-night-light.off, .whelk-kveld.off {
            opacity: 0.55;
        }
        .whelk-window {
            font-weight: 600;
        }
        .whelk-workspace.inactive {
            opacity: 0.62;
        }
        .whelk-workspace.empty {
            opacity: 0.38;
        }
        .whelk-media-controls button {
            color: inherit;
            padding: 0 2px;
            min-width: 18px;
            min-height: 18px;
            border-radius: 4px;
        }
        .whelk-media-controls button:hover {
            background-color: alpha(currentColor, 0.12);
        }
        ";
    let generated = host.css(bar, widget_id);
    let (foreground, background) = style::surface_palette(bar);
    let menu_radius = bar.menu_radius;
    let module_radius = bar.module_radius;
    // A bar has a unique CSS id, and its popovers are separate toplevels.  The
    // id therefore goes on the popover itself, not only on the window: with
    // two bars, the last provider must not repaint the other bar's menus.
    let bar_scope = if widget_id.is_empty() {
        String::new()
    } else {
        format!("window#{widget_id} ")
    };
    let menu_popover = if widget_id.is_empty() {
        "balkr-menu-popover".to_owned()
    } else {
        format!("balkr-menu-{widget_id}")
    };
    let radio_popover = if widget_id.is_empty() {
        "balkr-radio-panel".to_owned()
    } else {
        format!("balkr-radio-{widget_id}")
    };
    let menu = format!(
        "popover.{menu_popover} > contents {{
            padding: 6px;
            color: {foreground};
            background-color: {background};
            border: 1px solid alpha({foreground}, 0.14);
            border-radius: {menu_radius}px;
        }}
        .{menu_popover} .balkr-menu {{
            padding: 4px;
        }}
        .{menu_popover} .balkr-menu-heading {{
            font-weight: 700;
            color: alpha({foreground}, 0.62);
        }}
        .{menu_popover} .balkr-menu .whelk-menu-row {{
            color: {foreground};
        }}
        .{menu_popover} .balkr-menu .whelk-menu-row:hover {{
            background-color: alpha({foreground}, 0.10);
        }}"
    );
    // The static sheet has a few historically fixed radii.  These later rules
    // make the configuration the owner of every module-shaped surface, without
    // rewriting the whole sheet as a format string.
    let radii = format!(
        "{bar_scope}.whelk-module {{ border-radius: {module_radius}px; }}
         .{menu_popover} .whelk-menu-row {{ border-radius: {module_radius}px; }}
         {bar_scope}menubutton.whelk-overflow-more > button {{ border-radius: {module_radius}px; }}"
    );
    // The radio panels are small surfaces of their own: the bar's paper and
    // ink, the configured menu radius, and flat rows that do not inherit the
    // theme's chunky button chrome.
    let radio = format!(
        "popover.{radio_popover} > contents {{
            padding: 0;
            color: {foreground};
            background-color: {background};
            border: 1px solid alpha({foreground}, 0.14);
            border-radius: {menu_radius}px;
            box-shadow: 0 8px 24px rgba(0, 0, 0, 0.22);
        }}
        .{radio_popover} .balkr-radio-title {{
            font-weight: 700;
            font-size: 1.05em;
        }}
        .{radio_popover} .balkr-radio-status {{
            font-weight: 600;
        }}
        .{radio_popover} .balkr-radio-detail {{
            opacity: 0.72;
        }}
        .{radio_popover} .balkr-radio-actions {{
            margin-top: 2px;
        }}
        .{radio_popover} .balkr-radio-extra {{
            margin-top: 2px;
        }}
        .{radio_popover} .balkr-radio-action {{
            min-height: 28px;
            padding: 0 8px;
            border-radius: {module_radius}px;
            color: {foreground};
        }}
        .{radio_popover} .balkr-radio-action:hover {{
            background-color: alpha({foreground}, 0.10);
        }}
        .{radio_popover} .balkr-radio-scroll {{
            background: transparent;
            border: none;
        }}
        .{radio_popover} .balkr-radio-list {{
            padding: 2px 0;
        }}
        .{radio_popover} .balkr-radio-row {{
            min-height: 34px;
            padding: 4px 6px;
            border-radius: {module_radius}px;
            color: {foreground};
        }}
        .{radio_popover} .balkr-radio-row:hover {{
            background-color: alpha({foreground}, 0.10);
        }}
        .{radio_popover} .balkr-radio-row-title {{
            font-weight: 600;
        }}
        .{radio_popover} .balkr-radio-row.connected .balkr-radio-row-title {{
            font-weight: 700;
        }}
        .{radio_popover} .balkr-radio-row-detail {{
            opacity: 0.70;
            font-size: 0.9em;
        }}
        .{radio_popover} .balkr-radio-row-trailing {{
            opacity: 0.65;
            font-size: 0.9em;
        }}
        .{radio_popover} .balkr-radio-row-action {{
            min-width: 22px;
            min-height: 22px;
            padding: 0 4px;
            border-radius: {module_radius}px;
            color: {foreground};
            opacity: 0.70;
        }}
        .{radio_popover} .balkr-radio-row-action:hover {{
            background-color: alpha({foreground}, 0.12);
            opacity: 1;
        }}
        .{radio_popover} .balkr-radio-message {{
            opacity: 0.80;
        }}
        .{radio_popover} .balkr-radio-message.error {{
            color: #ff7b72;
            opacity: 1;
            font-weight: 600;
        }}
        .{radio_popover} .balkr-radio-notice {{
            opacity: 0.65;
            padding: 4px 6px;
        }}
        .{radio_popover} .balkr-radio-page-title {{
            font-weight: 700;
        }}
        .{radio_popover} .balkr-radio-page-detail {{
            opacity: 0.72;
        }}
        .{radio_popover} separator {{
            background-color: alpha({foreground}, 0.12);
            min-height: 1px;
            margin: 3px 0;
        }}"
    );
    // The overflow chrome is part of the bar, so it takes the bar's ink too.
    // Left to the theme, the chevron is dark on a dark bar and the folded
    // count is a white theme pill.
    let chrome = format!(
        "{bar_scope}button.whelk-overflow-toggle {{
            color: {foreground};
            background: none;
            border-width: 0;
            box-shadow: none;
            padding: 0 4px;
            min-width: 0;
            min-height: 22px;
        }}
        {bar_scope}button.whelk-overflow-toggle:hover {{
            background-color: alpha({foreground}, 0.12);
            border-radius: {module_radius}px;
        }}
        {bar_scope}button.whelk-overflow-toggle:checked {{
            background-color: alpha({foreground}, 0.18);
            border-radius: {module_radius}px;
        }}
        {bar_scope}menubutton.whelk-overflow-more > button {{
            color: {foreground};
            background: none;
            background-color: alpha({foreground}, 0.10);
            background-image: none;
            border-width: 0;
            border-radius: {module_radius}px;
            box-shadow: none;
            padding: 0 5px;
            min-height: 22px;
        }}
        {bar_scope}menubutton.whelk-overflow-more > button:hover {{
            background-color: alpha({foreground}, 0.16);
        }}
        {bar_scope}label.whelk-folded-count,
        {bar_scope}menubutton.whelk-overflow-more .whelk-folded-count {{
            color: {foreground};
            font-weight: 600;
        }}"
    );
    let css = gtk::CssProvider::new();

    css.load_from_string(&format!(
        "{base}\n{menu}\n{radio}\n{chrome}\n{radii}\n{generated}"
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
    use std::collections::BTreeMap;

    fn module(kind: &str) -> ModuleSpec {
        ModuleSpec {
            kind: kind.to_owned(),
            options: BTreeMap::new(),
        }
    }

    #[test]
    fn dropping_a_timer_source_stops_its_callback() {
        let timer = TimerSource::new();
        let alive = Rc::clone(&timer.alive);

        drop(timer);

        assert!(!alive.get(), "a dropped source must stop its callback");
    }

    #[test]
    fn a_start_key_asks_for_the_keyboard_without_being_told() {
        let mut bar = BarSettings::default();

        assert!(!asks_for_keyboard(&bar));

        bar.right.push(module("clock"));
        assert!(
            !asks_for_keyboard(&bar),
            "a reading that needs no typing must not ask for the keyboard"
        );

        // The radio panels ask for the keyboard on demand: their second page
        // is a password or a confirmation.  A bar that opted out of the panel
        // does not.
        bar.right.push(module("wifi"));
        assert!(
            asks_for_keyboard(&bar),
            "the Wi-Fi password page needs the keyboard"
        );
        bar.right
            .last_mut()
            .expect("wifi")
            .options
            .insert("panel?".to_owned(), crate::bar::SchemeValue::Bool(false));
        assert!(
            !asks_for_keyboard(&bar),
            "a reading with no panel has nothing to type into"
        );
        bar.right.pop();

        bar.right.push(module("bluetooth"));
        assert!(
            asks_for_keyboard(&bar),
            "the Bluetooth confirmation page needs the keyboard"
        );
        bar.right.pop();

        bar.right.push(module("network"));
        assert!(
            asks_for_keyboard(&bar),
            "the network panel's question page needs the keyboard"
        );
        bar.right.pop();

        bar.overflow.push(module("start"));
        assert!(
            asks_for_keyboard(&bar),
            "the menu's search field needs the keyboard even from the shelf"
        );

        bar.keyboard = true;
        assert!(asks_for_keyboard(&bar));
    }
}
