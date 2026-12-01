// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The image reading: a picture from a file, in the bar.
//!
//! This is the one reading whose content is not a number: a logo, a small
//! profile picture, a weather glyph that a script writes somewhere and this
//! module watches.  It draws the file at the bar's icon size and scales it with
//! the output, and it takes the same click options as every other reading.
//!
//! A file that is not there yet is a hidden row: the next tick picks it up when
//! the script writes it, and a file that changes is redrawn without a restart.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::a11y;
use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::modules::ModuleContext;

pub const DEFAULT_SIZE: i32 = 16;

/// The file the module draws, with a leading `~` opened to `$HOME`.
pub fn path(module: &ModuleSpec) -> Option<PathBuf> {
    let value = module
        .text("path")
        .or_else(|| module.text("image"))?
        .trim()
        .to_owned();

    if value.is_empty() {
        return None;
    }

    if let Some(rest) = value.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return Some(PathBuf::from(home).join(rest));
    }

    Some(PathBuf::from(value))
}

pub const DEFAULT_INTERVAL_SECONDS: u32 = 10;

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let path = path(module)?;
    let size = module
        .integer("size")
        .unwrap_or(i64::from(DEFAULT_SIZE))
        .clamp(8, 256) as i32;
    let (root, host) = ModuleHost::new(
        module,
        DEFAULT_INTERVAL_SECONDS,
        context.spacing,
        context.icon_font.as_deref(),
    );
    let image = gtk::Image::new();

    image.set_pixel_size(size);
    image.set_valign(gtk::Align::Center);
    image.add_css_class("whelk-image");
    root.append(&image);

    if let Some(tooltip) = host.settings().tooltip.as_deref() {
        root.set_tooltip_text(Some(tooltip));
    }

    let alt = module
        .text("alt")
        .or_else(|| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_default();

    a11y::describe(
        &root,
        "image",
        &alt,
        host.settings().tooltip.as_deref(),
        host.settings().actions.has_clicks(),
    );

    let modified = Rc::new(RefCell::new(None));
    let painted = image.clone();
    let watched = path.clone();

    host.start({
        let modified = Rc::clone(&modified);

        move |host| {
            let stamp = std::fs::metadata(&watched)
                .and_then(|metadata| metadata.modified())
                .ok();

            let Some(stamp) = stamp else {
                host.set_visible(false);

                return;
            };

            host.set_visible(true);

            if *modified.borrow() != Some(stamp) {
                painted.set_from_file(Some(&watched));
                *modified.borrow_mut() = Some(stamp);
            }
        }
    });

    if !path.is_file() {
        eprintln!(
            "balkr: image: {} is not a file yet; the reading waits for it",
            path.display()
        );
    }

    Some(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bar::SchemeValue;

    fn module_with(path: &str) -> ModuleSpec {
        ModuleSpec {
            kind: "image".to_owned(),
            options: [("path".to_owned(), SchemeValue::Text(path.to_owned()))]
                .into_iter()
                .collect(),
        }
    }

    #[test]
    fn a_path_is_read_from_path_or_image() {
        assert_eq!(
            path(&module_with("/tmp/logo.png")),
            Some(PathBuf::from("/tmp/logo.png"))
        );

        let only_image = ModuleSpec {
            kind: "image".to_owned(),
            options: [(
                "image".to_owned(),
                SchemeValue::Text("/tmp/other.png".to_owned()),
            )]
            .into_iter()
            .collect(),
        };

        assert_eq!(path(&only_image), Some(PathBuf::from("/tmp/other.png")));
        assert_eq!(
            path(&ModuleSpec {
                kind: "image".to_owned(),
                options: Default::default()
            }),
            None
        );
    }
}
