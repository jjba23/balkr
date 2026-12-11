// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! Watching the outputs, and deciding what a change means.
//!
//! GTK reports a screen that was plugged in or unplugged as a change to the
//! display's monitor list, and a screen that was resized, rescaled or rotated as
//! `invalidate` on the monitor itself.  Neither is a safe place to rebuild a
//! surface: they are emitted from the compositor's configure path, and docking a
//! laptop sends a burst of them.  This module turns that stream into one answer
//! on the main loop, after the model has settled, and gives an answer only when
//! something the bar cares about actually changed.
//!
//! The answer is the smallest one that is correct.  A different set of outputs
//! means the monitor rules have to be evaluated again and the windows built
//! again ([`Change::Layout`]).  The same outputs at another extent or scale only
//! need their size re-applied ([`Change::Geometry`]), which keeps the readings,
//! their timers and the stylesheet alive.  A signal that changed nothing is
//! [`Change::Same`], and the program does nothing at all.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::sources;

/// How long the watch lets the output model settle before answering.  A
/// compositor announces a hotplug as several events in a row -- the monitor
/// list, then one invalidation per screen -- and each of them restarts this
/// clock, so the program reacts to the layout the user ended up with rather than
/// to every step on the way to it.
pub const SETTLE_MS: u64 = 250;

/// The handlers this watch put on one monitor.
type MonitorHandlers = Vec<(gtk::gdk::Monitor, Vec<gtk::glib::SignalHandlerId>)>;

/// What the listener is told: which kind of change it is, and the outputs it is
/// a change to.
type Listener = Box<dyn Fn(Change, &[Output])>;

/// One output, as far as the bar is concerned: which connector it is, how large
/// its logical extent is and what it scales by.
///
/// Position is deliberately not part of it.  A screen dragged to another place
/// on the desktop is the same screen, and nothing the bar lays out depends on
/// where it sits -- so moving an output is not a redraw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub connector: String,
    pub width: i32,
    pub height: i32,
    pub scale: i32,
}

impl Output {
    pub fn new(connector: impl Into<String>, width: i32, height: i32, scale: i32) -> Self {
        Self {
            connector: connector.into(),
            width: width.max(0),
            height: height.max(0),
            // An output that is being torn down reports no scale; reading that
            // as 1 keeps it from looking like a rescale of the screen.
            scale: scale.max(1),
        }
    }

    /// The one-line form a log message uses, e.g. `DP-1 2560x1440@1`.
    pub fn describe(&self) -> String {
        format!(
            "{} {}x{}@{}",
            self.connector, self.width, self.height, self.scale
        )
    }
}

/// What a settled observation of the output model means for the bars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The same outputs, at the same extent and scale.
    Same,
    /// The same outputs, with a different extent or scale.  The surfaces stay
    /// where they are; their size is applied again.
    Geometry,
    /// A different set of outputs, or the same set in another order.  The
    /// monitor rules have to be evaluated again and the windows built again.
    Layout,
}

/// Compare the outputs the bars were placed for with the outputs attached now.
///
/// The connector order matters: a bar's monitor rule is resolved to an index
/// into this list, so the same screens in another order place the bars
/// differently and are a layout change.
pub fn classify(previous: &[Output], next: &[Output]) -> Change {
    let reordered = previous.len() != next.len()
        || previous
            .iter()
            .zip(next)
            .any(|(before, after)| before.connector != after.connector);

    if reordered {
        return Change::Layout;
    }

    let resized = previous.iter().zip(next).any(|(before, after)| {
        before.width != after.width || before.height != after.height || before.scale != after.scale
    });

    if resized {
        Change::Geometry
    } else {
        Change::Same
    }
}

/// The outputs a log line names, or `none`.
pub fn describe(outputs: &[Output]) -> String {
    if outputs.is_empty() {
        return "none".to_owned();
    }

    outputs
        .iter()
        .map(Output::describe)
        .collect::<Vec<_>>()
        .join(", ")
}

/// A live watch on a display's outputs.
///
/// Dropping it disconnects every handler and cancels an answer that has not
/// been delivered yet: a program that is shutting down must not be told about a
/// hotplug while it is tearing its windows down.
pub struct Watch {
    inner: Rc<Inner>,
}

struct Inner {
    model: gtk::gio::ListModel,
    /// The monitor-list handler.  `None` only while the watch is being built.
    model_handler: RefCell<Option<gtk::glib::SignalHandlerId>>,
    /// One entry per monitor in the list, with the handlers this watch put on
    /// it.  A monitor that leaves the list is disconnected here, so a long-lived
    /// bar does not collect handlers on screens nobody looks at any more.
    handlers: RefCell<MonitorHandlers>,
    /// What the bars were last placed for.
    last: RefCell<Vec<Output>>,
    /// The pending answer, if one is waiting for the model to settle.
    pending: RefCell<Option<gtk::glib::SourceId>>,
    /// Whether an empty model has already been given one chance to fill in.
    deferred: Cell<bool>,
    listener: Listener,
}

impl Watch {
    /// Watch `display`'s outputs and call `listener` on the main loop whenever
    /// the outputs the bars were placed for are no longer the outputs attached.
    pub fn install<F>(display: &gtk::gdk::Display, listener: F) -> Self
    where
        F: Fn(Change, &[Output]) + 'static,
    {
        let model = display.monitors();
        let inner = Rc::new(Inner {
            model: model.clone(),
            model_handler: RefCell::new(None),
            handlers: RefCell::new(Vec::new()),
            last: RefCell::new(Vec::new()),
            pending: RefCell::new(None),
            deferred: Cell::new(false),
            listener: Box::new(listener),
        });

        let weak = Rc::downgrade(&inner);
        let handler = model.connect_items_changed(move |_, _, _, _| {
            if let Some(inner) = weak.upgrade() {
                // A new monitor's invalidations only reach this watch once it
                // is subscribed, so follow the list before scheduling.
                inner.resubscribe();
                inner.schedule();
            }
        });

        *inner.model_handler.borrow_mut() = Some(handler);
        *inner.last.borrow_mut() = inner.outputs();
        inner.resubscribe();

        Self { inner }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.inner.stop();
    }
}

impl Inner {
    /// The outputs attached right now, in the model's order.
    fn outputs(&self) -> Vec<Output> {
        let mut outputs = Vec::with_capacity(self.model.n_items() as usize);

        for index in 0..self.model.n_items() {
            let Some(monitor) = self.model.item(index).and_downcast::<gtk::gdk::Monitor>() else {
                continue;
            };

            outputs.push(output_of(&monitor));
        }

        outputs
    }

    /// Follow the monitors the list holds now.  Handlers on screens that left
    /// the list are disconnected; screens that arrived are subscribed.
    fn resubscribe(self: &Rc<Self>) {
        let mut current = Vec::with_capacity(self.model.n_items() as usize);

        for index in 0..self.model.n_items() {
            if let Some(monitor) = self.model.item(index).and_downcast::<gtk::gdk::Monitor>() {
                current.push(monitor);
            }
        }

        let mut handlers = self.handlers.borrow_mut();

        handlers.retain_mut(|(monitor, ids)| {
            if current.contains(monitor) {
                return true;
            }

            for id in ids.drain(..) {
                monitor.disconnect(id);
            }

            false
        });

        for monitor in current {
            if handlers.iter().any(|(kept, _)| kept == &monitor) {
                continue;
            }

            let ids = subscribe(self, &monitor);

            handlers.push((monitor, ids));
        }
    }

    /// Ask for one answer once the display has settled.  Another signal
    /// restarts the wait, so a burst is one answer and not one per event.
    fn schedule(self: &Rc<Self>) {
        let mut pending = self.pending.borrow_mut();

        if let Some(source) = pending.take() {
            sources::remove(source);
        }

        let weak = Rc::downgrade(self);
        let source =
            gtk::glib::timeout_add_local_once(Duration::from_millis(SETTLE_MS), move || {
                let Some(inner) = weak.upgrade() else {
                    return;
                };

                *inner.pending.borrow_mut() = None;
                inner.settle();
            });

        *pending = Some(source);
    }

    /// Compare the outputs now with the outputs the bars were placed for and
    /// tell the listener what, if anything, has to happen.
    fn settle(self: &Rc<Self>) {
        let next = self.outputs();
        let previous = self.last.borrow().clone();
        let change = classify(&previous, &next);

        // A display can empty its monitor list for a moment while a dock or a
        // compositor re-announces its state.  Tearing every surface down for
        // that empty list and building it again a moment later is a visible
        // flash; one more look decides whether the screens really went away.
        if change == Change::Layout
            && next.is_empty()
            && !previous.is_empty()
            && !self.deferred.replace(true)
        {
            self.schedule();

            return;
        }

        self.deferred.set(false);

        if change == Change::Same {
            return;
        }

        *self.last.borrow_mut() = next.clone();
        (self.listener)(change, &next);
    }

    /// Disconnect everything and cancel a pending answer.
    fn stop(&self) {
        if let Some(source) = self.pending.borrow_mut().take() {
            sources::remove(source);
        }

        if let Some(handler) = self.model_handler.borrow_mut().take() {
            self.model.disconnect(handler);
        }

        for (monitor, ids) in self.handlers.borrow_mut().drain(..) {
            for id in ids {
                monitor.disconnect(id);
            }
        }
    }
}

/// Subscribe to the three ways one monitor reports a change.
///
/// `invalidate` is the one GDK documents for "this monitor's attributes moved",
/// and the two property notifications cover a backend that updates an extent
/// without invalidating.  All three land on the same debounced answer, so a
/// duplicate costs nothing.
fn subscribe(inner: &Rc<Inner>, monitor: &gtk::gdk::Monitor) -> Vec<gtk::glib::SignalHandlerId> {
    let invalidate = Rc::downgrade(inner);
    let invalidate = monitor.connect_invalidate(move |_| {
        if let Some(inner) = invalidate.upgrade() {
            inner.schedule();
        }
    });

    let geometry = Rc::downgrade(inner);
    let geometry = monitor.connect_geometry_notify(move |_| {
        if let Some(inner) = geometry.upgrade() {
            inner.schedule();
        }
    });

    let scale = Rc::downgrade(inner);
    let scale = monitor.connect_scale_factor_notify(move |_| {
        if let Some(inner) = scale.upgrade() {
            inner.schedule();
        }
    });

    vec![invalidate, geometry, scale]
}

/// One monitor as the bar sees it.  A monitor that is being torn down reports
/// a zero extent, which [`Output::new`] keeps as a zero extent: such a screen
/// must never be mistaken for a resolution change that is worth redrawing.
fn output_of(monitor: &gtk::gdk::Monitor) -> Output {
    let geometry = monitor.geometry();

    Output::new(
        monitor
            .connector()
            .map(|connector| connector.to_string())
            .unwrap_or_default(),
        geometry.width(),
        geometry.height(),
        monitor.scale_factor(),
    )
}
