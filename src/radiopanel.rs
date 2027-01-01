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
//!
//! The panel also carries a list page and a second page for a question (a
//! password, a confirmation).  The reading fills both; this type owns the
//! frame, the scroll, the message line and the keyboard escape.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::barmodule;
use crate::icons;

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
    /// The rows of the list page.  A reading clears and fills this; it is
    /// already inside a scroller, so a long scan does not grow past the screen.
    pub list: gtk::Box,
    /// The container of the question page: a password form or a confirmation.
    pub page: gtk::Box,
    stack: gtk::Stack,
    status: gtk::Label,
    detail: gtk::Label,
    message: gtk::Label,
    toggle: gtk::Button,
    /// The row under the power button that a reading's own verbs live in:
    /// Rescan, Scan, Forget.  Empty until one is added.
    extra: gtk::Box,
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
        content.set_width_request(288);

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

        let list = gtk::Box::new(gtk::Orientation::Vertical, 1);

        list.add_css_class("balkr-radio-list");

        let page = gtk::Box::new(gtk::Orientation::Vertical, 6);

        page.add_css_class("balkr-radio-page");

        let stack = gtk::Stack::new();

        stack.set_hhomogeneous(false);
        stack.set_vhomogeneous(false);
        stack.add_named(&list, Some("list"));
        stack.add_named(&page, Some("page"));

        let scroller = gtk::ScrolledWindow::new();

        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_max_content_height(320);
        scroller.add_css_class("balkr-radio-scroll");
        scroller.set_child(Some(&stack));

        let message = gtk::Label::new(None);

        message.set_xalign(0.0);
        message.set_wrap(true);
        message.set_max_width_chars(36);
        message.add_css_class("balkr-radio-message");
        message.set_visible(false);

        let actions = gtk::Box::new(gtk::Orientation::Vertical, 2);

        actions.add_css_class("balkr-radio-actions");

        let toggle = gtk::Button::with_label(text.toggle);

        toggle.set_has_frame(false);
        toggle.add_css_class("balkr-radio-action");

        let extra = gtk::Box::new(gtk::Orientation::Vertical, 2);

        extra.add_css_class("balkr-radio-extra");
        extra.set_visible(false);

        let settings = gtk::Button::with_label(text.settings);

        settings.set_has_frame(false);
        settings.add_css_class("balkr-radio-action");

        let retry = Rc::new(Cell::new(false));

        {
            let popover = popover.downgrade();
            let on_toggle = Rc::new(on_toggle);
            let on_retry = Rc::new(on_retry);
            let retry = Rc::clone(&retry);

            toggle.connect_clicked(move |_| {
                if retry.get() {
                    on_retry();
                } else {
                    on_toggle();
                }

                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
            });
        }

        {
            let popover = popover.downgrade();

            settings.connect_clicked(move |_| {
                on_settings();

                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
            });
        }

        actions.append(&toggle);
        actions.append(&extra);
        actions.append(&settings);
        content.append(&heading);
        content.append(&status_label);
        content.append(&detail_label);
        content.append(&scroller);
        content.append(&message);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&actions);
        popover.set_child(Some(&content));

        attach_escape(&popover);
        barmodule::watch_popover(&popover);

        let popover_weak = popover.downgrade();

        root.connect_destroy(move |_| {
            if let Some(popover) = popover_weak.upgrade() {
                popover.popdown();
                popover.unparent();
            }
        });

        Self {
            popover,
            list,
            page,
            stack,
            status: status_label,
            detail: detail_label,
            message,
            toggle,
            extra,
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

    /// A line under the list for the result of the last verb.  The next
    /// reading does not clear it; a reading's own message does.
    pub fn set_message(&self, text: &str) {
        self.message.remove_css_class("error");
        self.message.set_text(text);
        self.message.set_visible(!text.is_empty());
    }

    /// The same line, marked as a failure.
    pub fn set_error(&self, text: &str) {
        self.message.add_css_class("error");
        self.message.set_text(text);
        self.message.set_visible(!text.is_empty());
    }

    pub fn clear_message(&self) {
        self.message.remove_css_class("error");
        self.message.set_text("");
        self.message.set_visible(false);
    }

    /// Empty the list page, so a fresh listing can be drawn into it.
    pub fn clear_list(&self) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
    }

    /// Empty the question page before a new question is built.
    pub fn clear_page(&self) {
        while let Some(child) = self.page.first_child() {
            self.page.remove(&child);
        }
    }

    pub fn show_list(&self) {
        self.stack.set_visible_child_name("list");
    }

    pub fn show_page(&self) {
        self.stack.set_visible_child_name("page");
    }

    /// Add a reading's own verb under the power button and return it so the
    /// reading can wire its click.  Rescan, Scan and Forget are all this shape.
    pub fn add_action(&self, label: &str) -> gtk::Button {
        let button = gtk::Button::with_label(label);

        button.set_has_frame(false);
        button.add_css_class("balkr-radio-action");
        self.extra.set_visible(true);
        self.extra.append(&button);

        button
    }

    /// Attach the click that opens this panel.  Wi-Fi and Bluetooth both use
    /// the primary button for it; Bluetooth's secondary click switches the
    /// adapter's power, which is the same switch the panel offers as an option.
    /// A bar surface may have only one grabbing popup at a time, so the other
    /// bar popovers are closed first.
    pub fn attach_click(root: &gtk::Box, popover: &gtk::Popover, button: u32) {
        let gesture = gtk::GestureClick::new();
        let popover = popover.downgrade();

        gesture.set_button(button);
        gesture.connect_pressed(move |_, _, _, _| {
            if let Some(popover) = popover.upgrade() {
                Self::toggle(&popover);
            }
        });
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

/// One row of a radio panel: a leading mark, a title, a detail line and an
/// optional trailing label.  The whole row is a button.
pub fn row(
    icon: Option<&str>,
    title: &str,
    detail: &str,
    trailing: Option<&str>,
    classes: &[&str],
) -> gtk::Button {
    let button = gtk::Button::new();

    button.add_css_class("flat");
    button.add_css_class("balkr-radio-row");
    button.set_halign(gtk::Align::Fill);

    for class in classes {
        button.add_css_class(class);
    }

    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);

    content.set_valign(gtk::Align::Center);

    if let Some(icon) = icon {
        content.append(&icons::image(icon));
    }

    let texts = gtk::Box::new(gtk::Orientation::Vertical, 1);

    texts.set_hexpand(true);

    let title_label = gtk::Label::new(Some(title));

    title_label.set_xalign(0.0);
    title_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title_label.add_css_class("balkr-radio-row-title");
    texts.append(&title_label);

    if !detail.is_empty() {
        let detail_label = gtk::Label::new(Some(detail));

        detail_label.set_xalign(0.0);
        detail_label.set_wrap(true);
        detail_label.set_max_width_chars(30);
        detail_label.add_css_class("balkr-radio-row-detail");
        texts.append(&detail_label);
    }

    content.append(&texts);

    if let Some(trailing) = trailing {
        let trailing_label = gtk::Label::new(Some(trailing));

        trailing_label.set_valign(gtk::Align::Center);
        trailing_label.add_css_class("balkr-radio-row-trailing");
        content.append(&trailing_label);
    }

    button.set_child(Some(&content));

    button
}

/// A quiet line for an empty list or a page's explanation.
pub fn notice(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));

    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_max_width_chars(34);
    label.add_css_class("balkr-radio-notice");

    label
}

/// A question page's first line: the thing being asked.
pub fn page_title(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));

    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_max_width_chars(34);
    label.add_css_class("balkr-radio-page-title");

    label
}

/// A question page's explanation under [`page_title`].
pub fn page_detail(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));

    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_max_width_chars(34);
    label.add_css_class("balkr-radio-page-detail");

    label
}

/// A plain flat button for a question page, so the page does not inherit the
/// theme's chunky button chrome.
pub fn page_button(label: &str) -> gtk::Button {
    let button = gtk::Button::with_label(label);

    button.set_has_frame(false);
    button.add_css_class("balkr-radio-action");

    button
}

/// Escape closes the panel, so a click by accident costs a key rather than a
/// pointer trip back to the reading.
fn attach_escape(popover: &gtk::Popover) {
    let keys = gtk::EventControllerKey::new();
    let weak = popover.downgrade();

    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, key, _, _| {
        if key != gtk::gdk::Key::Escape {
            return gtk::glib::Propagation::Proceed;
        }

        if let Some(popover) = weak.upgrade() {
            popover.popdown();
        }

        gtk::glib::Propagation::Stop
    });
    popover.add_controller(keys);
}
