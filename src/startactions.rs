// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The system actions the start menu offers beside installed applications.
//!
//! Each action is a name, the command line a click runs, the bundled mark it
//! wears, one sentence for its tooltip, and the words a search may match.  The
//! catalog lives here rather than inside the popover so the actions can be
//! tested without a display and the start menu only has to turn them into rows.
//!
//! Commands are deliberately chains: a desktop may have GNOME's control centre,
//! KDE's system settings, or only the standalone tool.  The shell tries each
//! link in order and a missing program is ordinary, not an error.

use std::path::Path;

use crate::actions;
use crate::icons;
use crate::power;

/// One built-in action, before it becomes a row in the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemAction {
    pub name: &'static str,
    pub command: String,
    pub icon: &'static str,
    /// A sentence for the row's tooltip; the command line is launch machinery,
    /// not display copy.
    pub description: &'static str,
    /// The words a search may use besides the name.
    pub terms: &'static [&'static str],
}

/// Every built-in system action, in the order the menu's search should offer
/// them when several match equally well.
pub fn all(config: &Path) -> Vec<SystemAction> {
    vec![
        SystemAction {
            name: "Bálkr Settings",
            command: actions::settings_line(config),
            icon: icons::SETTINGS,
            description: "Edit Bálkr's settings file",
            terms: &["balkr", "settings", "configuration", "preferences"],
        },
        SystemAction {
            name: "System Settings",
            command: actions::SYSTEM_SETTINGS_COMMAND.to_owned(),
            icon: icons::SYSTEM_SETTINGS,
            description: "Open the desktop's settings",
            terms: &[
                "settings",
                "control center",
                "desktop",
                "display",
                "sound",
                "power",
            ],
        },
        SystemAction {
            name: "Network Settings",
            command: actions::NETWORK_COMMAND.to_owned(),
            icon: icons::WIFI_OFF,
            description: "Open the desktop's network connections",
            terms: &["network", "wifi", "wi-fi", "connections", "internet"],
        },
        SystemAction {
            name: "Bluetooth Settings",
            command: actions::BLUETOOTH_COMMAND.to_owned(),
            icon: icons::BLUETOOTH,
            description: "Pair and manage Bluetooth devices",
            terms: &["bluetooth", "devices", "pair"],
        },
        SystemAction {
            name: "Home Folder",
            command: actions::HOME_COMMAND.to_owned(),
            icon: icons::HOME,
            description: "Open your home folder",
            terms: &["files", "file manager", "home", "documents"],
        },
        SystemAction {
            name: "Terminal",
            command: actions::TERMINAL_COMMAND.to_owned(),
            icon: icons::TERMINAL,
            description: "Open a terminal",
            terms: &["shell", "console", "command line"],
        },
        SystemAction {
            name: "System Monitor",
            command: actions::SYSTEM_MONITOR_COMMAND.to_owned(),
            icon: icons::SYSTEM_MONITOR,
            description: "See running processes and resources",
            terms: &["activity", "processes", "task manager", "resources"],
        },
        SystemAction {
            name: "Software",
            command: actions::SOFTWARE_COMMAND.to_owned(),
            icon: icons::SOFTWARE,
            description: "Browse and install software",
            terms: &["app store", "package manager", "updates", "install"],
        },
        SystemAction {
            name: "Lock Screen",
            command: power::Action::Lock.command().to_owned(),
            icon: icons::LOCK,
            description: "Lock the session",
            terms: &["lock", "security", "session"],
        },
        SystemAction {
            name: "Sleep",
            command: power::Action::Suspend.command().to_owned(),
            icon: icons::SLEEP,
            description: "Suspend the machine",
            terms: &["sleep", "suspend", "power"],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::all;
    use std::path::Path;

    #[test]
    fn every_action_has_a_description_and_a_command() {
        let actions = all(Path::new("/home/me/.config/balkr/settings.scm"));

        assert!(!actions.is_empty());

        for action in actions {
            assert!(!action.name.is_empty());
            assert!(!action.command.is_empty(), "{} has no command", action.name);
            assert!(
                !action.description.is_empty(),
                "{} has no tooltip sentence",
                action.name
            );
            assert!(
                !action.terms.is_empty(),
                "{} is not searchable",
                action.name
            );
        }
    }

    #[test]
    fn the_network_action_is_a_fallback_chain() {
        let actions = all(Path::new("/home/me/.config/balkr/settings.scm"));
        let network = actions
            .iter()
            .find(|action| action.name == "Network Settings")
            .expect("Network Settings is in the catalog");

        assert!(network.command.contains("||"));
        assert!(network.command.contains("gnome-control-center"));
        assert!(network.command.contains("systemsettings"));
    }
}
