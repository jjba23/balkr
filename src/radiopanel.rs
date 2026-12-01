// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The small popover a radio reading opens: a status line, a second line of
//! detail, the radio's power control and a door to the desktop's own panel.
//!
//! Wi-Fi and Bluetooth differ in what they read and which click opens this, but
//! not in the panel's shape.  Keeping the shape here means the two readings
//! cannot drift into two different sets of margins, radii and button labels.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::barmodule;

/// The fixed copy of a radio panel: its title and the first state it shows.
/// The reading replaces the state later with [`RadioPanel::set_state`].
pub struct RadioPanelText<'a> {
    /// The bar's unique CSS id; the popover carries it so one bar's stylesheet
    /// cannot paint another bar's panel.  Empty falls back to the shared class.
    pub scope: &'a str,
    pub title: &'a str,
    pub status: &'a str,
    pub detail: &'a str,
    pub toggle: &'a str,
    pub settings: &'a str,
}

/// One radio's quick panel.  The reading owns the labels and decides when to
/// update them; this type owns the popover and the common controls.
pub struct RadioPanel {
    pub popover: gtk::Popover,
    status: gtk::Label,
    detail: gtk::Label,
    toggle: gtk::Button,
    /// Whether the next press of the toggle should retry instead of switching
    /// the radio.  The label alone is not enough: "Retry" must do what it says.
    retry: Rc<Cell<bool>>,
}

impl RadioPanel {
    pub fn new<F, F2, G>(
        root: &gtk::Box,
        text: RadioPanelText<'_>,
        on_toggle: F,
        on_retry: F2,
        on_settings: G,
    ) -> Self
    where
        F: Fn() + 'static,
        F2: Fn() + 'static,
        G: Fn() + 'static,
    {
        let popover = gtk::Popover::new();

        popover.set_has_arrow(false);
        popover.add_css_class("balkr-radio-panel");

        if !text.scope.is_empty() {
            popover.add_css_class(&format!("balkr-radio-{}", text.scope));
        }

        popover.set_parent(root);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 5);

        content.set_margin_start(10);
        content.set_margin_end(10);
        content.set_margin_top(8);
        content.set_margin_bottom(8);
        content.set_width_request(248);

        let heading = gtk::Label::new(Some(text.title));

        heading.set_xalign(0.0);
        heading.add_css_class("balkr-radio-title");

        let status_label = gtk::Label::new(Some(text.status));

        status_label.set_xalign(0.0);
        status_label.add_css_class("balkr-radio-status");

        let detail_label = gtk::Label::new(Some(text.detail));

        detail_label.set_xalign(0.0);
        detail_label.set_wrap(true);
        detail_label.set_max_width_chars(34);
        detail_label.add_css_class("balkr-radio-detail");

        let actions = gtk::Box::new(gtk::Orientation::Vertical, 2);

        actions.add_css_class("balkr-radio-actions");

        let toggle = gtk::Button::with_label(text.toggle);

        toggle.set_has_frame(false);
        toggle.add_css_class("balkr-radio-action");

        let settings = gtk::Button::with_label(text.settings);

        settings.set_has_frame(false);
        settings.add_css_class("balkr-radio-action");

        let retry = Rc::new(Cell::new(false));

        {
            let popover = popover.clone();
            let on_toggle = Rc::new(on_toggle);
            let on_retry = Rc::new(on_retry);
            let retry = Rc::clone(&retry);

            toggle.connect_clicked(move |_| {
                if retry.get() {
                    on_retry();
                } else {
                    on_toggle();
                }

                popover.popdown();
            });
        }

        {
            let popover = popover.clone();

            settings.connect_clicked(move |_| {
                on_settings();
                popover.popdown();
            });
        }

        actions.append(&toggle);
        actions.append(&settings);
        content.append(&heading);
        content.append(&status_label);
        content.append(&detail_label);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&actions);
        popover.set_child(Some(&content));

        barmodule::watch_popover(&popover);

        Self {
            popover,
            status: status_label,
            detail: detail_label,
            toggle,
            retry,
        }
    }

    /// Set the two text lines and the power button's label for the latest
    /// reading.  Empty detail hides the line instead of leaving a blank row.
    /// `retry` makes the next press re-read the radio instead of switching it.
    pub fn set_state(&self, status: &str, detail: &str, toggle_label: &str, retry: bool) {
        self.status.set_text(status);
        self.detail.set_text(detail);
        self.detail.set_visible(!detail.is_empty());
        self.toggle.set_label(toggle_label);
        self.retry.set(retry);
    }

    /// Attach the click that opens this panel.  Wi-Fi uses the primary button;
    /// Bluetooth keeps its primary click for power and uses the secondary one.
    /// A bar surface may have only one grabbing popup at a time, so the other
    /// bar popovers are closed first.
    pub fn attach_click(root: &gtk::Box, popover: &gtk::Popover, button: u32) {
        let gesture = gtk::GestureClick::new();
        let popover = popover.clone();

        gesture.set_button(button);
        gesture.connect_pressed(move |_, _, _, _| Self::toggle(&popover));
        root.add_controller(gesture);
    }

    /// Open or close the panel from the keyboard.  It is the same operation as
    /// a bar click, including closing the other bar popovers first.
    pub fn toggle(popover: &gtk::Popover) {
        if popover.is_visible() {
            popover.popdown();
        } else {
            barmodule::close_popovers(Some(popover));
            popover.popup();
        }
    }
}
