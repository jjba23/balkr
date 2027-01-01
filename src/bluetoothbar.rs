// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The Bluetooth adapter reading, ported from `modules/bluetooth.c`.
//!
//! The adapter's power state, its discovery mode and the devices it has
//! connected come from bluetoothctl.  A bare primary click opens the reading's
//! quick panel: adapter, connected devices, Scan, power and a door to the
//! Bluetooth manager (Blueman, Blueberry or the desktop panel).  A bare
//! secondary click switches the adapter's power, and the panel carries the
//! same switch as one of its menu options.  A configuration that names
//! `#:on-click` or `#:on-click-right` keeps its own command for that button,
//! and `#:panel? #f` restores the old primary-power/secondary-manager clicks.
//!
//! A device verb runs as one scripted `bluetoothctl` session fed on standard
//! input, with an agent registered before the verb.  BlueZ authenticates a
//! pairing or a connection against the agent that session owns; a bare
//! `bluetoothctl connect` has none, and a keyboard's handshake ends in
//! `org.bluez.Error.AuthenticationFailed`.  The session's own error lines are
//! kept, shown in the panel and logged, so a failure names its reason instead
//! of being swallowed.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk4 as gtk;

use crate::actions;
use crate::bar::ModuleSpec;
use crate::barmodule::{ModuleHost, WeakModuleHost};
use crate::command;
use crate::icons;
use crate::modules::ModuleContext;
use crate::radiopanel::{self, RadioPanel, RadioPanelText};

/// The adapter reading.  A missing tool, a bus that does not answer and an
/// adapter that is not there are all asked the same way, and every one of them
/// leaves its own line in the answer: a marker when `bluetoothctl` is not
/// installed, and `bluetoothctl`'s own stderr merged in when it is.
pub const COMMAND: &str = "command -v bluetoothctl >/dev/null 2>&1 || \
     { printf '##missing\\n'; exit 0; }; \
     LC_MESSAGES=C bluetoothctl show 2>&1; \
     printf '\\n##devices\\n'; LC_MESSAGES=C bluetoothctl devices Connected 2>&1";
/// The panel's wider listing: every device the adapter knows about, then the
/// paired and the connected subsets.  The markers let one parser fill one row
/// per address with both flags.
pub const PANEL_COMMAND: &str = "command -v bluetoothctl >/dev/null 2>&1 || \
     { printf '##missing\\n'; exit 0; }; \
     LC_MESSAGES=C bluetoothctl show 2>&1; \
     printf '\\n##known\\n'; LC_MESSAGES=C bluetoothctl devices 2>&1; \
     printf '\\n##paired\\n'; LC_MESSAGES=C bluetoothctl devices Paired 2>&1; \
     printf '\\n##connected\\n'; LC_MESSAGES=C bluetoothctl devices Connected 2>&1";
/// The program a device verb talks to.  The verb is fed on standard input as
/// one scripted session, so the agent that answers authentication and the
/// command that needs it are the same process.  `2>&1` keeps BlueZ's own error
/// lines: they are the only explanation a failed verb has.
pub const VERB_COMMAND: &str = "LC_MESSAGES=C bluetoothctl 2>&1";
pub const DEFAULT_INTERVAL_SECONDS: u32 = 10;
/// A scan has to be given time to hear a device that is not already cached;
/// the panel re-reads the list when the scan returns.
pub const SCAN_SECONDS: u32 = 12;
/// The words a `bluetoothctl` answer uses when it says no.  Its errors arrive
/// among its own progress lines, so a line is read as an error by what it says
/// rather than by which stream it arrived on.
const ERROR_MARKERS: &[&str] = &[
    "failed",
    "error",
    "not available",
    "not found",
    "no default controller",
    "unable to",
    "refused",
    "denied",
    "not supported",
    "blocked",
    "timed out",
    "authentication",
    "rejected",
    "not ready",
    "in progress",
];

/// The daemon applies a change on its own event loop; reading in the same turn
/// would paint the device the reader just left.
const SETTLE: Duration = Duration::from_millis(900);
/// A panel listing that never answers must not leave the panel looking as if
/// it were still checking.
const PANEL_TIMEOUT: Duration = Duration::from_secs(10);
/// The outer deadline for a verb.  It is shorter than [`MAX_ACTION`] so the
/// callback lands and clears the guard before another click can start.
const ACTION_TIMEOUT: Duration = Duration::from_secs(30);
/// A verb that never answers must not leave the panel refusing every click.
const MAX_ACTION: Duration = Duration::from_secs(35);
/// `bluetoothctl` reports success even when it did nothing, so a verb's result
/// is read from the next listing.  These are the bounds on that wait.
const MAX_VERIFY: Duration = Duration::from_secs(8);
const VERIFY_EVERY: Duration = Duration::from_millis(1300);

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BluetoothReading {
    /// A controller answered: `bluetoothctl` and an adapter are both there.
    pub known: bool,
    pub powered: bool,
    pub discovering: bool,
    /// The adapter's alias, or its model name when it has no alias.
    pub name: String,
    pub address: String,
    /// The names of the connected devices, in bluetoothctl's order.
    pub devices: Vec<String>,
    /// Why no adapter answered, when `bluetoothctl` said so: a missing tool, a
    /// bus that refused, or a controller that is not there.  Kept so the
    /// panel can name the reason instead of guessing at one.
    pub error: Option<String>,
}

impl BluetoothReading {
    pub fn connected(&self) -> usize {
        self.devices.len()
    }

    /// The reading's hover text, with the devices it can name.
    pub fn tooltip(&self) -> String {
        if !self.powered {
            return "Bluetooth is off".to_owned();
        }

        let mut lines = Vec::new();

        if self.name.is_empty() {
            if !self.address.is_empty() {
                lines.push(self.address.clone());
            }
        } else if self.address.is_empty() {
            lines.push(self.name.clone());
        } else {
            lines.push(format!("{} · {}", self.name, self.address));
        }

        if self.devices.is_empty() {
            lines.push("No device connected".to_owned());
        } else {
            lines.push(format!(
                "{} connected: {}",
                self.devices.len(),
                self.devices.join(", ")
            ));
        }

        if self.discovering {
            lines.push("Discovering…".to_owned());
        }

        lines.join("\n")
    }
}

/// The click hint for a Bluetooth reading, or `None` when both buttons are the
/// configuration's own commands.  With a panel the primary opens it and the
/// secondary switches the radio; without one the primary is still the radio
/// switch and the secondary opens the manager.
pub fn click_hint(
    panel: bool,
    primary_custom: bool,
    secondary_custom: bool,
) -> Option<&'static str> {
    match (primary_custom, secondary_custom) {
        (true, true) => None,
        (true, false) => Some("Right-click: manager"),
        (false, true) => Some(if panel {
            "Click: panel"
        } else {
            "Click: power"
        }),
        (false, false) => Some(if panel {
            "Click: panel · Right-click: power"
        } else {
            "Click: power · Right-click: manager"
        }),
    }
}

/// Remove the terminal control sequences a `bluetoothctl` session writes
/// around its prompts, so the line it printed can be read, shown or logged.
pub fn strip_terminal(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();

    while let Some(character) = characters.next() {
        match character {
            '\u{1b}' => {
                // CSI: ESC [ parameters... then a final byte in @..~.  Any
                // other escape is two characters and is dropped whole.
                if characters.peek() == Some(&'[') {
                    characters.next();

                    for next in characters.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                } else {
                    characters.next();
                }
            }
            '\r' => clean.push('\n'),
            character if character.is_control() && character != '\n' && character != '\t' => {}
            character => clean.push(character),
        }
    }

    clean.replace("[bluetoothctl]>", "")
}

fn looks_like_error(line: &str) -> bool {
    let lower = line.to_lowercase();

    ERROR_MARKERS.iter().any(|marker| lower.contains(marker))
}

/// The line a `bluetoothctl` answer gives for why it failed, if any.  The
/// panel shows it and the log keeps it, so a failure names its reason instead
/// of being swallowed.
pub fn verb_error(output: &str) -> Option<String> {
    strip_terminal(output)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && looks_like_error(line))
        .map(str::to_owned)
}

pub fn parse(text: &str) -> BluetoothReading {
    let text = strip_terminal(text);
    let mut reading = BluetoothReading::default();
    let mut devices_section = false;

    for line in text.lines() {
        let line = line.trim();

        if line.is_empty() {
            continue;
        }

        if line == "##devices" {
            devices_section = true;

            continue;
        }

        if line == "##missing" {
            reading
                .error
                .get_or_insert_with(|| "bluetoothctl is not installed".to_owned());

            continue;
        }

        if devices_section {
            if let Some(device) = line.strip_prefix("Device ")
                && let Some((_address, name)) = device.split_once(' ')
                && !name.trim().is_empty()
            {
                reading.devices.push(name.trim().to_owned());
            } else if reading.error.is_none() && looks_like_error(line) {
                reading.error = Some(line.to_owned());
            }

            continue;
        }

        // `bluetoothctl show` names the adapter on its first line as
        // `Controller 00:1A:7D:DA:71:13 (public)`.
        if let Some(rest) = line.strip_prefix("Controller ")
            && let Some(address) = rest.split_whitespace().next()
        {
            reading.known = true;
            reading.address = address.to_owned();

            continue;
        }

        let Some((key, value)) = line.split_once(':') else {
            if reading.error.is_none() && looks_like_error(line) {
                reading.error = Some(line.to_owned());
            }

            continue;
        };

        match key.trim() {
            "Powered" => {
                reading.known = true;
                reading.powered = value.trim() == "yes";
            }
            "Discovering" => {
                reading.known = true;
                reading.discovering = value.trim() == "yes";
            }
            "Alias" => {
                reading.known = true;
                reading.name = value.trim().to_owned();
            }
            "Name" if reading.name.is_empty() => {
                reading.known = true;
                reading.name = value.trim().to_owned();
            }
            "Address" => {
                reading.known = true;
                reading.address = value.trim().to_owned();
            }
            _ => {
                if reading.error.is_none() && looks_like_error(line) {
                    reading.error = Some(line.to_owned());
                }
            }
        }
    }

    reading
}

/// One device from the panel's listing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BluetoothDevice {
    pub address: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
}

impl BluetoothDevice {
    /// The name to draw, falling back to the address when the device has no
    /// alias yet.
    pub fn label(&self) -> &str {
        if self.name.is_empty() {
            &self.address
        } else {
            &self.name
        }
    }
}

/// Every device in the panel's listing, one row per address.
///
/// `bluetoothctl devices` lists what the adapter has seen, `... Paired` and
/// `... Connected` are subsets.  The parser keeps the union so a paired device
/// that is currently out of range still has a row to connect from, and a
/// device that is connected but not paired is still disconnected in one click.
pub fn panel_devices(text: &str) -> Vec<BluetoothDevice> {
    let mut devices: Vec<BluetoothDevice> = Vec::new();
    let mut section = Section::Idle;

    for line in text.lines() {
        match line.trim() {
            "##known" | "##devices" => {
                section = Section::Known;
                continue;
            }
            "##paired" => {
                section = Section::Paired;
                continue;
            }
            "##connected" => {
                section = Section::Connected;
                continue;
            }
            _ => {}
        }

        let Some((address, name)) = device_line(line.trim()) else {
            continue;
        };

        if section == Section::Idle {
            continue;
        }

        let index = match devices.iter().position(|device| device.address == address) {
            Some(index) => index,
            None => {
                devices.push(BluetoothDevice {
                    address,
                    name: name.clone(),
                    ..BluetoothDevice::default()
                });

                devices.len() - 1
            }
        };
        let device = &mut devices[index];

        if device.name.is_empty() && !name.is_empty() {
            device.name = name;
        }

        match section {
            Section::Paired => device.paired = true,
            Section::Connected => device.connected = true,
            Section::Known | Section::Idle => {}
        }
    }

    devices
}

/// `Device 11:22:33:44:55:66 Headphones`, with the name optional.
fn device_line(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("Device ")?;
    let mut parts = rest.splitn(2, char::is_whitespace);
    let address = parts.next()?.trim();

    if address.is_empty() {
        return None;
    }

    let name = parts.next().unwrap_or("").trim();

    Some((address.to_owned(), name.to_owned()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Idle,
    Known,
    Paired,
    Connected,
}

/// The agent the panel's session registers.  `NoInputNoOutput` answers a
/// pairing or a connection with no prompt, which is what a keyboard expects
/// and what a panel that is not a terminal can offer.
const AGENT: &str = "agent NoInputNoOutput";

/// One `bluetoothctl` session: the agent first, the verb's own lines, then
/// `quit`.
///
/// A bare `bluetoothctl connect` registers no agent and fails the device's
/// authentication; the same commands in one session do not.  `--timeout` is
/// not used for verbs: it keeps bluetoothctl alive for the whole timeout even
/// after the command finished, so a connect paid its fifteen seconds every
/// time and a pair-trust-connect chain outlived the panel's deadline.
fn session(lines: &[String]) -> String {
    let mut script = String::from(AGENT);

    script.push_str("\ndefault-agent\n");

    for line in lines {
        script.push_str(line);
        script.push('\n');
    }

    script.push_str("quit\n");
    script
}

/// The click that connects a paired device.  Trusting first keeps BlueZ
/// accepting the device's authentication, and the agent answers it in the same
/// session.
pub fn connect_script(address: &str) -> String {
    let address = command::shell_quote(address);

    session(&[format!("trust {address}"), format!("connect {address}")])
}

/// The click that disconnects a connected device.
pub fn disconnect_script(address: &str) -> String {
    let address = command::shell_quote(address);

    session(&[format!("disconnect {address}")])
}

/// The click that pairs, trusts and then connects a device the adapter has
/// only seen.  `pairable on` lets the controller accept a new pairing; pairing
/// and trusting are best-effort between the commands, and the next listing
/// says whether the device actually arrived.
pub fn pair_script(address: &str) -> String {
    let address = command::shell_quote(address);

    session(&[
        "pairable on".to_owned(),
        format!("pair {address}"),
        format!("trust {address}"),
        format!("connect {address}"),
    ])
}

/// The click that forgets a pairing.  A connected device is disconnected
/// first: BlueZ refuses to remove one that still has a link, and one session
/// keeps the link's state from one command to the next.
pub fn remove_script(address: &str) -> String {
    let address = command::shell_quote(address);

    session(&[format!("disconnect {address}"), format!("remove {address}")])
}

/// The script that switches the adapter's power, run by the panel's power
/// option and by the bar's bare clicks.
pub fn power_script(on: bool) -> String {
    session(&[format!("power {}", if on { "on" } else { "off" })])
}

/// The scan the panel's Scan button runs.  `--timeout` makes bluetoothctl
/// return on its own, so the panel can re-read the list without a daemon.
pub fn scan_command() -> String {
    format!("LC_MESSAGES=C bluetoothctl --timeout {SCAN_SECONDS} scan on 2>&1")
}

/// The panel's whole answer: the adapter and every device the listing named.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BluetoothPanelReading {
    pub adapter: BluetoothReading,
    pub devices: Vec<BluetoothDevice>,
}

pub fn panel_reading(text: &str) -> BluetoothPanelReading {
    let mut adapter = parse(text);
    let devices = sorted_devices(panel_devices(text));

    adapter.devices = devices
        .iter()
        .filter(|device| device.connected)
        .map(|device| device.label().to_owned())
        .collect();

    BluetoothPanelReading { adapter, devices }
}

/// Connected devices first, then paired ones, then the rest by name.  A row
/// that is in use should not be somewhere in the middle of a scan.
fn sorted_devices(mut devices: Vec<BluetoothDevice>) -> Vec<BluetoothDevice> {
    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then(b.paired.cmp(&a.paired))
            .then_with(|| a.label().to_lowercase().cmp(&b.label().to_lowercase()))
    });

    devices
}

/// A device's second line: its state, with the address when the title is a
/// name.  A nameless device is already drawn by its address, so repeating it
/// would only make the row longer.
fn device_detail(device: &BluetoothDevice) -> String {
    let state = if device.connected {
        "Connected"
    } else if device.paired {
        "Paired"
    } else {
        "Not connected"
    };

    if device.label() == device.address {
        state.to_owned()
    } else {
        format!("{} · {state}", device.address)
    }
}

/// The verb a panel row runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DeviceVerb {
    Connect,
    Disconnect,
    Pair,
    Remove,
}

/// A verb whose result the panel waits to see in the listing.  `bluetoothctl`
/// exits successfully even when it did nothing ("Device … not available"), so
/// the status is not the answer; the next `bluetoothctl devices` is.
#[derive(Clone, PartialEq, Eq)]
struct DeviceAction {
    verb: DeviceVerb,
    address: String,
    label: String,
}

impl DeviceAction {
    fn script(&self) -> String {
        match self.verb {
            DeviceVerb::Connect => connect_script(&self.address),
            DeviceVerb::Disconnect => disconnect_script(&self.address),
            DeviceVerb::Pair => pair_script(&self.address),
            DeviceVerb::Remove => remove_script(&self.address),
        }
    }

    fn progress(&self) -> String {
        match self.verb {
            DeviceVerb::Connect => format!("Connecting to {}…", self.label),
            DeviceVerb::Disconnect => format!("Disconnecting from {}…", self.label),
            DeviceVerb::Pair => format!("Pairing with {}…", self.label),
            DeviceVerb::Remove => format!("Forgetting {}…", self.label),
        }
    }

    fn success(&self) -> String {
        match self.verb {
            DeviceVerb::Connect => format!("Connected to {}", self.label),
            DeviceVerb::Disconnect => format!("Disconnected from {}", self.label),
            DeviceVerb::Pair => format!("Paired with {}", self.label),
            DeviceVerb::Remove => format!("Forgot {}", self.label),
        }
    }

    fn failure(&self) -> String {
        match self.verb {
            DeviceVerb::Connect => {
                format!(
                    "Could not connect to {}. Make sure it is in range and turned on.",
                    self.label
                )
            }
            DeviceVerb::Disconnect => format!("Could not disconnect from {}", self.label),
            DeviceVerb::Pair => format!(
                "Could not pair with {}. Make sure it is in range and in pairing mode.",
                self.label
            ),
            DeviceVerb::Remove => format!("Could not forget {}", self.label),
        }
    }

    /// The failure with BlueZ's own reason, when the session gave one.  The
    /// reason is the line that says why, not a friendly guess: a keyboard that
    /// rejected the handshake says `org.bluez.Error.AuthenticationFailed`.
    fn failure_with(&self, reason: Option<&str>) -> String {
        let Some(reason) = reason else {
            return self.failure();
        };
        let base = match self.verb {
            DeviceVerb::Connect => format!("Could not connect to {}", self.label),
            DeviceVerb::Disconnect => format!("Could not disconnect from {}", self.label),
            DeviceVerb::Pair => format!("Could not pair with {}", self.label),
            DeviceVerb::Remove => format!("Could not forget {}", self.label),
        };

        format!("{base}: {reason}")
    }

    fn verb_name(&self) -> &'static str {
        match self.verb {
            DeviceVerb::Connect => "connect",
            DeviceVerb::Disconnect => "disconnect",
            DeviceVerb::Pair => "pair",
            DeviceVerb::Remove => "remove",
        }
    }

    /// Whether the listing now shows the state the verb asked for.
    fn verified(&self, devices: &[BluetoothDevice]) -> bool {
        let device = devices.iter().find(|device| device.address == self.address);

        match self.verb {
            DeviceVerb::Connect => device.is_some_and(|device| device.connected),
            DeviceVerb::Disconnect => device.is_none_or(|device| !device.connected),
            // Some devices, BLE ones especially, connect without setting the
            // paired flag the CLI reports; either state means the pair worked.
            DeviceVerb::Pair => device.is_some_and(|device| device.paired || device.connected),
            DeviceVerb::Remove => device.is_none_or(|device| !device.paired),
        }
    }
}

/// A verb that finished and whose result the next listing decides.
struct PendingAction {
    action: DeviceAction,
    started: Instant,
    /// What `bluetoothctl` printed: the session's own answer, kept for the
    /// reason it gives when the listing says the verb did not work.
    output: Option<String>,
    status: i32,
    /// Whether the answer was already logged, so a failure is logged once.
    logged: bool,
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

    let powered = Rc::new(Cell::new(false));
    let (panel, panel_context) =
        if host.settings().actions.primary.is_none() && module.boolean("panel?").unwrap_or(true) {
            let toggle_powered = Rc::clone(&powered);
            let retry_host = host.clone();
            let toggle_host = host.downgrade();
            let panel = Rc::new(RadioPanel::new(
                &root,
                RadioPanelText {
                    scope: &context.widget_id,
                    title: "Bluetooth",
                    status: "Checking the adapter…",
                    detail: "",
                    toggle: "Turn Bluetooth on",
                    settings: "Bluetooth Settings…",
                },
                move || switch_power(!toggle_powered.get(), &toggle_host),
                move || retry_host.refresh(),
                actions::open_bluetooth,
            ));

            let panel_context = Rc::new(BluetoothPanelContext {
                panel: Rc::clone(&panel),
                host: host.downgrade(),
                generation: Cell::new(0),
                busy: Cell::new(None),
                pending: RefCell::new(None),
                action: RefCell::new(None),
                handle: RefCell::new(None),
                next_action: Cell::new(0),
            });

            let scan_button = panel.add_action("Scan");

            {
                let weak = Rc::downgrade(&panel_context);
                let button = scan_button.clone();

                scan_button.connect_clicked(move |_| {
                    if let Some(context) = weak.upgrade() {
                        scan(&context, &button);
                    }
                });
            }

            {
                let weak = Rc::downgrade(&panel_context);

                panel.popover.connect_map(move |_| {
                    if let Some(context) = weak.upgrade() {
                        refresh_panel(context, true);
                    }
                });
            }

            RadioPanel::attach_click(&root, &panel.popover, gtk::gdk::BUTTON_PRIMARY);

            (Some(panel), Some(panel_context))
        } else {
            (None, None)
        };

    {
        let powered = Rc::clone(&powered);
        let panel = panel.clone();
        let context_update = panel_context;

        host.start(move |host| {
            // The row buttons hold only weak references to the panel's
            // context, so this reading closure is the owner that keeps it
            // alive while the reading is on the bar.
            let _keep_alive = &context_update;

            update(&module, host, &powered, panel.clone());
        });
    }

    if let Some(panel) = panel.as_ref() {
        let popover = panel.popover.downgrade();

        host.on_activate(move || {
            let Some(popover) = popover.upgrade() else {
                return false;
            };

            RadioPanel::toggle(&popover);

            true
        });
    }

    attach_defaults(&root, &host, &powered, panel.is_some());

    Some(root)
}

/// The live half of the panel: the widgets, the listing that redraws them,
/// and the verb whose result is read from that listing.
struct BluetoothPanelContext {
    panel: Rc<RadioPanel>,
    host: WeakModuleHost,
    generation: Cell<u64>,
    /// The verb in flight, if any: a second click while a pairing is in flight
    /// would race the first against the same device.  The start time is the
    /// safety valve, so a program that never answers cannot leave the panel
    /// refusing every click.
    busy: Cell<Option<Instant>>,
    /// The listing in flight, so a newer refresh can cancel the older one.
    pending: RefCell<Option<command::CommandHandle>>,
    /// A verb whose result the next listing decides, with the answer it gave:
    /// when the listing says it did not work, that answer holds the reason.
    action: RefCell<Option<PendingAction>>,
    /// The verb process in flight, so dropping the panel cancels it.  The
    /// token lets a late callback leave a newer verb's handle alone.
    handle: RefCell<Option<(u64, command::CommandHandle)>>,
    next_action: Cell<u64>,
}

impl BluetoothPanelContext {
    fn begin(&self) -> bool {
        if let Some(started) = self.busy.get()
            && started.elapsed() < MAX_ACTION
        {
            return false;
        }

        self.busy.set(Some(Instant::now()));

        true
    }

    fn end(&self) {
        self.busy.set(None);
    }
}

/// Switch the adapter and keep the reason when it does not take.  The switch is
/// the panel's own option and a bare right click; the click has no surface
/// left to show an error on, so the log keeps it and the next reading says
/// which state the adapter is really in.
fn switch_power(turn_on: bool, refresh: &WeakModuleHost) {
    let refresh = refresh.clone();
    let script = power_script(turn_on);

    command::run_input_status_with_timeout(
        VERB_COMMAND,
        Some(&script),
        ACTION_TIMEOUT,
        move |output, status| {
            if status != 0 || output.as_deref().and_then(verb_error).is_some() {
                log_output(
                    status,
                    output.as_deref(),
                    if turn_on { "power on" } else { "power off" },
                    "the adapter",
                );
            }

            refresh_host(&refresh);
        },
    );
}

fn refresh_host(host: &WeakModuleHost) {
    let host = host.clone();

    gtk::glib::timeout_add_local_once(SETTLE, move || {
        if let Some(host) = host.upgrade() {
            host.refresh();
        }
    });
}

fn refresh_panel(context: Rc<BluetoothPanelContext>, reset_page: bool) {
    let token = context.generation.get().wrapping_add(1);

    context.generation.set(token);

    if let Some(handle) = context.pending.borrow_mut().take() {
        handle.cancel();
    }

    let panel = Rc::clone(&context.panel);

    if reset_page {
        panel.show_list();
    }

    let callback_context = Rc::clone(&context);
    let handle = command::run_with_timeout(PANEL_COMMAND, PANEL_TIMEOUT, move |text| {
        // A newer listing owns the pending slot; a cancelled older one must
        // not take it and cancel the new command.
        if callback_context.generation.get() != token {
            return;
        }

        callback_context.pending.borrow_mut().take();

        let Some(text) = text else {
            eprintln!("balkr: bluetooth: the adapter listing did not answer");

            panel.clear_list();
            panel.set_error("Bluetooth is not answering");
            panel.show_list();

            return;
        };
        let reading = panel_reading(&text);
        let (status, detail, toggle) = panel_copy(&reading.adapter);

        panel.set_state(&status, &detail, &toggle, false);
        fill_devices(&callback_context, &reading);
        verify_action(&callback_context, &reading);

        if reset_page {
            panel.show_list();
        }
    });

    *context.pending.borrow_mut() = handle;
}

fn fill_devices(context: &Rc<BluetoothPanelContext>, reading: &BluetoothPanelReading) {
    let panel = &context.panel;

    panel.clear_list();

    if !reading.adapter.known {
        panel
            .list
            .append(&radiopanel::notice("No Bluetooth adapter answered."));

        return;
    }

    if !reading.adapter.powered {
        panel.list.append(&radiopanel::notice(
            "Bluetooth is off. Turn it on to connect devices.",
        ));

        return;
    }

    if reading.devices.is_empty() {
        panel.list.append(&radiopanel::notice(
            "No devices found. Press Scan to look for new ones.",
        ));

        return;
    }

    for device in &reading.devices {
        let trailing = if device.connected {
            "Disconnect"
        } else if device.paired {
            "Connect"
        } else {
            "Pair"
        };
        let classes: &[&str] = if device.connected {
            &["connected"]
        } else if device.paired {
            &["paired"]
        } else {
            &[]
        };
        let detail = device_detail(device);
        let row_label = format!("{}, {detail}", device.label());
        let row = radiopanel::row(
            Some(icons::BLUETOOTH),
            device.label(),
            &detail,
            Some(trailing),
            classes,
        );

        row.update_property(&[gtk::accessible::Property::Label(&row_label)]);

        {
            let weak = Rc::downgrade(context);
            let device = device.clone();

            row.connect_clicked(move |_| {
                if let Some(context) = weak.upgrade() {
                    activate_device(&context, &device);
                }
            });
        }

        if device.paired || device.connected {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            let remove = gtk::Button::with_label("✕");

            remove.set_tooltip_text(Some(&format!("Forget {}", device.label())));
            remove.add_css_class("flat");
            remove.add_css_class("balkr-radio-row-action");
            row.set_hexpand(true);

            {
                let weak = Rc::downgrade(context);
                let device = device.clone();

                remove.connect_clicked(move |_| {
                    if let Some(context) = weak.upgrade() {
                        show_remove_page(&context, &device);
                    }
                });
            }

            let remove_label = format!("Forget {}", device.label());
            remove.update_property(&[gtk::accessible::Property::Label(&remove_label)]);

            line.append(&row);
            line.append(&remove);
            panel.list.append(&line);
        } else {
            panel.list.append(&row);
        }
    }
}

fn activate_device(context: &Rc<BluetoothPanelContext>, device: &BluetoothDevice) {
    let verb = if device.connected {
        DeviceVerb::Disconnect
    } else if device.paired {
        DeviceVerb::Connect
    } else {
        DeviceVerb::Pair
    };

    run_device_action(context, device, verb);
}

/// Run one bounded verb.  The handle is kept in the context until the callback
/// runs, so dropping the panel cancels the verb and a program that waits on a
/// prompt the panel never answers is killed by the deadline.  The callback
/// receives the context instead of capturing it, which keeps the widget tree
/// free of a strong cycle.
fn run_action<F>(
    context: &Rc<BluetoothPanelContext>,
    command_line: &str,
    input: Option<&str>,
    callback: F,
) where
    F: FnOnce(Rc<BluetoothPanelContext>, Option<String>, i32) + 'static,
{
    let token = context.next_action.get().wrapping_add(1);

    context.next_action.set(token);

    let weak = Rc::downgrade(context);
    let handle = command::run_input_status_with_timeout(
        command_line,
        input,
        ACTION_TIMEOUT,
        move |output, status| {
            let Some(context) = weak.upgrade() else {
                return;
            };
            let owned = context
                .handle
                .borrow()
                .as_ref()
                .is_some_and(|(held, _)| *held == token);

            if owned {
                context.handle.borrow_mut().take();
            }

            callback(context, output, status);
        },
    );

    if let Some(handle) = handle {
        *context.handle.borrow_mut() = Some((token, handle));
    }
}

fn run_device_action(
    context: &Rc<BluetoothPanelContext>,
    device: &BluetoothDevice,
    verb: DeviceVerb,
) {
    if !context.begin() {
        return;
    }

    let action = DeviceAction {
        verb,
        address: device.address.clone(),
        label: device.label().to_owned(),
    };
    let script = action.script();

    context.panel.set_message(&action.progress());

    run_action(
        context,
        VERB_COMMAND,
        Some(&script),
        move |context, output, status| {
            context.end();

            let logged = status != 0;

            if logged {
                log_output(status, output.as_deref(), action.verb_name(), &action.label);
            }

            // `bluetoothctl` exits successfully even when it did nothing, so the
            // listing decides whether the verb worked.  The session's answer
            // stays beside the action: when the listing says no, its error line
            // is the reason the panel shows and the log keeps.
            *context.action.borrow_mut() = Some(PendingAction {
                action,
                started: Instant::now(),
                output,
                status,
                logged,
            });
            refresh_later(&context, false);
        },
    );
}

fn verify_action(context: &Rc<BluetoothPanelContext>, reading: &BluetoothPanelReading) {
    let pending = context.action.borrow_mut().take();
    let Some(pending) = pending else {
        return;
    };

    if pending.action.verified(&reading.devices) {
        context.panel.set_message(&pending.action.success());

        if let Some(host) = context.host.upgrade() {
            host.refresh();
        }

        return;
    }

    if pending.started.elapsed() < MAX_VERIFY {
        context.panel.set_message(&pending.action.progress());
        context.action.borrow_mut().replace(pending);
        verify_later(context);

        return;
    }

    let reason = pending.output.as_deref().and_then(verb_error);

    // `bluetoothctl` exits successfully even when it did nothing, so the
    // listing's no is the verdict; the answer it printed is the reason, and it
    // is logged here when the status alone did not already do it.
    if !pending.logged {
        log_output(
            pending.status,
            pending.output.as_deref(),
            pending.action.verb_name(),
            &pending.action.label,
        );
    }

    context
        .panel
        .set_error(&pending.action.failure_with(reason.as_deref()));

    if let Some(host) = context.host.upgrade() {
        host.refresh();
    }
}

fn verify_later(context: &Rc<BluetoothPanelContext>) {
    let context = Rc::clone(context);

    gtk::glib::timeout_add_local_once(VERIFY_EVERY, move || {
        refresh_panel(Rc::clone(&context), false);
    });
}

fn refresh_later(context: &Rc<BluetoothPanelContext>, reset_page: bool) {
    let context = Rc::clone(context);

    gtk::glib::timeout_add_local_once(SETTLE, move || {
        refresh_panel(Rc::clone(&context), reset_page);

        if let Some(host) = context.host.upgrade() {
            host.refresh();
        }
    });
}

fn scan(context: &Rc<BluetoothPanelContext>, button: &gtk::Button) {
    if !context.begin() {
        return;
    }

    button.set_sensitive(false);

    let weak_button = button.downgrade();
    let command_line = scan_command();

    context.panel.set_message("Scanning for devices…");

    run_action(
        context,
        &command_line,
        None,
        move |context, output, status| {
            context.end();

            if let Some(button) = weak_button.upgrade() {
                button.set_sensitive(true);
            }

            if status == 0 {
                context.panel.set_message("Scan complete");
            } else {
                log_output(status, output.as_deref(), "scan", "devices");

                let message = match output.as_deref().and_then(verb_error) {
                    Some(reason) => format!("Could not scan for devices: {reason}"),
                    None => "Could not scan for devices".to_owned(),
                };

                context.panel.set_error(&message);
            }

            refresh_later(&context, false);
        },
    );
}

fn show_remove_page(context: &Rc<BluetoothPanelContext>, device: &BluetoothDevice) {
    let panel = Rc::clone(&context.panel);

    panel.clear_page();
    panel.clear_message();
    panel.page.append(&radiopanel::page_title(&format!(
        "Forget {}?",
        device.label()
    )));
    panel.page.append(&radiopanel::page_detail(&format!(
        "This removes the pairing for {}.",
        device.address
    )));

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);

    buttons.set_halign(gtk::Align::End);

    let cancel = radiopanel::page_button("Cancel");

    {
        let weak = Rc::downgrade(&panel);

        cancel.connect_clicked(move |_| {
            if let Some(panel) = weak.upgrade() {
                panel.show_list();
                panel.clear_message();
            }
        });
    }

    let forget = radiopanel::page_button("Forget");

    {
        let weak = Rc::downgrade(context);
        let device = device.clone();

        forget.connect_clicked(move |_| {
            if let Some(context) = weak.upgrade() {
                context.panel.show_list();
                run_device_action(&context, &device, DeviceVerb::Remove);
            }
        });
    }

    buttons.append(&cancel);
    buttons.append(&forget);
    panel.page.append(&buttons);
    panel.show_page();
}

/// Keep a failed verb in the log.  The panel can show only a line or two, and
/// a session's answer arrives wrapped in prompts and colour, so the log names
/// the error line when the session gave one and the cleaned answer otherwise.
/// A failure with no output at all is still logged: the status is then the
/// only thing left to say what happened.
fn log_output(status: i32, output: Option<&str>, verb: &str, name: &str) {
    let answer = output.map(strip_terminal).map(|text| {
        verb_error(&text).unwrap_or_else(|| {
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(" | ")
        })
    });
    let answer = answer.as_deref().unwrap_or("").trim();

    if answer.is_empty() {
        eprintln!("balkr: bluetooth: could not {verb} {name} (status {status})");
    } else {
        eprintln!("balkr: bluetooth: could not {verb} {name} (status {status}): {answer}");
    }
}

/// The panel's two lines and power label for one reading.
pub fn panel_copy(reading: &BluetoothReading) -> (String, String, String) {
    if !reading.known {
        // The reason bluetoothctl gave is the detail: a missing tool, a bus
        // that refused and a controller that is not there are different
        // problems, and the panel does not flatten them into one sentence.
        return (
            "Bluetooth is unavailable".to_owned(),
            reading
                .error
                .clone()
                .unwrap_or_else(|| "No adapter or bluetoothctl answered".to_owned()),
            "Retry".to_owned(),
        );
    }

    if !reading.powered {
        return (
            "Bluetooth is off".to_owned(),
            "The adapter is off".to_owned(),
            "Turn Bluetooth on".to_owned(),
        );
    }

    let adapter = if reading.name.is_empty() {
        reading.address.clone()
    } else if reading.address.is_empty() {
        reading.name.clone()
    } else {
        format!("{} · {}", reading.name, reading.address)
    };

    let mut detail = if reading.devices.is_empty() {
        adapter
    } else {
        format!(
            "{adapter}\n{} connected: {}",
            reading.devices.len(),
            reading.devices.join(", ")
        )
    };

    if reading.discovering {
        detail.push_str("\nDiscovering…");
    }

    if reading.connected() > 0 {
        (
            "Connected".to_owned(),
            detail,
            "Turn Bluetooth off".to_owned(),
        )
    } else {
        (
            "Bluetooth is on".to_owned(),
            detail,
            "Turn Bluetooth off".to_owned(),
        )
    }
}

/// The bare clicks.  With a panel the primary opens it and the secondary
/// switches the radio; without one the primary is still the power switch and
/// the secondary opens the desktop's Bluetooth manager.  A configured command
/// always wins its button.
fn attach_defaults(root: &gtk::Box, host: &ModuleHost, powered: &Rc<Cell<bool>>, panel_open: bool) {
    let actions = &host.settings().actions;

    if actions.primary.is_none() && !panel_open {
        let gesture = gtk::GestureClick::new();
        let powered = Rc::clone(powered);
        let refresh = host.downgrade();

        gesture.set_button(gtk::gdk::BUTTON_PRIMARY);
        gesture.connect_pressed(move |_, _, _, _| {
            switch_power(!powered.get(), &refresh);
        });
        root.add_controller(gesture);
    }

    if actions.secondary.is_none() {
        let gesture = gtk::GestureClick::new();

        gesture.set_button(gtk::gdk::BUTTON_SECONDARY);

        if panel_open {
            let powered = Rc::clone(powered);
            let refresh = host.downgrade();

            gesture.connect_pressed(move |_, _, _, _| {
                switch_power(!powered.get(), &refresh);
            });
        } else {
            gesture.connect_pressed(|_, _, _, _| actions::open_bluetooth());
        }

        root.add_controller(gesture);
    }

    root.set_cursor_from_name(Some("pointer"));
}

fn update(
    module: &ModuleSpec,
    host: &ModuleHost,
    powered: &Rc<Cell<bool>>,
    panel: Option<Rc<RadioPanel>>,
) {
    let callback_host = host.clone();
    let module = module.clone();
    let powered = Rc::clone(powered);
    let show_off = module.boolean("show-off?").unwrap_or(false);
    let panel = panel.clone();
    let panel_available = panel.is_some();
    let actions = callback_host.settings().actions.clone();
    let hint = click_hint(
        panel_available,
        actions.primary.is_some(),
        actions.secondary.is_some(),
    );
    let with_hint = move |base: String| match hint {
        Some(hint) => format!("{base}\n{hint}"),
        None => base,
    };

    host.run_command(COMMAND, move |text| {
        let Some(text) = text else {
            eprintln!("balkr: bluetooth: the adapter reading did not answer");

            if let Some(panel) = panel.as_deref() {
                panel.set_state("Bluetooth is not answering", "", "Retry", true);
            }

            return;
        };
        let reading = parse(&text);

        powered.set(reading.powered);

        if let Some(panel) = panel.as_deref() {
            let (status, detail, toggle) = panel_copy(&reading);

            panel.set_state(&status, &detail, &toggle, false);
        }

        callback_host.remove_class("off");
        callback_host.remove_class("connected");
        callback_host.remove_class("discovering");
        callback_host.remove_class("idle");

        let count = reading.connected().to_string();
        let names = reading.devices.join(", ");
        let state = if reading.powered { "on" } else { "off" };
        let values = [
            ("count", count.as_str()),
            ("names", names.as_str()),
            ("state", state),
            ("name", reading.name.as_str()),
            ("address", reading.address.as_str()),
        ];
        let configured_tooltip = callback_host.settings().tooltip.clone();

        if !reading.known {
            // Quiet without a way to explain the missing reader; visible when
            // a panel or `#:show-off?` gives the user something to do.
            if !show_off && panel.is_none() {
                callback_host.set_visible(false);

                return;
            }

            callback_host.set_visible(true);
            callback_host.add_class("off");
            callback_host.present_with(
                module
                    .text("unavailable-format")
                    .as_deref()
                    .unwrap_or("no bluetooth"),
                icons::BLUETOOTH_OFF,
                configured_tooltip.as_deref(),
                &values,
            );

            if configured_tooltip.is_none() {
                let tooltip = match reading.error.as_deref() {
                    Some(error) => format!("Bluetooth is not available\n{error}"),
                    None => "Bluetooth is not available".to_owned(),
                };

                callback_host.set_tooltip(&tooltip);
            }

            if let Some(panel) = panel.as_deref() {
                let (status, detail, toggle) = panel_copy(&reading);

                panel.set_state(&status, &detail, &toggle, true);
            }

            return;
        }

        if !reading.powered {
            callback_host.add_class("off");
            callback_host.present_with(
                module.text("disabled-format").as_deref().unwrap_or("off"),
                module
                    .text("disabled-icon")
                    .as_deref()
                    .unwrap_or(icons::BLUETOOTH_OFF),
                configured_tooltip.as_deref(),
                &values,
            );

            if configured_tooltip.is_none() {
                callback_host.set_tooltip(&with_hint(reading.tooltip()));
            }

            return;
        }

        if reading.discovering {
            callback_host.add_class("discovering");
        }

        if reading.connected() > 0 {
            callback_host.add_class("connected");
        } else {
            callback_host.add_class("idle");
        }

        let show_count = module.boolean("show-count?").unwrap_or(false);
        let format = module.text("format").unwrap_or_else(|| {
            if show_count {
                "{icon} {count}".to_owned()
            } else {
                "{icon}".to_owned()
            }
        });

        callback_host.present_with(
            &format,
            callback_host
                .settings()
                .icon
                .as_deref()
                .unwrap_or(icons::BLUETOOTH),
            configured_tooltip.as_deref(),
            &values,
        );

        if configured_tooltip.is_none() {
            callback_host.set_tooltip(&with_hint(reading.tooltip()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_names_the_adapter_and_its_devices() {
        let reading = parse(
            "Controller 00:1A:7D:DA:71:13 (public)\nAlias: Bálkr\nPowered: yes\n\n##devices\nDevice 11:22:33:44:55:66 Headphones\n",
        );
        let (status, detail, toggle) = panel_copy(&reading);

        assert_eq!(status, "Connected");
        assert_eq!(detail, "Bálkr · 00:1A:7D:DA:71:13\n1 connected: Headphones");
        assert_eq!(toggle, "Turn Bluetooth off");
    }

    #[test]
    fn an_off_panel_offers_to_turn_the_adapter_on() {
        let reading = parse("Powered: no\nAlias: Bálkr\n");
        let (status, detail, toggle) = panel_copy(&reading);

        assert_eq!(status, "Bluetooth is off");
        assert_eq!(detail, "The adapter is off");
        assert_eq!(toggle, "Turn Bluetooth on");
    }

    #[test]
    fn a_missing_adapter_is_unavailable() {
        let reading = parse("\n##devices\n");
        let (status, detail, toggle) = panel_copy(&reading);

        assert_eq!(status, "Bluetooth is unavailable");
        assert_eq!(detail, "No adapter or bluetoothctl answered");
        assert_eq!(toggle, "Retry");
    }

    #[test]
    fn a_powered_adapter_with_no_devices_says_so() {
        let reading = parse("Powered: yes\nAlias: Bálkr\n");
        let (status, detail, toggle) = panel_copy(&reading);

        assert_eq!(status, "Bluetooth is on");
        assert_eq!(detail, "Bálkr");
        assert_eq!(toggle, "Turn Bluetooth off");
    }

    #[test]
    fn a_discovering_panel_says_so() {
        let reading = parse("Powered: yes\nAlias: Bálkr\nDiscovering: yes\n");
        let (status, detail, _) = panel_copy(&reading);

        assert_eq!(status, "Bluetooth is on");
        assert!(detail.contains("Discovering…"));
    }

    #[test]
    fn click_hints_follow_the_configured_buttons() {
        assert_eq!(
            click_hint(true, false, false),
            Some("Click: panel · Right-click: power")
        );
        assert_eq!(
            click_hint(false, false, false),
            Some("Click: power · Right-click: manager")
        );
        assert_eq!(click_hint(true, true, true), None);
        assert_eq!(click_hint(true, true, false), Some("Right-click: manager"));
        assert_eq!(click_hint(true, false, true), Some("Click: panel"));
        assert_eq!(click_hint(false, false, true), Some("Click: power"));
    }

    #[test]
    fn a_powered_adapter_names_its_devices() {
        let text = "Controller 00:1A:7D:DA:71:13 (public)\n\
                    \tName: workstation\n\
                    \tAlias: Bálkr\n\
                    \tPowered: yes\n\
                    \tDiscoverable: no\n\
                    \tDiscovering: yes\n\
                    \n##devices\n\
                    Device 11:22:33:44:55:66 Headphones\n\
                    Device AA:BB:CC:DD:EE:FF Keyboard\n";

        let reading = parse(text);

        assert!(reading.powered);
        assert!(reading.discovering);
        assert_eq!(reading.name, "Bálkr");
        assert_eq!(reading.address, "00:1A:7D:DA:71:13");
        assert_eq!(reading.devices, vec!["Headphones", "Keyboard"]);
        assert_eq!(
            reading.tooltip(),
            "Bálkr · 00:1A:7D:DA:71:13\n2 connected: Headphones, Keyboard\nDiscovering…"
        );
    }

    #[test]
    fn a_machine_without_the_tool_is_not_a_powered_off_adapter() {
        let reading = parse("\n##devices\n");

        assert!(!reading.known);
        assert!(!reading.powered);
    }

    #[test]
    fn a_powered_adapter_with_nothing_attached_says_so() {
        let reading = parse("Powered: yes\nAlias: hci0\n\n##devices\n");

        assert!(reading.powered);
        assert_eq!(reading.connected(), 0);
        assert!(reading.tooltip().contains("No device connected"));
    }

    #[test]
    fn an_unpowered_adapter_is_off_even_if_it_was_discovering() {
        let reading = parse("Powered: no\nDiscovering: no\n");

        assert!(!reading.powered);
        assert_eq!(reading.tooltip(), "Bluetooth is off");
    }

    #[test]
    fn a_device_name_with_spaces_stays_one_name() {
        let reading = parse("Powered: yes\n\n##devices\nDevice 11:22:33:44:55:66 Bálkr Buds Pro\n");

        assert_eq!(reading.devices, vec!["Bálkr Buds Pro"]);
    }

    #[test]
    fn the_panel_keeps_one_row_per_address_with_its_flags() {
        let text = "Controller 00:1A:7D:DA:71:13 (public)\n\
                    Alias: Bálkr\n\
                    Powered: yes\n\
                    \n##known\n\
                    Device 11:22:33:44:55:66 Headphones\n\
                    Device AA:BB:CC:DD:EE:FF\n\
                    \n##paired\n\
                    Device 11:22:33:44:55:66 Headphones\n\
                    \n##connected\n\
                    Device 11:22:33:44:55:66 Headphones\n";

        let devices = panel_devices(text);

        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].address, "11:22:33:44:55:66");
        assert_eq!(devices[0].name, "Headphones");
        assert!(devices[0].paired);
        assert!(devices[0].connected);
        // A device with no alias still has a row, named by its address.
        assert_eq!(devices[1].address, "AA:BB:CC:DD:EE:FF");
        assert!(!devices[1].paired);
        assert!(!devices[1].connected);
        assert_eq!(devices[1].label(), "AA:BB:CC:DD:EE:FF");
    }

    #[test]
    fn a_panel_device_name_with_spaces_stays_one_name() {
        let devices = panel_devices(
            "##known\nDevice 11:22:33:44:55:66 Bálkr Buds Pro\n\
             ##paired\nDevice 11:22:33:44:55:66 Bálkr Buds Pro\n",
        );

        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].label(), "Bálkr Buds Pro");
        assert!(devices[0].paired);
        assert!(!devices[0].connected);
    }

    #[test]
    fn a_device_outside_any_section_is_not_a_row() {
        // `bluetoothctl info` prints `Device MAC (random)` lines too; only the
        // listings under a marker are the panel's devices.
        assert!(panel_devices("Device 11:22:33:44:55:66 Headphones\n").is_empty());
    }

    #[test]
    fn a_verb_is_one_session_with_an_agent_and_no_timeout() {
        let connect = connect_script("11:22:33:44:55:66");

        assert!(connect.starts_with("agent NoInputNoOutput\ndefault-agent\n"));
        assert!(connect.contains("trust 11:22:33:44:55:66\n"));
        assert!(connect.contains("connect 11:22:33:44:55:66\n"));
        assert!(connect.ends_with("quit\n"));
        // `--timeout` keeps bluetoothctl alive for the whole timeout even when
        // the command is done; a verb must not carry it.
        assert!(!connect.contains("--timeout"));

        let pair = pair_script("11:22:33:44:55:66");

        assert!(pair.contains("pairable on\n"));
        assert!(pair.contains("pair 11:22:33:44:55:66\n"));
        assert!(pair.contains("trust 11:22:33:44:55:66\n"));
        assert!(pair.contains("connect 11:22:33:44:55:66\n"));
        assert!(pair.ends_with("quit\n"));

        let remove = remove_script("11:22:33:44:55:66");

        assert!(remove.contains("disconnect 11:22:33:44:55:66\n"));
        assert!(remove.contains("remove 11:22:33:44:55:66\n"));

        let disconnect = disconnect_script("11:22:33:44:55:66");

        assert!(disconnect.contains("disconnect 11:22:33:44:55:66\n"));

        assert!(power_script(true).contains("power on\n"));
        assert!(power_script(false).contains("power off\n"));
        assert_eq!(
            scan_command(),
            "LC_MESSAGES=C bluetoothctl --timeout 12 scan on 2>&1"
        );
    }

    #[test]
    fn a_missing_or_failing_reader_keeps_its_reason() {
        let missing = parse("##missing\n\n##devices\n");

        assert!(!missing.known);
        assert_eq!(
            missing.error.as_deref(),
            Some("bluetoothctl is not installed")
        );
        assert_eq!(panel_copy(&missing).1, "bluetoothctl is not installed");

        let bare = parse("No default controller available\n\n##devices\n");

        assert!(!bare.known);
        assert_eq!(
            bare.error.as_deref(),
            Some("No default controller available")
        );

        let refused = parse(
            "Failed to connect to system D-Bus: Failed to connect to socket /run/dbus/system_bus_socket: No such file or directory\n\n##devices\n",
        );

        assert!(!refused.known);
        assert!(
            refused
                .error
                .as_deref()
                .is_some_and(|error| error.contains("Failed to connect to system D-Bus"))
        );
    }

    #[test]
    fn a_session_answer_names_its_error_through_the_terminal_noise() {
        let answer = "Waiting to connect to bluetoothd...\r\u{1b}[0;94m[bluetoothctl]> \u{1b}[0magent NoInputNoOutput\r\n\
                      \u{1b}[0;93m[CHG]\u{1b}[0m Controller C8:A3:E8:76:98:80 Pairable: yes\r\n\
                      [bluetoothctl]> Device DC:2C:26:05:6D:15 not available\r\n\
                      \u{1b}[1;39m[DC:2C:26:05:6D:15] Scan and connect (yes,no): \u{1b}[0mquit\r\n\
                      [bluetoothctl]> Failed to connect: org.bluez.Error.AuthenticationFailed\r\n";

        assert_eq!(
            verb_error(answer).as_deref(),
            Some("Device DC:2C:26:05:6D:15 not available")
        );
        assert!(!strip_terminal(answer).contains('\u{1b}'));
        assert_eq!(
            verb_error("Agent registered\nDevice DC:2C:26:05:6D:15 Connected: yes\n"),
            None
        );
    }

    #[test]
    fn a_failed_verb_keeps_bluezs_own_reason() {
        let action = DeviceAction {
            verb: DeviceVerb::Connect,
            address: "11:22:33:44:55:66".to_owned(),
            label: "Keychron K2".to_owned(),
        };

        assert_eq!(
            action.failure_with(Some(
                "Failed to connect: org.bluez.Error.AuthenticationFailed"
            )),
            "Could not connect to Keychron K2: Failed to connect: org.bluez.Error.AuthenticationFailed"
        );
        assert_eq!(
            action.failure_with(None),
            "Could not connect to Keychron K2. Make sure it is in range and turned on."
        );
    }

    #[test]
    fn the_panel_reads_the_adapter_and_every_device_it_knows() {
        let text = "Controller 00:1A:7D:DA:71:13 (public)\n\
                    Alias: Bálkr\n\
                    Powered: yes\n\
                    \n##known\n\
                    Device 11:22:33:44:55:66 Headphones\n\
                    Device AA:BB:CC:DD:EE:FF\n\
                    \n##paired\n\
                    Device 11:22:33:44:55:66 Headphones\n\
                    \n##connected\n\
                    Device 11:22:33:44:55:66 Headphones\n";

        let reading = panel_reading(text);

        assert!(reading.adapter.powered);
        assert_eq!(reading.adapter.devices, vec!["Headphones"]);
        assert_eq!(reading.devices.len(), 2);
        assert_eq!(reading.devices[0].label(), "Headphones");
        assert!(reading.devices[0].paired);
        assert!(reading.devices[0].connected);
        assert_eq!(reading.devices[1].label(), "AA:BB:CC:DD:EE:FF");
        assert!(!reading.devices[1].paired);
    }

    #[test]
    fn a_nameless_device_does_not_repeat_its_address() {
        let nameless = BluetoothDevice {
            address: "AA:BB:CC:DD:EE:FF".to_owned(),
            ..BluetoothDevice::default()
        };
        let named = BluetoothDevice {
            name: "Headphones".to_owned(),
            paired: true,
            ..nameless.clone()
        };

        assert_eq!(device_detail(&nameless), "Not connected");
        assert_eq!(device_detail(&named), "AA:BB:CC:DD:EE:FF · Paired");
    }

    #[test]
    fn devices_are_sorted_connected_then_paired_then_by_name() {
        let text = "Powered: yes\n\
                    ##known\n\
                    Device 00:00:00:00:00:03 Zed\n\
                    Device 00:00:00:00:00:01 Alpha\n\
                    Device 00:00:00:00:00:02 Paired\n\
                    Device 00:00:00:00:00:04 Connected\n\
                    ##paired\n\
                    Device 00:00:00:00:00:02 Paired\n\
                    ##connected\n\
                    Device 00:00:00:00:00:04 Connected\n";

        let devices = panel_reading(text).devices;
        let labels: Vec<&str> = devices.iter().map(|device| device.label()).collect();

        assert_eq!(labels, ["Connected", "Paired", "Alpha", "Zed"]);
    }

    #[test]
    fn a_verb_is_verified_by_the_listing_not_the_exit_status() {
        let headphones = BluetoothDevice {
            address: "11:22:33:44:55:66".to_owned(),
            name: "Headphones".to_owned(),
            paired: true,
            connected: true,
        };
        let idle_headphones = BluetoothDevice {
            connected: false,
            ..headphones.clone()
        };
        let keyboard = BluetoothDevice {
            address: "AA:BB:CC:DD:EE:FF".to_owned(),
            name: "Keyboard".to_owned(),
            paired: false,
            connected: false,
        };
        let devices = vec![headphones.clone(), keyboard.clone()];

        let action = |verb, address: &str| DeviceAction {
            verb,
            address: address.to_owned(),
            label: "a device".to_owned(),
        };

        assert!(action(DeviceVerb::Connect, "11:22:33:44:55:66").verified(&devices));
        assert!(!action(DeviceVerb::Connect, "AA:BB:CC:DD:EE:FF").verified(&devices));
        assert!(!action(DeviceVerb::Disconnect, "11:22:33:44:55:66").verified(&devices));
        assert!(action(DeviceVerb::Disconnect, "11:22:33:44:55:66").verified(&[idle_headphones]));
        assert!(!action(DeviceVerb::Pair, "AA:BB:CC:DD:EE:FF").verified(&devices));
        assert!(
            action(DeviceVerb::Pair, "AA:BB:CC:DD:EE:FF").verified(&[BluetoothDevice {
                paired: true,
                ..keyboard.clone()
            }])
        );
        // A device that is gone is no longer paired: `remove` succeeded.
        assert!(!action(DeviceVerb::Remove, "11:22:33:44:55:66").verified(&devices));
        assert!(action(DeviceVerb::Remove, "11:22:33:44:55:66").verified(&[]));
    }
}
