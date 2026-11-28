// whelk-bar -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! A small Start menu for a bar used without a shell.
//!
//! A full desktop menu is a launcher's job.  A standalone bar still needs a way
//! to start a program, so this module reads the ordinary `.desktop` entries and
//! shows their names and `Exec` lines in one popover.  WheLK keeps its richer
//! Start menu (recent items, shell actions, panels) under the same kind, which
//! is why a host's factory is consulted before this one.

use std::path::{Path, PathBuf};

use gtk::prelude::*;
use gtk4 as gtk;

use crate::bar::{BarSettings, ModuleSpec};
use crate::barmodule::{self, ModuleHost};
use crate::command;
use crate::desktop;
use crate::format;
use crate::menuapps;
use crate::modules::ModuleContext;

const DEFAULT_ICON: &str = "view-app-grid-symbolic";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Application {
    pub name: String,
    pub command: String,
}

/// Every launchable desktop entry in `directories`, in name order.  A
/// duplicate name is shown once; the first directory wins, as it does for a
/// desktop id.
pub fn applications_in_dirs(directories: &[PathBuf]) -> Vec<Application> {
    let mut applications = Vec::new();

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

            if applications
                .iter()
                .any(|seen: &Application| seen.name == application.name)
            {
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

    Some(Application {
        name: entry.name,
        command,
    })
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let module = module.clone();
    let (root, host) = ModuleHost::new(&module, 0, context.spacing, context.icon_font.as_deref());

    let button = gtk::MenuButton::new();

    button.set_has_frame(false);
    button.add_css_class("flat");
    button.add_css_class("whelk-start-button");

    let glyph = module
        .text("label")
        .unwrap_or_else(|| DEFAULT_ICON.to_owned());

    if glyph.starts_with("view-") || glyph.contains("-symbolic") {
        let image = gtk::Image::from_icon_name(&glyph);

        image.set_pixel_size(16);
        button.set_child(Some(&image));
    } else {
        let label = gtk::Label::new(None);

        label.set_markup(&format::icon_markup(&glyph, context.icon_font.as_deref()));
        button.set_child(Some(&label));
    }
    button.set_tooltip_text(Some(
        module.text("tooltip").as_deref().unwrap_or("Applications"),
    ));

    let popover = gtk::Popover::new();

    popover.add_css_class("whelk-start-popover");
    popover.set_has_arrow(false);

    let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);

    menu.add_css_class("whelk-menu");

    for application in applications_in_dirs(&desktop::desktop_dirs()) {
        let row = gtk::Button::new();
        let text = gtk::Label::new(Some(&application.name));

        text.set_xalign(0.0);
        text.set_hexpand(true);
        row.set_child(Some(&text));
        row.add_css_class("flat");
        row.add_css_class("whelk-menu-item");
        row.set_halign(gtk::Align::Fill);
        row.set_tooltip_text(Some(&application.command));

        let command_line = application.command;
        let popover_for_click = popover.clone();

        row.connect_clicked(move |_| {
            command::spawn(&command_line);
            popover_for_click.popdown();
        });

        menu.append(&row);
    }

    if menu.first_child().is_none() {
        let empty = gtk::Label::new(Some("No applications found"));

        empty.add_css_class("whelk-menu-item");
        empty.set_sensitive(false);
        menu.append(&empty);
    }

    popover.set_child(Some(&menu));
    button.set_popover(Some(&popover));
    barmodule::attach_exclusive_popover(&button, &popover);
    root.append(&button);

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

fn install_css(bar: &BarSettings) -> Option<gtk::CssProvider> {
    let display = gtk::gdk::Display::default()?;
    let css = gtk::CssProvider::new();
    let foreground = bar.foreground.as_deref().unwrap_or("#ffffff");
    let background = bar.background.as_deref().unwrap_or("#202020");

    css.load_from_string(&format!(
        ".whelk-start-button {{ padding: 0 6px; }}\n\
         .whelk-start-popover {{ padding: 4px; color: {foreground}; background-color: {background}; }}\n\
         .whelk-start-popover .whelk-menu-item {{ padding: 4px 10px; border-radius: 4px; }}\n"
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

    #[test]
    fn applications_are_read_sorted_and_deduplicated() {
        let directory = tempfile::tempdir().expect("temp dir");
        let first = directory.path().join("zeta.desktop");
        let second = directory.path().join("alpha.desktop");
        let duplicate = directory.path().join("ignored.desktop");

        fs::write(
            &first,
            "[Desktop Entry]\nType=Application\nName=Zeta\nExec=zeta %u\n",
        )
        .expect("write");
        fs::write(
            &second,
            "[Desktop Entry]\nType=Application\nName=Alpha\nExec=alpha\n",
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
                },
                Application {
                    name: "Zeta".to_owned(),
                    command: "zeta".to_owned(),
                },
            ]
        );
    }
}
