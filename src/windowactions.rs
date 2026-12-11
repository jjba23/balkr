// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! Where a `win.*` action lives, and how to activate one.
//!
//! A GTK menu names its rows by action: `app.quit` is on the application's
//! action group, and `win.copy` is on the *focused window's*.  The bar reaches
//! both over D-Bus, and the two are not on the same object: GTK exports the
//! application's group at the application object path and one group per window
//! under `{app_path}/window/{id}`.
//!
//! `{id}` is `gtk_application_window_get_id()`, which counts from 1 -- the
//! path GTK has used since 3.18.  There is no object at id 0, so the
//! `{app_path}/windows/0` this bar used to guess for every `win.*` row named an
//! object no application ever exported: those rows were sent into the void
//! while every other row worked, which reads as "the menu lost the event".
//! The ids also cannot be assumed to be dense, or to belong to the window the
//! compositor focused.
//!
//! So the path is not guessed: the bar asks the application which window action
//! groups it exports ([`groups`] over an `Introspect` reply), and activates the
//! row on the one it gets.  The extra round trip happens on a click, not on a
//! poll, and it is what keeps the answer true when a window was opened or
//! closed since the menu was read.

use gtk::gio;
use gtk::glib;
use gtk::glib::prelude::*;
use gtk4 as gtk;

/// How long the introspection that names the window groups may take.  It is a
/// local bus call; an application that cannot answer this quickly cannot answer
/// an action either.
pub const INTROSPECT_TIMEOUT_MS: i32 = 800;

/// How long an activation may take.  The call's reply is ignored, so this only
/// bounds how long the connection keeps the pending call.
pub const ACTIVATE_TIMEOUT_MS: i32 = 2000;

/// The object path under which GTK publishes the window action groups of the
/// application at `app_path`.
pub fn parent_path(app_path: &str) -> Option<String> {
    let app_path = app_path.trim_end_matches('/');

    (!app_path.is_empty()).then(|| format!("{app_path}/window"))
}

/// The window action groups under `parent`, in id order.
///
/// The ids are the child node names of a D-Bus `Introspect` reply, so they are
/// read as text and sorted as numbers (`10` after `2`, not before it).
pub fn groups(parent: &str, names: &[String]) -> Vec<String> {
    let parent = parent.trim_end_matches('/');
    let mut ids: Vec<&str> = names
        .iter()
        .map(|name| name.trim())
        .filter(|name| is_window_id(name))
        .collect();

    ids.sort_by_key(|id| id.parse::<u64>().unwrap_or(u64::MAX));

    ids.into_iter().map(|id| format!("{parent}/{id}")).collect()
}

/// The child node names in a D-Bus `Introspect` reply.
///
/// Only `<node name="…">` elements carry a window id; the reply's own root node
/// has no name, and the `name` attributes of interfaces, methods and signals
/// belong to other elements, so they are not read.
pub fn child_names(xml: &str) -> Vec<String> {
    const OPEN: &str = "<node name=";

    let mut names = Vec::new();
    let mut rest = xml;

    while let Some(start) = rest.find(OPEN) {
        rest = &rest[start + OPEN.len()..];

        let Some(quote) = rest
            .chars()
            .next()
            .filter(|quote| *quote == '"' || *quote == '\'')
        else {
            continue;
        };

        rest = &rest[1..];

        let Some(end) = rest.find(quote) else {
            break;
        };

        names.push(rest[..end].to_owned());
        rest = &rest[end + 1..];
    }

    names
}

/// The window group to activate a `win.*` action on.
///
/// `focused` is a window path the session named itself (the X11
/// `_GTK_WINDOW_OBJECT_PATH` property): when it is one of the groups, it is the
/// window the compositor focused and the only certain answer.
///
/// Otherwise the first group is used.  Every window of an application exports
/// the same actions and nothing on the bus says which one has the keyboard, so
/// with several windows open this is the application's first window.  Activating
/// on all of them instead would run the row once per window -- closing or
/// saving in windows the user is not looking at.
pub fn choose(groups: &[String], focused: Option<&str>) -> Option<String> {
    let first = groups.first()?.clone();

    if let Some(focused) = focused.map(str::trim).filter(|path| !path.is_empty())
        && groups.iter().any(|group| group == focused)
    {
        return Some(focused.to_owned());
    }

    Some(first)
}

fn is_window_id(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit())
}

/// Activate `name` from `path`'s action group.
pub fn activate(
    bus: &gio::DBusConnection,
    service: &str,
    path: &str,
    name: &str,
    target: Option<&str>,
) {
    let targets = target
        .map(|target| vec![target.to_variant()])
        .unwrap_or_default();
    let parameters = (
        name,
        targets,
        std::collections::HashMap::<String, glib::Variant>::new(),
    )
        .to_variant();

    bus.call(
        Some(service),
        path,
        "org.gtk.Actions",
        "Activate",
        Some(&parameters),
        None,
        gio::DBusCallFlags::NONE,
        ACTIVATE_TIMEOUT_MS,
        None::<&gio::Cancellable>,
        |_| {},
    );
}

/// Activate a `win.*` action on the window group the application exports.
///
/// The groups are asked for first, so the activation lands on an object that
/// exists and on the window the application has now rather than the one it had
/// when the menu was read.  `focused` is the window path the session named, when
/// it could name one.
pub fn activate_on_window(
    bus: &gio::DBusConnection,
    service: &str,
    app_path: &str,
    name: &str,
    target: Option<&str>,
    focused: Option<&str>,
) {
    let Some(parent) = parent_path(app_path) else {
        return;
    };
    let Some(reply_type) = glib::VariantTy::new("(s)").ok() else {
        return;
    };
    let call_bus = bus.clone();
    let call_service = service.to_owned();
    let callback_bus = bus.clone();
    let callback_service = service.to_owned();
    let callback_parent = parent.clone();
    let name = name.to_owned();
    let target = target.map(str::to_owned);
    let focused = focused.map(str::to_owned);

    call_bus.call(
        Some(&call_service),
        &parent,
        "org.freedesktop.DBus.Introspectable",
        "Introspect",
        None,
        Some(reply_type),
        gio::DBusCallFlags::NONE,
        INTROSPECT_TIMEOUT_MS,
        None::<&gio::Cancellable>,
        move |result| {
            let paths = result
                .ok()
                .and_then(|reply| reply.get::<(String,)>())
                .map(|(xml,)| groups(&callback_parent, &child_names(&xml)))
                .unwrap_or_default();

            let Some(path) = choose(&paths, focused.as_deref()) else {
                // No window group at all: the row names an action this
                // application does not export, and calling the application
                // object with it would only be an error reply.
                return;
            };

            activate(
                &callback_bus,
                &callback_service,
                &path,
                &name,
                target.as_deref(),
            );
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn the_window_groups_are_read_from_the_introspection_reply() {
        // What GLib answers for an application with two windows open.
        let xml = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <node name="1"/>
  <node name="2"/>
</node>
"#;

        assert_eq!(child_names(xml), names(&["1", "2"]));
        assert_eq!(
            groups("/org/example/App/window", &child_names(xml)),
            names(&["/org/example/App/window/1", "/org/example/App/window/2"])
        );
    }

    #[test]
    fn an_interfaces_name_is_not_a_window_id() {
        // `Introspect` also answers with named elements; only `<node name=…>`
        // children are windows.
        let xml = r#"<node>
  <interface name="org.gtk.Actions">
    <method name="Activate"><arg name="action_name" type="s"/></method>
    <signal name="Changed"/>
  </interface>
  <node name="3"/>
</node>"#;

        assert_eq!(child_names(xml), names(&["3"]));
        assert_eq!(
            groups("/org/example/App/window", &child_names(xml)),
            names(&["/org/example/App/window/3"])
        );
    }

    #[test]
    fn window_ids_are_ordered_as_numbers() {
        let paths = groups(
            "/org/example/App/window",
            &names(&["10", "2", "not-a-number", "1"]),
        );

        assert_eq!(
            paths,
            names(&[
                "/org/example/App/window/1",
                "/org/example/App/window/2",
                "/org/example/App/window/10"
            ])
        );
    }

    #[test]
    fn a_click_lands_on_the_only_window_when_there_is_one() {
        let paths = names(&["/org/example/App/window/1"]);

        assert_eq!(
            choose(&paths, None).as_deref(),
            Some("/org/example/App/window/1")
        );
        // The focused path the session named is used even then: it is the same
        // window, and it is the only certain answer.
        assert_eq!(
            choose(&paths, Some("/org/example/App/window/1")).as_deref(),
            Some("/org/example/App/window/1")
        );
    }

    #[test]
    fn the_session_named_window_wins_over_the_first_group() {
        let paths = names(&["/org/example/App/window/1", "/org/example/App/window/2"]);

        assert_eq!(
            choose(&paths, Some("/org/example/App/window/2")).as_deref(),
            Some("/org/example/App/window/2")
        );
        // A path that is not one of the exported groups is not trusted.
        assert_eq!(
            choose(&paths, Some("/org/example/App/window/9")).as_deref(),
            Some("/org/example/App/window/1")
        );
        assert_eq!(
            choose(&paths, None).as_deref(),
            Some("/org/example/App/window/1")
        );
    }

    #[test]
    fn an_application_with_no_window_group_names_no_path() {
        assert_eq!(choose(&[], None), None);
        assert_eq!(choose(&[], Some("/org/example/App/window/1")), None);
    }

    #[test]
    fn the_window_parent_is_the_application_path_and_nothing_when_it_is_empty() {
        assert_eq!(
            parent_path("/org/example/App").as_deref(),
            Some("/org/example/App/window")
        );
        assert_eq!(
            parent_path("/org/example/App/").as_deref(),
            Some("/org/example/App/window")
        );
        assert_eq!(parent_path(""), None);
    }
}
