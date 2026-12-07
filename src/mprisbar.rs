// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The now-playing bar module and its media controls popover.
//!
//! A tile that says what is playing and opens a compact media panel on click,
//! backed by the player's own MPRIS interface: no `playerctl` subprocess, no
//! polling of one process per player, and controls that go to the player rather
//! than to a command that has to find it again.
//!
//! `#:player "auto"` follows whichever player last reported it was playing, so
//! a bar switches from a paused video to the music that starts behind it.
//! Primary click opens the media-controls popover (with transport buttons,
//! seek bar, player switcher when more than one player is on the bus, and an
//! option to open Orpheus or the configured player command); middle click is
//! next and right click is previous, with the wheel doing the same two.  A
//! configuration that named `#:on-click-middle`, `#:on-click-right` or scroll
//! commands keeps its own command for those inputs, while `#:on-click` (or
//! `#:open-command`) becomes the launch option inside the popover unless
//! `#:panel? #f` disables the popup.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::bar::{BarSettings, ModuleSpec};
use crate::barmodule::{self, ModuleHost};
use crate::command;
use crate::format;
use crate::icons;
use crate::modules::ModuleContext;
use crate::mpris::{self, Control, Mpris, PlayerSummary, Reading};
use crate::session;
use crate::sources;
use crate::style;

pub const DEFAULT_INTERVAL_SECONDS: u32 = 1;
pub const DEFAULT_FORMAT: &str = "{icon} {title}";
pub const DEFAULT_MAX_LENGTH: i32 = 40;
pub const DEFAULT_ART_SIZE: i32 = 16;
const PANEL_ART_SIZE: i32 = 52;
const SEEK_DEBOUNCE: Duration = Duration::from_millis(60);
const DEFAULT_TOOLTIP: &str =
    "{title}\n{artist} — {album}\n{position} / {length}  ({progress})\nplayer: {player}";
pub const DEFAULT_ORPHEUS_COMMAND: &str =
    "emacsclient -c -a '' --eval \"(progn (require 'orpheus) (orpheus))\"";

/// The command and label for the "open player" row inside the popover.
pub fn open_action(module: &ModuleSpec, has_emacsclient: bool) -> Option<(String, String)> {
    if module.boolean("open-command") == Some(false) {
        return None;
    }

    if let Some(explicit) = module.text("open-command") {
        let trimmed = explicit.trim();

        if trimmed.is_empty() {
            return None;
        }

        let label = open_label(module, trimmed);

        return Some((label, trimmed.to_owned()));
    }

    if module.boolean("panel?").unwrap_or(true)
        && let Some(on_click) = module.text("on-click")
    {
        let trimmed = on_click.trim();

        if !trimmed.is_empty() {
            let label = open_label(module, trimmed);

            return Some((label, trimmed.to_owned()));
        }
    }

    if has_emacsclient {
        let label = open_label(module, DEFAULT_ORPHEUS_COMMAND);

        return Some((label, DEFAULT_ORPHEUS_COMMAND.to_owned()));
    }

    None
}

fn open_label(module: &ModuleSpec, command_line: &str) -> String {
    if let Some(label) = module
        .text("open-label")
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
    {
        return label;
    }

    if command_line.to_ascii_lowercase().contains("orpheus") {
        "Open Orpheus".to_owned()
    } else {
        "Open player".to_owned()
    }
}

/// Remove `on-click` from the bar tile when the popover owns primary click,
/// so clicking the tile opens the media controls rather than spawning Orpheus
/// directly.
pub fn panel_module_spec(module: &ModuleSpec, panel_enabled: bool) -> ModuleSpec {
    let mut spec = module.clone();

    if panel_enabled {
        spec.options.remove("on-click");
    }

    spec
}

pub fn player_status_line(reading: &Reading) -> String {
    if !reading.available() {
        return "No media player".to_owned();
    }

    let player = reading.player.as_deref().unwrap_or("player");

    format!("{player} · {}", reading.playback.name())
}

pub fn track_subtitle(reading: &Reading) -> String {
    let artist = reading.track.artist.trim();
    let album = reading.track.album.trim();

    match (artist.is_empty(), album.is_empty()) {
        (false, false) => format!("{artist} — {album}"),
        (false, true) => artist.to_owned(),
        (true, false) => album.to_owned(),
        (true, true) => String::new(),
    }
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let panel_enabled = module.boolean("panel?").unwrap_or(true);
    let host_spec = panel_module_spec(module, panel_enabled);
    let spec = module.clone();
    let (root, host) = ModuleHost::new(
        &host_spec,
        DEFAULT_INTERVAL_SECONDS,
        context.spacing,
        context.icon_font.as_deref(),
    );

    // The cover goes before the reading, so it is appended before the host
    // adds the label.
    let art = art_picture(module);

    if let (Some(picture), Some(module_root)) = (art.as_ref(), host.root()) {
        module_root.append(picture);
    }

    if let Some(label) = host.add_label() {
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_xalign(0.0);
    }

    let open = open_action(module, session::program_in_path("emacsclient").is_some());
    let panel = panel_enabled.then(|| MprisPanel::new(&root, context, open));

    let last_art: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
    let wanted = module.text("player");
    let auto_player = wanted
        .as_deref()
        .map(str::trim)
        .is_none_or(|name| name.is_empty() || name == mpris::AUTO);
    let weak_host = host.downgrade();
    let paint_spec = spec.clone();
    let paint_art = art.clone();
    let paint_last_art = Rc::clone(&last_art);
    let paint_panel = panel.clone();

    let mpris = Mpris::start(wanted, move |reading| {
        if let Some(host) = weak_host.upgrade() {
            paint(&paint_spec, &host, &paint_art, &paint_last_art, reading);
        }

        if let Some(panel) = paint_panel.as_ref() {
            panel.paint(reading, auto_player);
        }
    });

    if let Some(panel) = panel.as_ref() {
        panel.bind_mpris(&root, &host, &mpris, auto_player);
    }

    // Paint the empty reading now: the bus answers asynchronously, and a module
    // that never painted would sit on the bar as a blank gap.
    let initial = mpris.reading();

    paint(&spec, &host, &art, &last_art, &initial);

    if let Some(panel) = panel.as_ref() {
        panel.paint(&initial, auto_player);
    }

    attach_controls(&root, &host, &mpris, panel.is_some());

    let weak_mpris = Rc::downgrade(&mpris);
    host.start(move |_host| {
        // The proxies tell the bar about every change that is announced; the
        // position is the one thing that has to be asked for.
        if let Some(mpris) = weak_mpris.upgrade() {
            mpris.poll_position();
        }
    });

    // The module owns the view; the view owns the proxies.  Dropping the root
    // must therefore drop the view, which is what unsubscribes from the bus.
    let view = Rc::new(RefCell::new(Some(mpris)));

    root.connect_destroy(move |_| drop(view.borrow_mut().take()));

    Some(root)
}

/// A compact transport applet: previous, play/pause and next as three flat
/// buttons in the bar.
///
/// It is the same [`Mpris`] engine as the now-playing tile, so it follows the
/// configured player and changes its play mark when the player does.  With no
/// player the buttons stay in place but are insensitive, which keeps the bar's
/// layout still while a media player starts or stops.
pub fn controls_module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let (root, host) = ModuleHost::new(
        module,
        DEFAULT_INTERVAL_SECONDS,
        context.spacing,
        context.icon_font.as_deref(),
    );
    let previous = control_button(icons::MPRIS_PREVIOUS, "Previous track");
    let play_image = icons::image(icons::MPRIS_PLAY);
    let play = gtk::Button::new();

    play.add_css_class("flat");
    play.set_child(Some(&play_image));
    play.set_tooltip_text(Some("Play or pause"));
    play.update_property(&[gtk::accessible::Property::Label("Play or pause")]);

    let next = control_button(icons::MPRIS_NEXT, "Next track");

    root.add_css_class("whelk-media-controls");
    root.append(&previous);
    root.append(&play);
    root.append(&next);
    root.set_sensitive(false);

    let weak_host = host.downgrade();
    let weak_play_image = play_image.downgrade();
    let mpris = Mpris::start(module.text("player"), move |reading| {
        if let Some(image) = weak_play_image.upgrade() {
            icons::show(
                &image,
                if reading.playback.is_playing() {
                    icons::MPRIS_PAUSE
                } else {
                    icons::MPRIS_PLAY
                },
            );
        }

        let Some(host) = weak_host.upgrade() else {
            return;
        };
        let Some(root) = host.root() else {
            return;
        };

        root.set_sensitive(reading.available());

        let title = reading.track.title.trim();
        let artist = reading.track.artist.trim();
        let tooltip = if !reading.available() {
            "No media player".to_owned()
        } else if artist.is_empty() {
            title.to_owned()
        } else if title.is_empty() {
            artist.to_owned()
        } else {
            format!("{title}\n{artist}")
        };

        root.set_tooltip_text(Some(&tooltip));
    });

    for (button, control) in [
        (&previous, Control::Previous),
        (&play, Control::PlayPause),
        (&next, Control::Next),
    ] {
        let mpris = Rc::clone(&mpris);

        button.connect_clicked(move |_| mpris.control(control));
    }

    let weak_mpris = Rc::downgrade(&mpris);
    host.start(move |_host| {
        if let Some(mpris) = weak_mpris.upgrade() {
            mpris.poll_position();
        }
    });

    let view = Rc::new(RefCell::new(Some(mpris)));

    root.connect_destroy(move |_| drop(view.borrow_mut().take()));

    Some(root)
}

#[derive(Clone)]
struct MprisPanel {
    popover: gtk::Popover,
    art: gtk::Picture,
    last_art: Rc<RefCell<Option<PathBuf>>>,
    status_label: gtk::Label,
    title_label: gtk::Label,
    subtitle_label: gtk::Label,
    seek_box: gtk::Box,
    seek_scale: gtk::Scale,
    pos_label: gtk::Label,
    len_label: gtk::Label,
    updating_seek: Rc<Cell<bool>>,
    pending_seek: Rc<RefCell<Option<gtk::glib::SourceId>>>,
    transport_box: gtk::Box,
    previous_button: gtk::Button,
    play_button: gtk::Button,
    play_image: gtk::Image,
    stop_button: gtk::Button,
    next_button: gtk::Button,
    players_section: gtk::Box,
    players_box: gtk::Box,
    mpris: Rc<RefCell<Option<Weak<Mpris>>>>,
}

impl MprisPanel {
    fn new(root: &gtk::Box, context: &ModuleContext, open: Option<(String, String)>) -> Self {
        let popover = gtk::Popover::new();
        let scope = popover_scope(&context.widget_id);

        popover.set_has_arrow(false);
        popover.add_css_class("balkr-mpris-panel");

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

        content.add_css_class("balkr-mpris-body");
        content.set_margin_start(12);
        content.set_margin_end(12);
        content.set_margin_top(10);
        content.set_margin_bottom(10);
        content.set_width_request(300);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 10);

        header.set_valign(gtk::Align::Center);

        let art = gtk::Picture::new();

        art.add_css_class("balkr-mpris-cover");
        art.set_content_fit(gtk::ContentFit::Cover);
        art.set_can_shrink(true);
        art.set_size_request(PANEL_ART_SIZE, PANEL_ART_SIZE);
        art.set_valign(gtk::Align::Center);
        art.set_visible(false);

        let meta = gtk::Box::new(gtk::Orientation::Vertical, 2);

        meta.set_hexpand(true);
        meta.set_valign(gtk::Align::Center);

        let status_label = gtk::Label::new(Some("No media player"));

        status_label.set_xalign(0.0);
        status_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        status_label.add_css_class("balkr-mpris-status");

        let title_label = gtk::Label::new(Some("Nothing playing"));

        title_label.set_xalign(0.0);
        title_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title_label.set_max_width_chars(30);
        title_label.add_css_class("balkr-mpris-title");

        let subtitle_label = gtk::Label::new(None);

        subtitle_label.set_xalign(0.0);
        subtitle_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        subtitle_label.set_max_width_chars(32);
        subtitle_label.add_css_class("balkr-mpris-subtitle");
        subtitle_label.set_visible(false);

        meta.append(&status_label);
        meta.append(&title_label);
        meta.append(&subtitle_label);
        header.append(&art);
        header.append(&meta);

        let seek_box = gtk::Box::new(gtk::Orientation::Vertical, 2);

        seek_box.add_css_class("balkr-mpris-seek");

        let seek_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 1.0);

        seek_scale.set_draw_value(false);
        seek_scale.set_hexpand(true);

        let times = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let pos_label = gtk::Label::new(Some("0:00"));
        let len_label = gtk::Label::new(Some("0:00"));

        pos_label.set_xalign(0.0);
        pos_label.add_css_class("balkr-mpris-time");
        len_label.set_xalign(1.0);
        len_label.set_hexpand(true);
        len_label.add_css_class("balkr-mpris-time");
        times.append(&pos_label);
        times.append(&len_label);

        seek_box.append(&seek_scale);
        seek_box.append(&times);

        let transport_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);

        transport_box.set_halign(gtk::Align::Center);
        transport_box.add_css_class("balkr-mpris-transport");

        let previous_button = transport_button(icons::MPRIS_PREVIOUS, "Previous track");
        let play_image = icons::image(icons::MPRIS_PLAY);
        let play_button = gtk::Button::new();

        play_button.add_css_class("flat");
        play_button.add_css_class("balkr-mpris-control");
        play_button.add_css_class("balkr-mpris-play");
        play_button.set_child(Some(&play_image));
        play_button.set_tooltip_text(Some("Play or pause"));
        play_button.update_property(&[gtk::accessible::Property::Label("Play or pause")]);

        let stop_button = transport_button(icons::MPRIS_STOP, "Stop");
        let next_button = transport_button(icons::MPRIS_NEXT, "Next track");

        transport_box.append(&previous_button);
        transport_box.append(&play_button);
        transport_box.append(&stop_button);
        transport_box.append(&next_button);

        let players_section = gtk::Box::new(gtk::Orientation::Vertical, 4);

        players_section.set_visible(false);

        let players_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);

        players_box.add_css_class("balkr-mpris-players");
        players_section.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        players_section.append(&players_box);

        content.append(&header);
        content.append(&seek_box);
        content.append(&transport_box);
        content.append(&players_section);

        if let Some((label, command_line)) = open {
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

            let open_button = barmodule::menu_row(icons::MPD, &label);

            open_button.add_css_class("balkr-mpris-action");

            let popover_weak = popover.downgrade();

            open_button.connect_clicked(move |_| {
                if let Some(popover) = popover_weak.upgrade() {
                    popover.popdown();
                }

                let command_line = command_line.clone();

                gtk::glib::timeout_add_local_once(barmodule::ACTION_GRACE, move || {
                    command::spawn(&command_line);
                });
            });
            content.append(&open_button);
        }

        popover.set_child(Some(&content));

        let pending_seek: Rc<RefCell<Option<gtk::glib::SourceId>>> = Rc::new(RefCell::new(None));
        let pending_for_destroy = Rc::clone(&pending_seek);

        root.connect_destroy(move |_| {
            if let Some(source) = pending_for_destroy.borrow_mut().take() {
                sources::remove(source);
            }
        });

        Self {
            popover,
            art,
            last_art: Rc::new(RefCell::new(None)),
            status_label,
            title_label,
            subtitle_label,
            seek_box,
            seek_scale,
            pos_label,
            len_label,
            updating_seek: Rc::new(Cell::new(false)),
            pending_seek,
            transport_box,
            previous_button,
            play_button,
            play_image,
            stop_button,
            next_button,
            players_section,
            players_box,
            mpris: Rc::new(RefCell::new(None)),
        }
    }

    fn bind_mpris(&self, root: &gtk::Box, host: &ModuleHost, mpris: &Rc<Mpris>, auto_player: bool) {
        *self.mpris.borrow_mut() = Some(Rc::downgrade(mpris));

        for (button, control) in [
            (&self.previous_button, Control::Previous),
            (&self.play_button, Control::PlayPause),
            (&self.stop_button, Control::Stop),
            (&self.next_button, Control::Next),
        ] {
            let mpris = Rc::clone(mpris);

            button.connect_clicked(move |_| mpris.control(control));
        }

        {
            let updating = Rc::clone(&self.updating_seek);
            let pending = Rc::clone(&self.pending_seek);
            let pos_label = self.pos_label.clone();
            let mpris = Rc::downgrade(mpris);

            self.seek_scale.connect_value_changed(move |scale| {
                if updating.get() {
                    return;
                }

                let position_us = (scale.value().max(0.0) * 1_000_000.0) as i64;

                pos_label.set_text(&mpris::format_time(position_us));

                if let Some(previous) = pending.borrow_mut().take() {
                    sources::remove(previous);
                }

                let pending_clear = Rc::clone(&pending);
                let mpris = mpris.clone();
                let source = gtk::glib::timeout_add_local_once(SEEK_DEBOUNCE, move || {
                    *pending_clear.borrow_mut() = None;

                    if let Some(mpris) = mpris.upgrade() {
                        mpris.seek_to(position_us);
                    }
                });

                *pending.borrow_mut() = Some(source);
            });
        }

        {
            let mpris = Rc::downgrade(mpris);
            let panel = self.clone();

            self.popover.connect_map(move |_| {
                if let Some(mpris) = mpris.upgrade() {
                    mpris.poll_position();
                    panel.paint(&mpris.reading(), auto_player);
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

    fn paint(&self, reading: &Reading, auto_player: bool) {
        self.status_label.set_text(&player_status_line(reading));

        let title = reading.track.title.trim();

        self.title_label.set_text(if !reading.available() {
            "Nothing playing"
        } else if title.is_empty() {
            "Unknown track"
        } else {
            title
        });

        let subtitle = track_subtitle(reading);

        self.subtitle_label.set_text(&subtitle);
        self.subtitle_label
            .set_visible(reading.available() && !subtitle.is_empty());

        paint_art(&self.art, &self.last_art, reading.track.art_url.as_deref());

        icons::show(
            &self.play_image,
            if reading.playback.is_playing() {
                icons::MPRIS_PAUSE
            } else {
                icons::MPRIS_PLAY
            },
        );

        let available = reading.available();

        self.transport_box.set_sensitive(available);

        let has_length = available && reading.track.length_us > 0;

        self.seek_box.set_visible(available);
        self.seek_scale.set_sensitive(has_length);

        if self.pending_seek.borrow().is_none() {
            let length_secs = if has_length {
                (reading.track.length_us as f64 / 1_000_000.0).max(1.0)
            } else {
                1.0
            };
            let pos_secs = if has_length {
                (reading.position_us as f64 / 1_000_000.0).clamp(0.0, length_secs)
            } else {
                0.0
            };

            self.updating_seek.set(true);
            self.seek_scale.set_range(0.0, length_secs);
            self.seek_scale.set_value(pos_secs);
            self.updating_seek.set(false);
            self.pos_label
                .set_text(&mpris::format_time(reading.position_us));
        }

        let length_text = if has_length {
            mpris::format_time(reading.track.length_us)
        } else {
            "--:--".to_owned()
        };

        self.len_label.set_text(&length_text);

        self.paint_players(auto_player);
    }

    fn paint_players(&self, auto_player: bool) {
        while let Some(child) = self.players_box.first_child() {
            self.players_box.remove(&child);
        }

        if !auto_player {
            self.players_section.set_visible(false);
            return;
        }

        let players: Vec<PlayerSummary> = self
            .mpris
            .borrow()
            .as_ref()
            .and_then(Weak::upgrade)
            .map(|mpris| mpris.players())
            .unwrap_or_default();

        if players.len() <= 1 {
            self.players_section.set_visible(false);
            return;
        }

        for player in players {
            let button = gtk::Button::with_label(&player.name);

            button.add_css_class("flat");
            button.add_css_class("balkr-mpris-player");

            if player.active {
                button.add_css_class("active");
            }

            let mpris = self.mpris.borrow().clone();
            let bus_name = player.bus_name;

            button.connect_clicked(move |_| {
                if let Some(mpris) = mpris.as_ref().and_then(Weak::upgrade) {
                    mpris.select_player(&bus_name);
                }
            });
            self.players_box.append(&button);
        }

        self.players_section.set_visible(true);
    }
}

fn transport_button(icon: &str, label: &str) -> gtk::Button {
    let button = control_button(icon, label);

    button.add_css_class("balkr-mpris-control");

    button
}

/// One transport button: a bundled icon, a tooltip, and the same name for a
/// screen reader.  The bar's own transport marks are drawn, never typed.
fn control_button(icon: &str, label: &str) -> gtk::Button {
    let button = gtk::Button::new();

    button.add_css_class("flat");
    button.set_child(Some(&icons::image(icon)));
    button.set_tooltip_text(Some(label));
    button.update_property(&[gtk::accessible::Property::Label(label)]);

    button
}

fn art_picture(module: &ModuleSpec) -> Option<gtk::Picture> {
    if !module.boolean("art?").unwrap_or(false) {
        return None;
    }

    let size = module
        .integer("art-size")
        .unwrap_or(i64::from(DEFAULT_ART_SIZE))
        .clamp(8, 128) as i32;
    let picture = gtk::Picture::new();

    picture.add_css_class("whelk-art");
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.set_can_shrink(true);
    picture.set_size_request(size, size);
    picture.set_valign(gtk::Align::Center);
    picture.set_visible(false);

    Some(picture)
}

fn paint(
    module: &ModuleSpec,
    host: &ModuleHost,
    art: &Option<gtk::Picture>,
    last_art: &Rc<RefCell<Option<PathBuf>>>,
    reading: &Reading,
) {
    let show_off = module.boolean("show-off?").unwrap_or(false);

    if !reading.available() && !show_off {
        host.set_visible(false);

        if let Some(picture) = art {
            picture.set_visible(false);
        }

        return;
    }

    host.set_visible(true);

    let max_length = module
        .integer("max-length")
        .unwrap_or(i64::from(DEFAULT_MAX_LENGTH))
        .clamp(0, i64::from(i32::MAX)) as i32;
    let title = if max_length > 0 {
        format::truncate_utf8(&reading.track.title, max_length)
    } else {
        reading.track.title.clone()
    };
    let player = reading.player.clone().unwrap_or_default();
    let art_url = reading.track.art_url.clone().unwrap_or_default();
    let position = mpris::format_time(reading.position_us);
    let length = mpris::format_time(reading.track.length_us);
    let progress = format!(
        "{}%",
        mpris::progress_percent(reading.position_us, reading.track.length_us)
    );
    let values = [
        ("player", player.as_str()),
        ("title", title.as_str()),
        ("artist", reading.track.artist.as_str()),
        ("album", reading.track.album.as_str()),
        ("state", reading.playback.name()),
        ("position", position.as_str()),
        ("length", length.as_str()),
        ("progress", progress.as_str()),
        ("art", art_url.as_str()),
    ];

    let icon = module
        .text("icon")
        .unwrap_or_else(|| reading.playback.icon().to_owned());
    host.present_with(DEFAULT_FORMAT, &icon, Some(DEFAULT_TOOLTIP), &values);

    if let Some(picture) = art {
        paint_art(picture, last_art, reading.track.art_url.as_deref());
    }
}

fn paint_art(picture: &gtk::Picture, last_art: &Rc<RefCell<Option<PathBuf>>>, url: Option<&str>) {
    let path = url.and_then(mpris::art_path);

    if path.is_none() {
        picture.set_visible(false);

        return;
    }

    if last_art.borrow().as_ref() != path.as_ref() {
        if let Some(path) = path.as_ref() {
            picture.set_filename(Some(path));
        }

        *last_art.borrow_mut() = path;
    }

    picture.set_visible(true);
}

fn attach_controls(root: &gtk::Box, host: &ModuleHost, mpris: &Rc<Mpris>, has_panel: bool) {
    let actions = &host.settings().actions;
    let mut pointer = has_panel;

    for (button, control, configured) in [
        (
            gtk::gdk::BUTTON_PRIMARY,
            Control::PlayPause,
            has_panel || actions.primary.is_some(),
        ),
        (
            gtk::gdk::BUTTON_MIDDLE,
            Control::Next,
            actions.middle.is_some(),
        ),
        (
            gtk::gdk::BUTTON_SECONDARY,
            Control::Previous,
            actions.secondary.is_some(),
        ),
    ] {
        if configured {
            // The popover or the configuration's own command already owns this
            // button.
            continue;
        }

        attach_press(root, button, mpris, control);
        pointer = true;
    }

    if !actions.has_scroll() {
        attach_wheel(root, mpris);
        pointer = true;
    }

    if pointer {
        root.set_cursor_from_name(Some("pointer"));
    }
}

fn attach_press(root: &gtk::Box, button: u32, mpris: &Rc<Mpris>, control: Control) {
    let gesture = gtk::GestureClick::new();
    let mpris = Rc::clone(mpris);

    gesture.set_button(button);
    gesture.connect_pressed(move |_, _, _, _| {
        mpris.control(control);
    });
    root.add_controller(gesture);
}

fn attach_wheel(root: &gtk::Box, mpris: &Rc<Mpris>) {
    let controller = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let mpris = Rc::clone(mpris);

    controller.connect_scroll(move |_, _, dy| {
        if dy < 0.0 {
            mpris.control(Control::Next);
        } else if dy > 0.0 {
            mpris.control(Control::Previous);
        }

        gtk::glib::Propagation::Stop
    });
    root.add_controller(controller);
}

fn popover_scope(widget_id: &str) -> String {
    if widget_id.is_empty() {
        "balkr-mpris-panel".to_owned()
    } else {
        format!("balkr-mpris-{widget_id}")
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
        .{scope} .balkr-mpris-status {{
            font-size: 0.85em;
            opacity: 0.68;
        }}
        .{scope} .balkr-mpris-title {{
            font-weight: 700;
            font-size: 1.02em;
        }}
        .{scope} .balkr-mpris-subtitle {{
            font-size: 0.9em;
            opacity: 0.74;
        }}
        .{scope} .balkr-mpris-cover {{
            border-radius: {module_radius}px;
        }}
        .{scope} .balkr-mpris-time {{
            font-size: 0.82em;
            opacity: 0.68;
            font-feature-settings: \"tnum\";
        }}
        .{scope} .balkr-mpris-seek scale trough {{
            min-height: 5px;
            border-radius: 999px;
            background-color: alpha({foreground}, 0.16);
        }}
        .{scope} .balkr-mpris-seek scale highlight {{
            min-height: 5px;
            border-radius: 999px;
            background-color: {accent};
        }}
        .{scope} .balkr-mpris-seek scale slider {{
            min-width: 13px;
            min-height: 13px;
            border-radius: 999px;
            background-color: {foreground};
        }}
        .{scope} .balkr-mpris-control {{
            min-width: 34px;
            min-height: 34px;
            border-radius: 999px;
            color: {foreground};
        }}
        .{scope} .balkr-mpris-control.balkr-mpris-play {{
            background-color: alpha({foreground}, 0.12);
        }}
        .{scope} .balkr-mpris-control:hover {{
            background-color: alpha({foreground}, 0.18);
        }}
        .{scope} .balkr-mpris-player {{
            min-height: 24px;
            padding: 2px 8px;
            border-radius: {module_radius}px;
            font-size: 0.86em;
            color: {foreground};
            opacity: 0.72;
        }}
        .{scope} .balkr-mpris-player.active {{
            opacity: 1;
            font-weight: 600;
            background-color: alpha({accent}, 0.22);
        }}
        .{scope} .balkr-mpris-player:hover {{
            background-color: alpha({foreground}, 0.10);
        }}
        .{scope} .balkr-mpris-action {{
            color: {foreground};
            border-radius: {module_radius}px;
        }}
        .{scope} .balkr-mpris-action:hover {{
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
    use crate::bar::SchemeValue;
    use crate::mpris::{Playback, Track};
    use std::collections::BTreeMap;

    fn spec(entries: &[(&str, SchemeValue)]) -> ModuleSpec {
        let mut options = BTreeMap::new();

        for (key, value) in entries {
            options.insert((*key).to_owned(), value.clone());
        }

        ModuleSpec {
            kind: "mpris".to_owned(),
            options,
        }
    }

    #[test]
    fn panel_claims_on_click_as_a_popup_option() {
        let configured = spec(&[(
            "on-click",
            SchemeValue::Text("emacsclient -c --eval \"(orpheus)\"".to_owned()),
        )]);
        let stripped = panel_module_spec(&configured, true);

        assert!(!stripped.options.contains_key("on-click"));
        assert_eq!(
            open_action(&configured, false),
            Some((
                "Open Orpheus".to_owned(),
                "emacsclient -c --eval \"(orpheus)\"".to_owned()
            ))
        );

        let kept = panel_module_spec(&configured, false);

        assert!(kept.options.contains_key("on-click"));
    }

    #[test]
    fn open_action_falls_back_to_orpheus_when_emacsclient_exists() {
        let bare = spec(&[]);

        assert_eq!(
            open_action(&bare, true),
            Some((
                "Open Orpheus".to_owned(),
                DEFAULT_ORPHEUS_COMMAND.to_owned()
            ))
        );
        assert_eq!(open_action(&bare, false), None);

        let disabled = spec(&[("open-command", SchemeValue::Bool(false))]);

        assert_eq!(open_action(&disabled, true), None);

        let custom = spec(&[("open-command", SchemeValue::Text("kitty rmpc".to_owned()))]);

        assert_eq!(
            open_action(&custom, true),
            Some(("Open player".to_owned(), "kitty rmpc".to_owned()))
        );
    }

    #[test]
    fn status_and_subtitle_stay_clean_when_fields_are_missing() {
        let empty = Reading::default();

        assert_eq!(player_status_line(&empty), "No media player");
        assert_eq!(track_subtitle(&empty), "");

        let playing = Reading {
            player: Some("spotify".to_owned()),
            track: Track {
                artist: "Kavinsky".to_owned(),
                album: "OutRun".to_owned(),
                ..Track::default()
            },
            playback: Playback::Playing,
            ..Reading::default()
        };

        assert_eq!(player_status_line(&playing), "spotify · playing");
        assert_eq!(track_subtitle(&playing), "Kavinsky — OutRun");
    }
}
