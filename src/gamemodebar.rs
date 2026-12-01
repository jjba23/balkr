// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The GameMode reading: how many programs asked Feral's daemon for a game
//! session.
//!
//! The daemon publishes a `ClientCount` property on the session bus, so one
//! `gdbus call` answers the question with no library and no background
//! subscription.  With no daemon the call fails, which is a machine that has
//! never started a game: quiet, unless `#:show-off?` asks for the row.

use gtk4 as gtk;

use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::icons;
use crate::modules::ModuleContext;

pub const COMMAND: &str = "gdbus call --session \
     --dest com.feralinteractive.GameMode \
     --object-path /com/feralinteractive/GameMode \
     --method org.freedesktop.DBus.Properties.Get \
     com.feralinteractive.GameMode ClientCount 2>/dev/null";
pub const DEFAULT_INTERVAL_SECONDS: u32 = 5;

/// The last integer in `(2,)` or `(uint32 2,)`, which is the count.  Anything that is
/// not a GVariant tuple is not an answer: an error sentence can carry a number
/// that is not a client count.
pub fn parse(text: &str) -> Option<i64> {
    let text = text.trim();

    if !text.starts_with('(') || !text.ends_with(",)") {
        return None;
    }

    text.split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<i64>().ok())
        .next_back()
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let module = module.clone();
    let (root, host) = ModuleHost::new(
        &module,
        DEFAULT_INTERVAL_SECONDS,
        context.spacing,
        context.icon_font.as_deref(),
    );

    host.add_label();
    host.start(move |host| update(&module, host));

    Some(root)
}

fn update(module: &ModuleSpec, host: &ModuleHost) {
    let callback_host = host.clone();
    let show_off = module.boolean("show-off?").unwrap_or(false);
    let module = module.clone();

    host.run_command(COMMAND, move |text| {
        let count = text.as_deref().and_then(parse);

        callback_host.remove_class("active");
        callback_host.remove_class("off");

        let Some(count) = count else {
            if show_off {
                callback_host.set_visible(true);
                callback_host.add_class("off");
                callback_host.present_icon(
                    module
                        .text("unavailable-format")
                        .as_deref()
                        .unwrap_or("no gamemode"),
                    icons::GAMEMODE,
                    &[],
                );
            } else {
                callback_host.set_visible(false);
            }

            return;
        };

        callback_host.set_visible(true);

        if count > 0 {
            callback_host.add_class("active");
        }

        let count_text = count.to_string();
        let values = [("count", count_text.as_str())];
        let format = callback_host
            .settings()
            .format
            .as_deref()
            .unwrap_or("{icon} {count}");
        let icon = callback_host
            .settings()
            .icon
            .as_deref()
            .unwrap_or(icons::GAMEMODE);
        let tooltip = if callback_host.settings().tooltip.is_some() {
            None
        } else if count == 0 {
            Some("GameMode is not optimizing anything".to_owned())
        } else {
            Some(format!("GameMode is active for {count} game session(s)"))
        };

        callback_host.present_with(format, icon, tooltip.as_deref(), &values);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_count_is_read_from_the_variant() {
        assert_eq!(parse("(uint32 2,)"), Some(2));
        assert_eq!(parse("(uint32 0,)"), Some(0));
    }

    #[test]
    fn an_error_on_stderr_leaves_no_count() {
        assert_eq!(parse(""), None);
        assert_eq!(
            parse("Error: GDBus.Error:org.freedesktop.DBus.Error.ServiceUnknown"),
            None
        );
        assert_eq!(parse("GDBus.Error:42"), None);
        assert_eq!(parse("(2,)"), Some(2));
        assert_eq!(parse("(uint32 2,)"), Some(2));
    }
}
