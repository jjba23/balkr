// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The Wi-Fi reading, ported from `modules/wifi.c`.
//!
//! The radio's state and the active access point are nmcli's answer.  A bare
//! primary click opens the reading's own quick panel: the radio state, every
//! network the radio can see, every saved profile, and one click from any of
//! them.  A secured network asks for its key on a second page of the same
//! panel, and the key reaches NetworkManager on standard input, never through a
//! command line.  A right click switches the radio.  `#:panel? #f` restores the
//! old click-to-editor behavior.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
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
use crate::nmcli;
use crate::radiopanel::{self, RadioPanel, RadioPanelText};

pub const COMMAND: &str = "command -v nmcli >/dev/null 2>&1 || \
     { printf '##unavailable\\n'; exit 0; }; \
     radio=$(LC_MESSAGES=C nmcli radio wifi 2>/dev/null) || { printf '##unavailable\\n'; exit 0; }; \
     printf 'radio:%s\\n' \"$radio\"; \
     LC_MESSAGES=C nmcli -t -f ACTIVE,SSID,SIGNAL dev wifi 2>/dev/null";
/// The mode of each connected Wi-Fi interface, so a hotspot is told apart from
/// an ordinary client link.  `awk` and `printf` are POSIX; no extra tool is
/// needed.
const MODES_SCRIPT: &str = "printf '\\n##modes\\n'; \
     for dev in $(LC_MESSAGES=C nmcli -t -f DEVICE,TYPE,STATE dev status 2>/dev/null | \
       awk -F: '$2 == \"wifi\" && $3 ~ /^connected/ { print $1 }'); do \
       conn=$(LC_MESSAGES=C nmcli -g GENERAL.CONNECTION dev show \"$dev\" 2>/dev/null); \
       [ -n \"$conn\" ] && printf 'mode:%s:%s\\n' \"$dev\" \"$(LC_MESSAGES=C nmcli -g 802-11-wireless.mode connection show \"$conn\" 2>/dev/null)\"; \
     done";

/// The kernel's own interface listing.  It is the fallback for a machine
/// without NetworkManager: the link state is still readable, even when nothing
/// here can change it.  Virtual devices (bridges, veth pairs, tunnels) have no
/// `device` symlink and are left out; USB, RNDIS, Bluetooth PAN and WWAN names
/// are kept even when the kernel does not link them under `device`.
const SYS_SCRIPT: &str = "printf '\\n##sys\\n'; \
     for path in /sys/class/net/*; do \
       dev=${path##*/}; \
       [ \"$dev\" = lo ] && continue; \
       physical=0; \
       [ -e \"$path/device\" ] && physical=1; \
       [ -d \"$path/wireless\" ] && physical=1; \
       [ -d \"$path/wwan\" ] && physical=1; \
       case \"$dev\" in usb*|rndis*|bnep*|wwan*) physical=1;; esac; \
       [ \"$physical\" = 1 ] || continue; \
       kind=ethernet; \
       [ -d \"$path/wireless\" ] && kind=wifi; \
       [ -d \"$path/wwan\" ] && kind=wwan; \
       case \"$dev\" in usb*|rndis*|bnep*) kind=tethering;; wwan*) kind=wwan;; esac; \
       state=$(cat \"$path/operstate\" 2>/dev/null || echo unknown); \
       carrier=$(cat \"$path/carrier\" 2>/dev/null || echo 0); \
       speed=$(cat \"$path/speed\" 2>/dev/null || echo \"\"); \
       printf 'iface:%s:%s:%s:%s:%s\\n' \"$dev\" \"$kind\" \"$state\" \"$carrier\" \"$speed\"; \
     done";

/// The `network` reading: the Wi-Fi scan and interface status when nmcli
/// answers, and the kernel listing always.  A machine without NetworkManager
/// still gets a wired/Wi-Fi/tethering reading from sysfs.
fn network_command() -> String {
    format!(
        "if command -v nmcli >/dev/null 2>&1; then \
           radio=$(LC_MESSAGES=C nmcli radio wifi 2>/dev/null) && printf 'radio:%s\\n' \"$radio\"; \
           LC_MESSAGES=C nmcli -t -f ACTIVE,SSID,SIGNAL dev wifi 2>/dev/null; \
           printf '\\n##devices\\n'; \
           LC_MESSAGES=C nmcli -t -f DEVICE,TYPE,STATE,CONNECTION dev status 2>/dev/null; \
           {MODES_SCRIPT}; \
         fi; \
         {SYS_SCRIPT}"
    )
}

/// The panel's wider listing: the radio, the scan, the saved profiles, the
/// interfaces, their modes and the kernel fallback.  The markers let one parser
/// fill the header and the rows from a single answer.
fn panel_command() -> String {
    format!(
        "if command -v nmcli >/dev/null 2>&1; then \
           radio=$(LC_MESSAGES=C nmcli radio wifi 2>/dev/null) && printf 'radio:%s\\n' \"$radio\"; \
           LC_MESSAGES=C nmcli -t -f ACTIVE,SSID,SIGNAL,SECURITY dev wifi 2>/dev/null; \
           printf '\\n##saved\\n'; \
           LC_MESSAGES=C nmcli -t -f NAME,TYPE,DEVICE connection show 2>/dev/null; \
           printf '\\n##devices\\n'; \
           LC_MESSAGES=C nmcli -t -f DEVICE,TYPE,STATE,CONNECTION dev status 2>/dev/null; \
           {MODES_SCRIPT}; \
         fi; \
         {SYS_SCRIPT}"
    )
}
pub const DEFAULT_INTERVAL_SECONDS: u32 = 5;

/// NetworkManager applies a change on its own event loop; reading in the same
/// turn would paint the network the reader just left.
const SETTLE: Duration = Duration::from_millis(900);
/// A panel listing that never answers must not leave the panel looking as if
/// it were still checking.
const PANEL_TIMEOUT: Duration = Duration::from_secs(10);
/// The outer deadline for a verb.  It is shorter than [`MAX_ACTION`] so the
/// callback lands and clears the guard before another click can start.
const ACTION_TIMEOUT: Duration = Duration::from_secs(30);
/// A verb that never answers must not leave the panel refusing every click.
const MAX_ACTION: Duration = Duration::from_secs(35);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiReading {
    /// nmcli answered and an adapter is there.  A missing program is not the
    /// same as a switched-off radio, and the panel says which one it is.
    pub known: bool,
    pub enabled: bool,
    pub ssid: Option<String>,
    pub signal: i32,
}

/// The panel's wider reading: the scan, the saved profiles, the interfaces,
/// their modes and the kernel's own view of the link.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WifiSnapshot {
    pub known: bool,
    pub enabled: bool,
    /// NetworkManager answered: the panel may manage connections.
    pub nmcli: bool,
    pub networks: Vec<nmcli::WifiNetwork>,
    pub saved: Vec<nmcli::WifiSaved>,
    pub device: Option<nmcli::WifiDevice>,
    /// Every wired, wireless, mobile and tethered interface nmcli named.
    pub interfaces: Vec<nmcli::NetworkInterface>,
    /// The kernel's `/sys/class/net` listing, always present on Linux.
    pub sys: Vec<nmcli::SysInterface>,
    /// The `802-11-wireless.mode` of each connected wireless interface.
    pub modes: BTreeMap<String, String>,
}

impl WifiSnapshot {
    /// The reading the bar paints, from the scan's active network or from the
    /// interface's connection when the scan's flag is missing.
    pub fn reading(&self) -> WifiReading {
        let active = self
            .networks
            .iter()
            .find(|network| network.active)
            .or_else(|| {
                self.device
                    .as_ref()
                    .filter(|device| device.connected)
                    .and_then(|device| {
                        self.networks
                            .iter()
                            .find(|network| network.ssid == device.connection)
                    })
            });

        WifiReading {
            known: self.known,
            enabled: self.enabled,
            ssid: active.map(|network| network.ssid.clone()),
            signal: active.map(|network| network.signal).unwrap_or(0),
        }
    }

    /// The saved profile that carries `ssid`, if any.  NetworkManager names a
    /// profile after the network it was created for in the ordinary case; a
    /// profile the reader renamed is still reachable from the saved section.
    pub fn saved_for(&self, ssid: &str) -> Option<&nmcli::WifiSaved> {
        self.saved.iter().find(|saved| saved.name == ssid)
    }
}

pub fn parse(text: &str) -> WifiReading {
    snapshot(text).reading()
}

/// Read the panel's whole answer: the radio, the scan, the saved profiles, the
/// interfaces, their modes and the kernel fallback, each section after its
/// marker.
pub fn snapshot(text: &str) -> WifiSnapshot {
    let mut snapshot = WifiSnapshot::default();
    let mut section = Section::Scan;

    for line in text.lines() {
        let line = line.trim_end_matches('\r');

        match line {
            "##unavailable" => continue,
            "##saved" => {
                snapshot.nmcli = true;
                section = Section::Saved;

                continue;
            }
            "##devices" => {
                snapshot.nmcli = true;
                section = Section::Devices;

                continue;
            }
            "##sys" => {
                section = Section::Sys;

                continue;
            }
            "##modes" => {
                section = Section::Modes;

                continue;
            }
            _ => {}
        }

        if let Some(radio) = line.strip_prefix("radio:") {
            snapshot.known = true;
            snapshot.enabled = radio.trim() == "enabled";

            continue;
        }

        if line.is_empty() {
            continue;
        }

        match section {
            Section::Scan => {
                if let Some(network) = nmcli::wifi_network(line) {
                    snapshot.networks.push(network);
                }
            }
            Section::Saved => {
                if let Some(saved) = nmcli::wifi_saved(line) {
                    snapshot.saved.push(saved);
                }
            }
            Section::Devices => {
                if snapshot.device.is_none()
                    && let Some(device) = nmcli::wifi_device(line)
                {
                    snapshot.device = Some(device);
                }

                if let Some(interface) = nmcli::network_interface(line) {
                    snapshot.interfaces.push(interface);
                }
            }
            Section::Sys => {
                if let Some(interface) = nmcli::sys_interface(line) {
                    snapshot.sys.push(interface);
                }
            }
            Section::Modes => {
                if let Some(rest) = line.strip_prefix("mode:")
                    && let Some((device, mode)) = rest.split_once(':')
                {
                    snapshot.modes.insert(device.to_owned(), mode.to_owned());
                }
            }
        }
    }

    snapshot.networks = nmcli::collapse_networks(snapshot.networks);
    merge_sysfs(&mut snapshot);

    snapshot
}

/// Put the kernel's link state beside nmcli's answer.  nmcli wins when it
/// answered; sysfs supplies the speed, the interfaces nmcli did not list and
/// the whole reading when NetworkManager is not installed.  A Wi-Fi interface
/// in AP mode is a hotspot, which is tethering.
fn merge_sysfs(snapshot: &mut WifiSnapshot) {
    for system in &snapshot.sys {
        match snapshot
            .interfaces
            .iter_mut()
            .find(|interface| interface.device == system.device)
        {
            Some(interface) => {
                interface.speed = system.speed;

                if !snapshot.nmcli {
                    interface.state = system.state.clone();
                    interface.connected = system.connected();

                    if interface.kind.is_empty() {
                        interface.kind = system.kind.clone();
                    }
                }

                if system.kind == "tethering" {
                    interface.tethering = true;
                }
            }
            None => snapshot.interfaces.push(nmcli::NetworkInterface {
                device: system.device.clone(),
                kind: system.kind.clone(),
                state: system.state.clone(),
                connection: String::new(),
                connected: system.connected(),
                speed: system.speed,
                tethering: system.kind == "tethering"
                    || nmcli::NetworkInterface::tethering_name(&system.device),
            }),
        }
    }

    for interface in &mut snapshot.interfaces {
        if snapshot
            .modes
            .get(&interface.device)
            .is_some_and(|mode| mode == "ap")
        {
            interface.tethering = true;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Scan,
    Saved,
    Devices,
    Sys,
    Modes,
}

/// The kind of link the broad `network` reading names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetworkKind {
    #[default]
    None,
    Wifi,
    Wired,
    Tethering,
    Mobile,
}

impl NetworkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NetworkKind::None => "none",
            NetworkKind::Wifi => "wifi",
            NetworkKind::Wired => "ethernet",
            NetworkKind::Tethering => "tethering",
            NetworkKind::Mobile => "wwan",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            NetworkKind::None => "Network",
            NetworkKind::Wifi => "Wi-Fi",
            NetworkKind::Wired => "Wired",
            NetworkKind::Tethering => "Tethering",
            NetworkKind::Mobile => "Mobile",
        }
    }
}

/// The broad reading: the link carrying the default route, or the first
/// connected interface when the kernel has no default route.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NetworkReading {
    pub known: bool,
    pub kind: NetworkKind,
    pub state: String,
    pub interface: String,
    pub connection: String,
    pub ssid: Option<String>,
    pub signal: i32,
    pub speed: Option<u64>,
    pub connected: bool,
}

pub fn network_reading(snapshot: &WifiSnapshot) -> NetworkReading {
    network_reading_with(snapshot, default_route_interface().as_deref())
}

fn network_reading_with(snapshot: &WifiSnapshot, default: Option<&str>) -> NetworkReading {
    let known = snapshot.nmcli || !snapshot.interfaces.is_empty();
    let wifi = snapshot.reading();

    let chosen = default
        .and_then(|device| {
            snapshot
                .interfaces
                .iter()
                .find(|interface| interface.device == device)
        })
        .or_else(|| {
            snapshot
                .interfaces
                .iter()
                .find(|interface| interface.connected && interface.kind != "wifi")
        })
        .or_else(|| {
            snapshot
                .interfaces
                .iter()
                .find(|interface| interface.connected)
        })
        .or_else(|| snapshot.interfaces.first());

    let Some(interface) = chosen else {
        return NetworkReading {
            known,
            state: if known { "disconnected" } else { "unavailable" }.to_owned(),
            ..NetworkReading::default()
        };
    };
    let kind = if interface.tethering {
        NetworkKind::Tethering
    } else {
        match interface.kind.as_str() {
            "wifi" => NetworkKind::Wifi,
            "wwan" | "gsm" | "cdma" => NetworkKind::Mobile,
            "tethering" => NetworkKind::Tethering,
            _ => NetworkKind::Wired,
        }
    };
    let (ssid, signal) = if kind == NetworkKind::Wifi
        || (kind == NetworkKind::Tethering && interface.kind == "wifi")
    {
        let ssid = wifi
            .ssid
            .clone()
            .or_else(|| (!interface.connection.is_empty()).then(|| interface.connection.clone()));

        (ssid, wifi.signal)
    } else {
        (None, 0)
    };

    NetworkReading {
        known,
        kind,
        state: if interface.connected {
            "connected".to_owned()
        } else {
            interface.state.clone()
        },
        interface: interface.device.clone(),
        connection: interface.connection.clone(),
        ssid,
        signal,
        speed: interface.speed,
        connected: interface.connected,
    }
}

fn default_route_interface() -> Option<String> {
    let text = std::fs::read_to_string("/proc/net/route").ok()?;

    nmcli::default_route_interface(&text)
}

fn format_speed(speed: Option<u64>) -> String {
    match speed.filter(|speed| *speed > 0) {
        Some(speed) if speed >= 1000 => {
            let gbps = speed as f64 / 1000.0;

            if (gbps - gbps.round()).abs() < 0.05 {
                format!("{gbps:.0} Gbit/s")
            } else {
                format!("{gbps:.1} Gbit/s")
            }
        }
        Some(speed) => format!("{speed} Mbit/s"),
        None => String::new(),
    }
}

/// The broad reading's hover text.  The SSID or profile name is shown only when
/// the configuration already allows a name on screen.
pub fn network_tooltip(reading: &NetworkReading, show_name: bool) -> String {
    if !reading.known {
        return "No network reader answered".to_owned();
    }

    if reading.kind == NetworkKind::None {
        return "No network connection".to_owned();
    }

    let mut parts = vec![reading.kind.label().to_owned()];

    if reading.connected {
        parts.push("connected".to_owned());
    } else if !reading.state.is_empty() {
        parts.push(reading.state.clone());
    }

    if !reading.interface.is_empty() {
        parts.push(reading.interface.clone());
    }

    if let Some(ssid) = reading
        .ssid
        .as_deref()
        .filter(|ssid| show_name && !ssid.is_empty())
    {
        parts.push(ssid.to_owned());
    } else if let Some(connection) = Some(reading.connection.as_str()).filter(|connection| {
        show_name && !connection.is_empty() && *connection != reading.interface
    }) {
        parts.push(connection.to_owned());
    }

    let speed = format_speed(reading.speed);

    if !speed.is_empty() {
        parts.push(speed);
    } else if reading.signal > 0 {
        parts.push(format!("{}%", reading.signal));
    }

    parts.join(" · ")
}

/// The `network` panel's two lines and power label.  The power switch is still
/// the Wi-Fi radio: the broader reading does not pretend it can power a wired
/// link.
pub fn network_panel_copy(
    reading: &NetworkReading,
    show_name: bool,
    enabled: bool,
) -> (String, String, String) {
    let toggle = if enabled {
        "Turn Wi-Fi off"
    } else {
        "Turn Wi-Fi on"
    };

    if !reading.known {
        return (
            "Network is unavailable".to_owned(),
            "No interface and no nmcli answered".to_owned(),
            "Retry".to_owned(),
        );
    }

    if reading.kind == NetworkKind::None || !reading.connected {
        let status = if reading.kind == NetworkKind::None {
            "No network connection".to_owned()
        } else {
            format!("{} is not connected", reading.kind.label())
        };

        return (status, String::new(), toggle.to_owned());
    }

    let mut detail = vec![reading.kind.label().to_owned()];

    if !reading.interface.is_empty() {
        detail.push(reading.interface.clone());
    }

    if let Some(ssid) = reading
        .ssid
        .as_deref()
        .filter(|ssid| show_name && !ssid.is_empty())
    {
        detail.push(ssid.to_owned());
    }

    let speed = format_speed(reading.speed);

    if !speed.is_empty() {
        detail.push(speed);
    } else if reading.signal > 0 {
        detail.push(format!("{}% signal", reading.signal));
    }

    let status = if reading.kind == NetworkKind::Tethering {
        "Tethering"
    } else {
        "Connected"
    };

    (status.to_owned(), detail.join(" · "), toggle.to_owned())
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let module = module.clone();
    let network = module.kind == "network";
    let (root, host) = ModuleHost::new(
        &module,
        DEFAULT_INTERVAL_SECONDS,
        context.spacing,
        context.icon_font.as_deref(),
    );

    host.add_label();

    let enabled = Rc::new(Cell::new(false));
    let (panel, panel_context) =
        if host.settings().actions.primary.is_none() && module.boolean("panel?").unwrap_or(true) {
            let toggle_enabled = Rc::clone(&enabled);
            let retry_host = host.clone();
            let toggle_host = host.downgrade();
            let panel = Rc::new(RadioPanel::new(
                &root,
                RadioPanelText {
                    scope: &context.widget_id,
                    title: if network { "Network" } else { "Wi-Fi" },
                    status: "Checking the radio…",
                    detail: "",
                    toggle: "Turn Wi-Fi on",
                    settings: "Network Settings…",
                },
                move || {
                    command::spawn(if toggle_enabled.get() {
                        "nmcli radio wifi off"
                    } else {
                        "nmcli radio wifi on"
                    });
                    refresh_host(&toggle_host);
                },
                move || retry_host.refresh(),
                actions::open_network,
            ));

            let panel_context = Rc::new(WifiPanelContext {
                panel: Rc::clone(&panel),
                host: host.downgrade(),
                show_ssid: module.boolean("show-ssid?").unwrap_or(false)
                    || module.boolean("show-name?").unwrap_or(false),
                include_wired: network,
                generation: Cell::new(0),
                busy: Cell::new(None),
                pending: RefCell::new(None),
                action: RefCell::new(None),
                next_action: Cell::new(0),
            });

            let rescan_button = panel.add_action("Rescan");

            {
                let weak = Rc::downgrade(&panel_context);
                let button = rescan_button.clone();

                rescan_button.connect_clicked(move |_| {
                    if let Some(context) = weak.upgrade() {
                        rescan(&context, &button);
                    }
                });
            }

            let hidden_button = panel.add_action("Hidden network…");

            {
                let weak = Rc::downgrade(&panel_context);

                hidden_button.connect_clicked(move |_| {
                    if let Some(context) = weak.upgrade() {
                        show_hidden_page(&context);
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

    if panel.is_none() && host.settings().actions.primary.is_none() {
        attach_panel(&root);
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

    attach_toggle(&root, &host, &enabled);

    let panel_update = panel.clone();
    let context_update = panel_context;
    let enabled_update = Rc::clone(&enabled);

    host.start(move |host| {
        // The row buttons hold only weak references to the panel's context, so
        // this reading closure is the owner that keeps it alive while the
        // reading is on the bar.  A bar that goes away drops the context and
        // every weak reference with it.
        let _keep_alive = &context_update;

        update(&module, host, panel_update.clone(), &enabled_update);
    });

    Some(root)
}

/// The live half of the panel: the widgets, the reading that redraws them, and
/// a generation token so a slow answer cannot paint over a newer one.
struct WifiPanelContext {
    panel: Rc<RadioPanel>,
    host: WeakModuleHost,
    show_ssid: bool,
    /// The `network` module also lists its wired, mobile and tethered
    /// interfaces; the `wifi` module keeps the panel Wi-Fi-only.
    include_wired: bool,
    generation: Cell<u64>,
    /// The verb in flight, if any: a second click while a connect is in
    /// flight would race the first against the same profile.  The start time
    /// is the safety valve, so a program that never answers cannot leave the
    /// panel refusing every click.
    busy: Cell<Option<Instant>>,
    /// The listing in flight, so a newer refresh can cancel the older one.
    pending: RefCell<Option<command::CommandHandle>>,
    /// The verb in flight, so dropping the panel cancels it and a completed
    /// verb can release its own handle.  The token lets a late callback leave
    /// a newer verb's handle alone.
    action: RefCell<Option<(u64, command::CommandHandle)>>,
    next_action: Cell<u64>,
}

impl WifiPanelContext {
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

/// One row the panel draws: a Wi-Fi network, a saved profile, the active
/// connection, or a wired/mobile/tethered interface.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PanelNetwork {
    kind: NetworkKind,
    ssid: String,
    signal: i32,
    security: String,
    active: bool,
    /// The saved Wi-Fi profile that carries this name, if any.
    saved: Option<String>,
    /// Whether the scan listed it.  A saved profile out of range is still a
    /// row, but its signal and security are not known.
    seen: bool,
    /// The interface name for a wired, mobile or tethered row.
    interface: String,
    /// The kernel link speed, in Mbit/s, when one is known.
    speed: Option<u64>,
    /// The command that takes it down, when it is the active one.
    disconnect: Option<String>,
    /// The command that brings a non-Wi-Fi row up.
    connect: Option<String>,
    /// Whether the panel can manage this link: NetworkManager answered.
    manageable: bool,
}

impl PanelNetwork {
    fn secured(&self) -> bool {
        !nmcli::is_open(&self.security)
    }
}

fn panel_networks(snapshot: &WifiSnapshot, include_wired: bool) -> Vec<PanelNetwork> {
    let mut networks: Vec<PanelNetwork> = snapshot
        .networks
        .iter()
        .map(|network| PanelNetwork {
            kind: NetworkKind::Wifi,
            ssid: network.ssid.clone(),
            signal: network.signal,
            security: network.security.clone(),
            active: network.active,
            saved: snapshot
                .saved_for(&network.ssid)
                .map(|saved| saved.name.clone()),
            seen: true,
            interface: String::new(),
            speed: None,
            disconnect: None,
            connect: None,
            manageable: true,
        })
        .collect();

    // The interface is authoritative when the scan's ACTIVE flag is missing:
    // a profile that is up is still the one Disconnect must take down.  A scan
    // row that is already active is enough; a second active row for a renamed
    // profile would only split one connection across two lines.
    if let Some(device) = snapshot.device.as_ref().filter(|device| device.connected) {
        if let Some(network) = networks
            .iter_mut()
            .find(|network| network.ssid == device.connection)
        {
            network.active = true;
        } else if !device.connection.is_empty() && !networks.iter().any(|network| network.active) {
            networks.push(PanelNetwork {
                kind: NetworkKind::Wifi,
                ssid: device.connection.clone(),
                signal: 0,
                security: String::new(),
                active: true,
                saved: Some(device.connection.clone()),
                seen: false,
                interface: device.device.clone(),
                speed: None,
                disconnect: None,
                connect: None,
                manageable: true,
            });
        }
    }

    // Every saved profile gets a row even when it is out of range: bringing one
    // up and replacing a key are both useful without a signal.
    for saved in &snapshot.saved {
        if !networks.iter().any(|network| network.ssid == saved.name) {
            networks.push(PanelNetwork {
                kind: NetworkKind::Wifi,
                ssid: saved.name.clone(),
                signal: 0,
                security: String::new(),
                active: false,
                saved: Some(saved.name.clone()),
                seen: false,
                interface: String::new(),
                speed: None,
                disconnect: None,
                connect: None,
                manageable: true,
            });
        }
    }

    if include_wired {
        for interface in &snapshot.interfaces {
            let mode = snapshot.modes.get(&interface.device).map(String::as_str);
            let tethering = interface.tethering || mode == Some("ap");

            // The Wi-Fi interface is already represented by the scan and saved
            // rows.  Without nmcli there is no scan, so a row of its own keeps
            // the link visible (and points at the editor); a hotspot always
            // gets one.
            if interface.kind == "wifi" && !tethering {
                if !snapshot.nmcli {
                    networks.push(PanelNetwork {
                        kind: NetworkKind::Wifi,
                        ssid: interface.label().to_owned(),
                        signal: 0,
                        security: String::new(),
                        active: interface.connected,
                        saved: None,
                        seen: true,
                        interface: interface.device.clone(),
                        speed: interface.speed,
                        disconnect: None,
                        connect: None,
                        manageable: false,
                    });
                }

                continue;
            }

            let kind = if tethering {
                NetworkKind::Tethering
            } else {
                match interface.kind.as_str() {
                    "wwan" | "gsm" | "cdma" => NetworkKind::Mobile,
                    _ => NetworkKind::Wired,
                }
            };
            let connect = if interface.connected || !snapshot.nmcli {
                None
            } else if interface.connection.is_empty() {
                Some(nmcli::device_connect(&interface.device))
            } else {
                Some(nmcli::wifi_up(&interface.connection))
            };
            let disconnect = if interface.connected && snapshot.nmcli {
                Some(if interface.connection.is_empty() {
                    nmcli::wifi_disconnect_device(&interface.device)
                } else {
                    nmcli::wifi_down(&interface.connection)
                })
            } else {
                None
            };

            networks.push(PanelNetwork {
                kind,
                ssid: interface.label().to_owned(),
                signal: 0,
                security: String::new(),
                active: interface.connected,
                saved: None,
                seen: true,
                interface: interface.device.clone(),
                speed: interface.speed,
                disconnect,
                connect,
                manageable: snapshot.nmcli,
            });
        }
    }

    for network in &mut networks {
        if network.kind == NetworkKind::Wifi && network.active && network.manageable {
            network.disconnect = Some(disconnect_command(network, snapshot));
        }
    }

    networks.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then(b.seen.cmp(&a.seen))
            .then(b.signal.cmp(&a.signal))
            .then(a.ssid.cmp(&b.ssid))
    });

    networks
}

fn disconnect_command(network: &PanelNetwork, snapshot: &WifiSnapshot) -> String {
    if let Some(saved) = network.saved.as_deref() {
        return nmcli::wifi_down(saved);
    }

    if let Some(device) = snapshot.device.as_ref() {
        if !device.connection.is_empty() {
            return nmcli::wifi_down(&device.connection);
        }

        return nmcli::wifi_disconnect_device(&device.device);
    }

    nmcli::wifi_down(&network.ssid)
}

fn network_detail(network: &PanelNetwork) -> String {
    if network.kind != NetworkKind::Wifi {
        let mut parts = vec![if network.active {
            "Connected".to_owned()
        } else {
            "Not connected".to_owned()
        }];

        if network.kind == NetworkKind::Tethering {
            parts.push("Tethering".to_owned());
        } else if network.kind == NetworkKind::Mobile {
            parts.push("Mobile".to_owned());
        }

        if !network.interface.is_empty() && network.interface != network.ssid {
            parts.push(network.interface.clone());
        }

        if network.active {
            let speed = format_speed(network.speed);

            if !speed.is_empty() {
                parts.push(speed);
            }
        }

        return parts.join(" · ");
    }

    // A sysfs-only Wi-Fi row has no scan and no security string; it names the
    // link it can see and no more.
    if !network.manageable {
        let mut parts = vec![if network.active {
            "Connected".to_owned()
        } else {
            "Not connected".to_owned()
        }];

        if !network.interface.is_empty() && network.interface != network.ssid {
            parts.push(network.interface.clone());
        }

        return parts.join(" · ");
    }

    let mut parts = Vec::new();

    if network.active {
        parts.push("Connected".to_owned());
    } else if !network.seen {
        parts.push("Saved".to_owned());
    }

    if network.seen && network.signal > 0 {
        parts.push(format!("{}%", network.signal));
    }

    if network.secured() {
        parts.push(network.security.clone());
    } else if network.seen {
        parts.push("Open".to_owned());
    }

    if !network.seen && !network.active {
        parts.push("not in range".to_owned());
    }

    parts.join(" · ")
}

fn refresh_panel(context: Rc<WifiPanelContext>, reset_page: bool) {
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
    let command_line = panel_command();
    let handle = command::run_with_timeout(&command_line, PANEL_TIMEOUT, move |text| {
        // A newer listing owns the pending slot; a cancelled older one must
        // not take it and cancel the new command.
        if callback_context.generation.get() != token {
            return;
        }

        callback_context.pending.borrow_mut().take();

        let Some(text) = text else {
            panel.clear_list();
            panel.set_error("NetworkManager is not answering");
            panel.show_list();

            return;
        };
        let snapshot = snapshot(&text);
        let available =
            snapshot.known || (callback_context.include_wired && !snapshot.interfaces.is_empty());

        if !available {
            panel.clear_list();

            if callback_context.include_wired {
                panel.set_state(
                    "Network is unavailable",
                    "No interface and no nmcli answered",
                    "Retry",
                    true,
                );
            } else {
                panel.set_state(
                    "Wi-Fi is unavailable",
                    "nmcli is not installed or not answering",
                    "Retry",
                    true,
                );
            }

            panel.show_list();

            return;
        }

        let (status, detail, toggle) = if callback_context.include_wired {
            network_panel_copy(
                &network_reading(&snapshot),
                callback_context.show_ssid,
                snapshot.enabled,
            )
        } else {
            panel_copy(&snapshot.reading(), callback_context.show_ssid)
        };

        panel.set_state(&status, &detail, &toggle, false);
        fill_networks(&callback_context, &snapshot);

        if reset_page {
            panel.show_list();
        }
    });

    *context.pending.borrow_mut() = handle;
}

fn fill_networks(context: &Rc<WifiPanelContext>, snapshot: &WifiSnapshot) {
    let panel = &context.panel;

    panel.clear_list();

    let networks = panel_networks(snapshot, context.include_wired);

    if networks.is_empty() {
        panel.list.append(&radiopanel::notice(if snapshot.enabled {
            "No networks found. Press Rescan to look again."
        } else if context.include_wired {
            "No network connection. Wi-Fi is off."
        } else {
            "Wi-Fi is off. Turn it on to scan."
        }));

        return;
    }

    for network in networks {
        let active = network.active;
        let saved = network
            .saved
            .clone()
            .filter(|_| network.kind == NetworkKind::Wifi);
        let classes: &[&str] = if active {
            &["connected"]
        } else if saved.is_some() {
            &["saved"]
        } else {
            &[]
        };
        let detail = network_detail(&network);
        let row_label = format!("{}, {detail}", network.ssid);
        let icon = match network.kind {
            NetworkKind::Wifi => icons::wifi(network.signal),
            NetworkKind::Tethering | NetworkKind::Mobile => icons::WWAN,
            NetworkKind::Wired | NetworkKind::None => icons::ETHERNET,
        };
        let trailing = if network.kind == NetworkKind::Wifi {
            if !network.manageable {
                "Settings"
            } else if network.active {
                "Disconnect"
            } else {
                "Connect"
            }
        } else if network.active {
            if network.disconnect.is_some() {
                "Disconnect"
            } else {
                "Settings"
            }
        } else if network.connect.is_some() {
            "Connect"
        } else {
            "Settings"
        };
        let row = radiopanel::row(Some(icon), &network.ssid, &detail, Some(trailing), classes);

        row.update_property(&[gtk::accessible::Property::Label(&row_label)]);

        {
            let weak = Rc::downgrade(context);
            let network = network.clone();

            row.connect_clicked(move |_| {
                if let Some(context) = weak.upgrade() {
                    activate_network(&context, &network);
                }
            });
        }

        match saved {
            Some(saved) => {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 2);
                let forget = gtk::Button::with_label("✕");

                forget.set_tooltip_text(Some(&format!("Forget {saved}")));
                forget.add_css_class("flat");
                forget.add_css_class("balkr-radio-row-action");
                row.set_hexpand(true);

                {
                    let weak = Rc::downgrade(context);
                    let network = network.clone();
                    let saved = saved.clone();

                    forget.connect_clicked(move |_| {
                        if let Some(context) = weak.upgrade() {
                            show_forget_page(&context, &network, saved.clone());
                        }
                    });
                }

                let forget_label = format!("Forget {saved}");
                forget.update_property(&[gtk::accessible::Property::Label(&forget_label)]);

                line.append(&row);
                line.append(&forget);
                panel.list.append(&line);
            }
            None => panel.list.append(&row),
        }
    }
}

fn activate_network(context: &Rc<WifiPanelContext>, network: &PanelNetwork) {
    // Wired, mobile and tethered rows are one interface each: connect or
    // disconnect it, or send the reader to the desktop editor when this panel
    // has no NetworkManager to ask.
    if network.kind != NetworkKind::Wifi {
        if network.active {
            if let Some(command_line) = network.disconnect.clone() {
                disconnect(context, network.ssid.clone(), command_line);
            } else {
                actions::open_network();
            }
        } else if let Some(command_line) = network.connect.clone() {
            connect_interface(context, network, command_line);
        } else {
            actions::open_network();
        }

        return;
    }

    // A Wi-Fi interface read from sysfs, without NetworkManager, is a link to
    // show, not one this panel can manage.
    if !network.manageable {
        actions::open_network();

        return;
    }

    if network.active {
        if let Some(command_line) = network.disconnect.clone() {
            disconnect(context, network.ssid.clone(), command_line);
        }

        return;
    }

    // Enterprise needs an identity and a method, not one shared key.  A saved
    // profile can still be brought up; a new one is the desktop editor's job.
    if nmcli::is_enterprise(&network.security) {
        if network.saved.is_some() {
            show_password_page(context, network);
        } else {
            context.panel.set_error(&format!(
                "{} uses enterprise security; open Network Settings to connect.",
                network.ssid
            ));
        }

        return;
    }

    // A saved profile that is out of range has no security string to read; its
    // own page offers the stored settings and a replacement key.
    if network.saved.is_some() && !network.seen {
        show_password_page(context, network);

        return;
    }

    // Open and OWE networks need no key: nmcli connects to them by name.
    if !nmcli::needs_key(&network.security) {
        if let Some(saved) = network.saved.clone() {
            connect_saved(context, network, saved);
        } else {
            connect_open(context, network);
        }

        return;
    }

    // WEP uses a key property this panel does not write.  A saved profile still
    // has its stored settings to fall back on.
    if nmcli::is_wep(&network.security) && network.saved.is_none() {
        context.panel.set_error(&format!(
            "{} uses WEP; open Network Settings to connect.",
            network.ssid
        ));

        return;
    }

    show_password_page(context, network);
}

/// Run one bounded verb for the panel.  The handle is kept in the context
/// until the callback runs, so dropping the panel cancels the verb and a
/// program that waits on a prompt the panel never answers is killed by the
/// deadline.  The callback receives the context instead of capturing it, which
/// keeps the widget tree free of a strong cycle.
fn run_action<F>(
    context: &Rc<WifiPanelContext>,
    command_line: &str,
    input: Option<&str>,
    callback: F,
) where
    F: FnOnce(Rc<WifiPanelContext>, Option<String>, i32) + 'static,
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
                .action
                .borrow()
                .as_ref()
                .is_some_and(|(held, _)| *held == token);

            if owned {
                context.action.borrow_mut().take();
            }

            callback(context, output, status);
        },
    );

    if let Some(handle) = handle {
        *context.action.borrow_mut() = Some((token, handle));
    }
}

fn connect_interface(context: &Rc<WifiPanelContext>, network: &PanelNetwork, command_line: String) {
    if !context.begin() {
        return;
    }

    let label = network.ssid.clone();

    context.panel.set_message(&format!("Connecting {label}…"));

    run_action(
        context,
        &command_line,
        None,
        move |context, output, status| {
            context.end();

            if status == 0 {
                context.panel.set_message(&format!("Connected {label}"));
                context.panel.show_list();
                refresh_later(&context, true);
            } else {
                log_output(status, output.as_deref(), "connect", &label);
                context.panel.set_error(&format!(
                    "Could not connect {label}. Check the cable and the interface."
                ));
                refresh_later(&context, false);
            }
        },
    );
}

fn connect_open(context: &Rc<WifiPanelContext>, network: &PanelNetwork) {
    if !context.begin() {
        return;
    }

    let ssid = network.ssid.clone();
    let command_line = nmcli::wifi_connect_open(&ssid);

    context.panel.set_message(&format!("Connecting to {ssid}…"));

    run_action(
        context,
        &command_line,
        None,
        move |context, output, status| {
            context.end();

            if status == 0 {
                context.panel.set_message(&format!("Connected to {ssid}"));
                context.panel.show_list();
                refresh_later(&context, true);
            } else {
                log_output(status, output.as_deref(), "connect", &ssid);
                context.panel.set_error(&format!(
                    "Could not connect to {ssid}. It may be out of range."
                ));
                refresh_later(&context, false);
            }
        },
    );
}

fn connect_saved(context: &Rc<WifiPanelContext>, network: &PanelNetwork, saved: String) {
    if !context.begin() {
        return;
    }

    let ssid = network.ssid.clone();
    let network = network.clone();
    let command_line = nmcli::wifi_up(&saved);

    context.panel.set_message(&format!("Connecting to {ssid}…"));

    run_action(
        context,
        &command_line,
        None,
        move |context, output, status| {
            context.end();

            if status == 0 {
                context.panel.set_message(&format!("Connected to {ssid}"));
                context.panel.show_list();
                refresh_later(&context, true);
            } else {
                log_output(status, output.as_deref(), "connect", &ssid);

                if network.secured() {
                    // The saved key is wrong or the network is out of range.  The
                    // same page lets the reader check both: retry the stored
                    // settings, or type a new key.
                    show_password_page(&context, &network);
                    context.panel.set_error(&format!(
                    "Could not connect to {ssid}. Check that it is in range, or enter its password."
                ));
                } else {
                    context.panel.set_error(&format!(
                        "Could not connect to {ssid}. It may be out of range."
                    ));
                }

                refresh_later(&context, false);
            }
        },
    );
}

fn connect_secure(context: &Rc<WifiPanelContext>, network: &PanelNetwork, psk: &str) {
    if !context.begin() {
        return;
    }

    let profile = network
        .saved
        .clone()
        .unwrap_or_else(|| network.ssid.clone());
    let create = if network.saved.is_some() {
        None
    } else {
        match nmcli::key_management(&network.security) {
            Some(key_management) => Some((network.ssid.as_str(), key_management)),
            None => {
                context.end();
                context
                    .panel
                    .set_error("This network's security is not supported here.");

                return;
            }
        }
    };
    let script = nmcli::wifi_secure_connect_script(&profile, create);
    let input = format!("{psk}\n");
    let ssid = network.ssid.clone();

    context.panel.set_message(&format!("Connecting to {ssid}…"));

    run_action(
        context,
        &script,
        Some(&input),
        move |context, output, status| {
            context.end();

            if status == 0 {
                context.panel.set_message(&format!("Connected to {ssid}"));
                context.panel.show_list();
                refresh_later(&context, true);
            } else {
                log_output(status, output.as_deref(), "connect", &ssid);
                context.panel.set_error(&format!(
                    "Could not connect to {ssid}. Check the password and that it is in range."
                ));
                context.panel.show_page();
                refresh_later(&context, false);
            }
        },
    );
}

fn disconnect(context: &Rc<WifiPanelContext>, ssid: String, command_line: String) {
    if !context.begin() {
        return;
    }

    context
        .panel
        .set_message(&format!("Disconnecting from {ssid}…"));

    run_action(
        context,
        &command_line,
        None,
        move |context, output, status| {
            context.end();

            if status == 0 {
                context
                    .panel
                    .set_message(&format!("Disconnected from {ssid}"));
                context.panel.show_list();
                refresh_later(&context, true);
            } else {
                log_output(status, output.as_deref(), "disconnect", &ssid);
                context
                    .panel
                    .set_error(&format!("Could not disconnect from {ssid}"));
                refresh_later(&context, false);
            }
        },
    );
}

fn rescan(context: &Rc<WifiPanelContext>, button: &gtk::Button) {
    if !context.begin() {
        return;
    }

    button.set_sensitive(false);

    let weak_button = button.downgrade();
    let command_line = nmcli::wifi_list_rescan(None);

    context.panel.set_message("Scanning for networks…");

    run_action(context, &command_line, None, move |context, _, status| {
        context.end();

        if let Some(button) = weak_button.upgrade() {
            button.set_sensitive(true);
        }

        if status == 0 {
            context.panel.set_message("Scan complete");
        } else {
            context.panel.set_error("Could not scan for networks");
        }

        // Keep a password page or a confirmation on screen: a scan behind it
        // must not throw away what the reader has typed.
        refresh_panel(Rc::clone(&context), false);
    });
}

fn show_password_page(context: &Rc<WifiPanelContext>, network: &PanelNetwork) {
    let panel = Rc::clone(&context.panel);
    let saved = network.saved.clone();
    let enterprise = nmcli::is_enterprise(&network.security);
    let owe = nmcli::is_owe(&network.security);
    // A saved profile out of range has no security string to read; assume the
    // usual WPA so a replacement key can still be typed.
    let saved_only = network.saved.is_some() && network.security.trim().is_empty();
    let supports_key =
        !enterprise && !owe && (nmcli::key_management(&network.security).is_some() || saved_only);

    panel.clear_page();
    panel.clear_message();
    panel.page.append(&radiopanel::page_title(&format!(
        "Connect to {}",
        network.ssid
    )));

    let detail = if enterprise {
        "This network uses enterprise security. Use its saved settings, or configure it in Network Settings."
    } else if owe {
        "This network uses OWE; it needs no password."
    } else if !supports_key {
        if nmcli::is_wep(&network.security) {
            "This network uses WEP. Use its saved password, or configure it in Network Settings."
        } else {
            "This network's security cannot be set up here. Use its saved settings, or open Network Settings."
        }
    } else if saved.is_some() {
        "Saved network. Use its stored password, or enter a new one."
    } else if network.secured() {
        "Enter the network password."
    } else {
        "Enter the password to create this connection."
    };

    panel.page.append(&radiopanel::page_detail(detail));

    let entry = supports_key.then(|| {
        let entry = gtk::PasswordEntry::new();

        entry.set_placeholder_text(Some("Password"));
        entry.set_show_peek_icon(true);
        entry.set_hexpand(true);
        entry.update_property(&[gtk::accessible::Property::Label(&format!(
            "Password for {}",
            network.ssid
        ))]);
        panel.page.append(&entry);

        entry
    });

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

    buttons.append(&cancel);

    if let Some(saved) = saved {
        let use_saved = radiopanel::page_button(if enterprise {
            "Use saved settings"
        } else {
            "Use saved password"
        });

        {
            let weak = Rc::downgrade(context);
            let network = network.clone();

            use_saved.connect_clicked(move |_| {
                if let Some(context) = weak.upgrade() {
                    connect_saved(&context, &network, saved.clone());
                }
            });
        }

        buttons.append(&use_saved);
    }

    let focus = entry.clone();

    if let Some(entry) = entry {
        let submit = radiopanel::page_button(if network.saved.is_some() {
            "Save & Connect"
        } else {
            "Connect"
        });
        let action: Rc<dyn Fn()> = {
            let weak = Rc::downgrade(context);
            let weak_panel = Rc::downgrade(&panel);
            let network = network.clone();
            let weak_entry = entry.downgrade();
            let key_security = if network.security.trim().is_empty() {
                "WPA2".to_owned()
            } else {
                network.security.clone()
            };

            Rc::new(move || {
                let Some(context) = weak.upgrade() else {
                    return;
                };
                let Some(panel) = weak_panel.upgrade() else {
                    return;
                };
                let Some(entry) = weak_entry.upgrade() else {
                    return;
                };
                let psk = entry.text().to_string();

                if let Some(problem) = nmcli::password_problem(&psk, &key_security) {
                    panel.set_error(problem);
                    entry.select_region(0, -1);
                    entry.grab_focus();

                    return;
                }

                connect_secure(&context, &network, &psk);
            })
        };

        {
            let action = Rc::clone(&action);

            submit.connect_clicked(move |_| action());
        }

        {
            let action = Rc::clone(&action);

            entry.connect_activate(move |_| action());
        }

        buttons.append(&submit);
    }

    panel.page.append(&buttons);
    panel.show_page();

    if let Some(entry) = focus {
        entry.grab_focus();
    }
}

/// The page for a network whose name is not in the scan.  A hidden network is
/// still a profile with a name and a key, so the same bounded create/update
/// path as a visible one carries it.
fn show_hidden_page(context: &Rc<WifiPanelContext>) {
    let panel = Rc::clone(&context.panel);

    panel.clear_page();
    panel.clear_message();
    panel
        .page
        .append(&radiopanel::page_title("Connect to a hidden network"));
    panel.page.append(&radiopanel::page_detail(
        "Enter the network name, and its password if it has one.",
    ));

    let ssid = gtk::Entry::new();

    ssid.set_placeholder_text(Some("Network name"));
    ssid.set_hexpand(true);
    ssid.update_property(&[gtk::accessible::Property::Label("Hidden network name")]);
    panel.page.append(&ssid);

    let password = gtk::PasswordEntry::new();

    password.set_placeholder_text(Some("Password (leave empty if open)"));
    password.set_show_peek_icon(true);
    password.set_hexpand(true);
    password.update_property(&[gtk::accessible::Property::Label("Hidden network password")]);
    panel.page.append(&password);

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

    let connect = radiopanel::page_button("Connect");
    let action: Rc<dyn Fn()> = {
        let weak = Rc::downgrade(context);
        let weak_panel = Rc::downgrade(&panel);
        let weak_ssid = ssid.downgrade();
        let weak_password = password.downgrade();

        Rc::new(move || {
            let (Some(context), Some(panel), Some(ssid), Some(password)) = (
                weak.upgrade(),
                weak_panel.upgrade(),
                weak_ssid.upgrade(),
                weak_password.upgrade(),
            ) else {
                return;
            };
            let name = ssid.text().to_string();

            if name.trim().is_empty() {
                panel.set_error("Enter the network name.");
                ssid.grab_focus();

                return;
            }

            let psk = password.text().to_string();
            let (key_management, input) = if psk.is_empty() {
                (None, None)
            } else {
                if let Some(problem) = nmcli::password_problem(&psk, "WPA2") {
                    panel.set_error(problem);
                    password.select_region(0, -1);
                    password.grab_focus();

                    return;
                }

                (Some("wpa-psk"), Some(format!("{psk}\n")))
            };
            let script = nmcli::wifi_hidden_connect_script(&name, &name, key_management);
            let input = input.as_deref();

            if !context.begin() {
                return;
            }

            panel.set_message(&format!("Connecting to {name}…"));

            let display = name.clone();

            run_action(&context, &script, input, move |context, output, status| {
                context.end();

                if status == 0 {
                    context
                        .panel
                        .set_message(&format!("Connected to {display}"));
                    context.panel.show_list();
                    refresh_later(&context, true);
                } else {
                    log_output(status, output.as_deref(), "connect", &display);
                    context.panel.set_error(&format!(
                        "Could not connect to {display}. Check the name, the password and that it is in range."
                    ));
                    context.panel.show_page();
                    refresh_later(&context, false);
                }
            });
        })
    };

    {
        let action = Rc::clone(&action);

        connect.connect_clicked(move |_| action());
    }

    {
        let action = Rc::clone(&action);

        ssid.connect_activate(move |_| action());
    }

    {
        let action = Rc::clone(&action);

        password.connect_activate(move |_| action());
    }

    buttons.append(&cancel);
    buttons.append(&connect);
    panel.page.append(&buttons);
    panel.show_page();
    ssid.grab_focus();
}

fn show_forget_page(context: &Rc<WifiPanelContext>, network: &PanelNetwork, saved: String) {
    let panel = Rc::clone(&context.panel);

    panel.clear_page();
    panel.clear_message();
    panel.page.append(&radiopanel::page_title(&format!(
        "Forget {}?",
        network.ssid
    )));
    panel.page.append(&radiopanel::page_detail(&format!(
        "This removes the saved profile \"{saved}\" from NetworkManager."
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
        let network = network.clone();

        forget.connect_clicked(move |_| {
            let Some(context) = weak.upgrade() else {
                return;
            };

            if !context.begin() {
                return;
            }

            let ssid = network.ssid.clone();
            let command_line = nmcli::wifi_delete(&saved);

            context.panel.set_message(&format!("Forgetting {ssid}…"));

            run_action(
                &context,
                &command_line,
                None,
                move |context, output, status| {
                    context.end();

                    if status == 0 {
                        context.panel.set_message(&format!("Forgot {ssid}"));
                        context.panel.show_list();
                        refresh_later(&context, true);
                    } else {
                        log_output(status, output.as_deref(), "forget", &ssid);
                        context.panel.set_error(&format!("Could not forget {ssid}"));
                        context.panel.show_page();
                        refresh_later(&context, false);
                    }
                },
            );
        });
    }

    buttons.append(&cancel);
    buttons.append(&forget);
    panel.page.append(&buttons);
    panel.show_page();
}

fn refresh_later(context: &Rc<WifiPanelContext>, reset_page: bool) {
    let context = Rc::clone(context);

    gtk::glib::timeout_add_local_once(SETTLE, move || {
        refresh_panel(Rc::clone(&context), reset_page);

        if let Some(host) = context.host.upgrade() {
            host.refresh();
        }
    });
}

fn refresh_host(host: &WeakModuleHost) {
    let host = host.clone();

    gtk::glib::timeout_add_local_once(SETTLE, move || {
        if let Some(host) = host.upgrade() {
            host.refresh();
        }
    });
}

fn log_output(status: i32, output: Option<&str>, verb: &str, ssid: &str) {
    if let Some(output) = output.filter(|text| !text.trim().is_empty()) {
        eprintln!(
            "balkr: wifi: could not {verb} {ssid} (status {status}): {}",
            output.trim()
        );
    }
}

/// The primary click without a panel: the desktop's network editor, as before.
fn attach_panel(root: &gtk::Box) {
    let gesture = gtk::GestureClick::new();

    gesture.set_button(gtk::gdk::BUTTON_PRIMARY);
    gesture.connect_pressed(|_, _, _, _| {
        actions::open_network();
    });
    root.add_controller(gesture);
    root.set_cursor_from_name(Some("pointer"));
}

/// A right click is the radio's power switch, even when the panel is open.
fn attach_toggle(root: &gtk::Box, host: &ModuleHost, enabled: &Rc<Cell<bool>>) {
    if host.settings().actions.secondary.is_some() {
        return;
    }

    let gesture = gtk::GestureClick::new();
    let enabled = Rc::clone(enabled);
    let refresh = host.downgrade();

    gesture.set_button(gtk::gdk::BUTTON_SECONDARY);
    gesture.connect_pressed(move |_, _, _, _| {
        command::spawn(if enabled.get() {
            "nmcli radio wifi off"
        } else {
            "nmcli radio wifi on"
        });
        refresh_host(&refresh);
    });
    root.add_controller(gesture);
    root.set_cursor_from_name(Some("pointer"));
}

/// The panel's two lines and power label for one reading.  The SSID is shown
/// only when the configuration already allows it; opening a panel is not a
/// reason to publish the network name on a screen someone else can see.
pub fn panel_copy(reading: &WifiReading, show_ssid: bool) -> (String, String, String) {
    if !reading.known {
        return (
            "Wi-Fi is unavailable".to_owned(),
            "nmcli is not installed or not answering".to_owned(),
            "Retry".to_owned(),
        );
    }

    if !reading.enabled {
        return (
            "Wi-Fi is off".to_owned(),
            "The radio is off".to_owned(),
            "Turn Wi-Fi on".to_owned(),
        );
    }

    if let Some(ssid) = reading.ssid.as_deref() {
        let detail = if show_ssid {
            format!("{ssid} · {}% signal", reading.signal)
        } else {
            format!("{}% signal", reading.signal)
        };

        return ("Connected".to_owned(), detail, "Turn Wi-Fi off".to_owned());
    }

    (
        "Wi-Fi is on".to_owned(),
        "No network selected".to_owned(),
        "Turn Wi-Fi off".to_owned(),
    )
}

/// The `network` module's reading: one link, chosen by the default route, with
/// the wired, mobile and tethered kinds the Wi-Fi reading does not cover.  The
/// power switch stays the Wi-Fi radio.
fn present_network(
    module: &ModuleSpec,
    host: &ModuleHost,
    snapshot: &WifiSnapshot,
    enabled: &Rc<Cell<bool>>,
    panel: Option<&RadioPanel>,
    actions: &crate::barmodule::ModuleActions,
    panel_available: bool,
) {
    let reading = network_reading(snapshot);
    let show_name = module.boolean("show-ssid?").unwrap_or(false)
        || module.boolean("show-name?").unwrap_or(false);

    enabled.set(snapshot.enabled);

    if let Some(panel) = panel {
        let (status, detail, toggle) = network_panel_copy(&reading, show_name, snapshot.enabled);

        panel.set_state(&status, &detail, &toggle, false);
    }

    if !reading.known && panel.is_none() {
        host.set_visible(false);

        return;
    }

    host.set_visible(true);
    host.remove_class("off");
    host.remove_class("connected");

    if reading.connected {
        host.add_class("connected");
    } else {
        host.add_class("off");
    }

    let signal = reading.signal.to_string();
    let speed = format_speed(reading.speed);
    let values = [
        ("kind", reading.kind.as_str()),
        ("state", reading.state.as_str()),
        ("interface", reading.interface.as_str()),
        ("connection", reading.connection.as_str()),
        ("ssid", reading.ssid.as_deref().unwrap_or("")),
        ("signal", signal.as_str()),
        ("speed", speed.as_str()),
    ];
    let icon = module.text("icon").unwrap_or_else(|| match reading.kind {
        NetworkKind::Wifi => icons::wifi(reading.signal).to_owned(),
        NetworkKind::Tethering | NetworkKind::Mobile => icons::WWAN.to_owned(),
        NetworkKind::Wired | NetworkKind::None => icons::ETHERNET.to_owned(),
    });
    let format = if reading.known {
        module.text("format").unwrap_or_else(|| "{icon}".to_owned())
    } else {
        module
            .text("unavailable-format")
            .unwrap_or_else(|| "no network".to_owned())
    };
    let hint = nmcli::wifi_click_hint(
        panel_available,
        actions.primary.is_some(),
        actions.secondary.is_some(),
    );
    let mut default_tooltip = network_tooltip(&reading, show_name);

    if let Some(hint) = hint {
        default_tooltip = format!("{default_tooltip}\n{hint}");
    }

    let tooltip = host
        .settings()
        .tooltip
        .as_deref()
        .unwrap_or(default_tooltip.as_str());

    host.present_with(&format, &icon, Some(tooltip), &values);
}

fn update(
    module: &ModuleSpec,
    host: &ModuleHost,
    panel: Option<Rc<RadioPanel>>,
    enabled: &Rc<Cell<bool>>,
) {
    let callback_host = host.clone();
    let module = module.clone();
    let enabled = Rc::clone(enabled);
    let panel = panel.clone();
    let actions = callback_host.settings().actions.clone();
    let panel_available = panel.is_some();
    let network = module.kind == "network";
    let command = if network {
        network_command()
    } else {
        COMMAND.to_owned()
    };

    host.run_command(&command, move |text| {
        let Some(text) = text else {
            if let Some(panel) = panel.as_deref() {
                panel.set_state("NetworkManager is not answering", "", "Retry", true);
            }

            return;
        };
        let snapshot = snapshot(&text);

        if network {
            present_network(
                &module,
                &callback_host,
                &snapshot,
                &enabled,
                panel.as_deref(),
                &actions,
                panel_available,
            );

            return;
        }

        let reading = snapshot.reading();

        if !reading.known {
            // A missing reader is quiet unless there is a panel to explain
            // it.  With a panel, the reading stays visible so its Retry
            // button can actually be reached; without one it hides.
            if panel.is_none() {
                callback_host.set_visible(false);

                return;
            }

            callback_host.set_visible(true);
            callback_host.add_class("off");
            callback_host.present_with(
                module
                    .text("unavailable-format")
                    .as_deref()
                    .unwrap_or("no Wi-Fi"),
                icons::WIFI_OFF,
                Some("Wi-Fi is unavailable"),
                &[],
            );

            if let Some(panel) = panel.as_deref() {
                panel.set_state(
                    "Wi-Fi is unavailable",
                    "nmcli is not installed or not answering",
                    "Retry",
                    true,
                );
            }

            return;
        }

        callback_host.set_visible(true);
        enabled.set(reading.enabled);

        if let Some(panel) = panel.as_deref() {
            let (status, detail, toggle) =
                panel_copy(&reading, module.boolean("show-ssid?").unwrap_or(false));

            panel.set_state(&status, &detail, &toggle, false);
        }

        callback_host.remove_class("off");
        callback_host.remove_class("connected");

        let state = if !reading.enabled {
            "off"
        } else if reading.ssid.is_some() {
            "connected"
        } else {
            "disconnected"
        };
        let signal = reading.signal.to_string();
        let ssid = reading.ssid.as_deref().unwrap_or("");
        let values = [
            ("ssid", ssid),
            ("signal", signal.as_str()),
            ("state", state),
        ];
        let tooltip = callback_host.settings().tooltip.as_deref();
        let hint = nmcli::wifi_click_hint(
            panel_available,
            actions.primary.is_some(),
            actions.secondary.is_some(),
        );
        let with_hint = |base: &str| match hint {
            Some(hint) => format!("{base}\n{hint}"),
            None => base.to_owned(),
        };

        if !reading.enabled {
            let default_tooltip = with_hint("Wi-Fi is off");

            callback_host.add_class("off");
            callback_host.present_with(
                module.text("disabled-format").as_deref().unwrap_or("off"),
                module
                    .text("disabled-icon")
                    .as_deref()
                    .unwrap_or(icons::WIFI_OFF),
                tooltip.or(Some(default_tooltip.as_str())),
                &values,
            );
        } else if reading.ssid.is_none() {
            let default_tooltip = with_hint("Not connected");

            callback_host.present_with(
                module
                    .text("disconnected-format")
                    .as_deref()
                    .unwrap_or("no network"),
                module
                    .text("disconnected-icon")
                    .as_deref()
                    .unwrap_or(icons::WIFI_OFF),
                tooltip.or(Some(default_tooltip.as_str())),
                &values,
            );
        } else {
            let show_ssid = module.boolean("show-ssid?").unwrap_or(false);
            let format = module
                .text("format")
                .unwrap_or_else(|| nmcli::wifi_format(show_ssid).to_owned());
            let default_tooltip = with_hint(nmcli::wifi_tooltip(show_ssid));

            callback_host.add_class("connected");
            callback_host.present_with(
                &format,
                callback_host
                    .settings()
                    .icon
                    .as_deref()
                    .unwrap_or_else(|| icons::wifi(reading.signal)),
                tooltip.or(Some(default_tooltip.as_str())),
                &values,
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connected_panel_names_the_signal() {
        let reading = parse("radio:enabled\nyes:Cafe\\:Guest:72\n");
        let (status, detail, toggle) = panel_copy(&reading, true);

        assert_eq!(status, "Connected");
        assert_eq!(detail, "Cafe:Guest · 72% signal");
        assert_eq!(toggle, "Turn Wi-Fi off");

        let (_, private_detail, _) = panel_copy(&reading, false);

        assert_eq!(private_detail, "72% signal");
    }

    #[test]
    fn an_off_panel_offers_to_turn_the_radio_on() {
        let reading = parse("radio:disabled\n");
        let (status, detail, toggle) = panel_copy(&reading, false);

        assert_eq!(status, "Wi-Fi is off");
        assert_eq!(detail, "The radio is off");
        assert_eq!(toggle, "Turn Wi-Fi on");
    }

    #[test]
    fn a_missing_nmcli_is_not_a_switched_off_radio() {
        let reading = parse("##unavailable\n");

        assert!(!reading.known);
        let (status, detail, toggle) = panel_copy(&reading, false);

        assert_eq!(status, "Wi-Fi is unavailable");
        assert_eq!(detail, "nmcli is not installed or not answering");
        assert_eq!(toggle, "Retry");
    }

    #[test]
    fn a_powered_radio_with_no_network_says_so() {
        let reading = parse("radio:enabled\n");
        let (status, detail, toggle) = panel_copy(&reading, false);

        assert_eq!(status, "Wi-Fi is on");
        assert_eq!(detail, "No network selected");
        assert_eq!(toggle, "Turn Wi-Fi off");
    }

    #[test]
    fn the_panel_reads_the_scan_the_saved_profiles_and_the_interface() {
        let text = "radio:enabled\n\
                    yes:Home:82:WPA2 WPA3\n\
                    no:Cafe:65:WPA2\n\
                    no:Office:30:\n\
                    \n##saved\n\
                    Home:802-11-wireless:wlp1s0\n\
                    A57 van Josep:802-11-wireless:\n\
                    Wired:802-3-ethernet:eth0\n\
                    \n##devices\n\
                    wlp1s0:wifi:connected:Home\n\
                    p2p-dev-wlp1s0:wifi-p2p:disconnected:\n";

        let snapshot = snapshot(text);

        assert!(snapshot.known);
        assert!(snapshot.enabled);
        assert_eq!(snapshot.networks.len(), 3);
        assert_eq!(snapshot.saved.len(), 2);
        assert_eq!(
            snapshot.device,
            Some(nmcli::WifiDevice {
                device: "wlp1s0".to_owned(),
                connection: "Home".to_owned(),
                connected: true,
            })
        );
        assert_eq!(snapshot.reading().ssid.as_deref(), Some("Home"));
        assert_eq!(
            snapshot.saved_for("Home").map(|saved| saved.name.as_str()),
            Some("Home")
        );
        assert!(snapshot.saved_for("Office").is_none());
    }

    #[test]
    fn an_interface_connection_is_the_active_row_when_the_scan_is_silent() {
        let snapshot = snapshot(
            "radio:enabled\n\
             no:Home:82:WPA2\n\
             \n##saved\n\
             Home:802-11-wireless:wlp1s0\n\
             \n##devices\n\
             wlp1s0:wifi:connected:Home\n",
        );

        assert_eq!(snapshot.reading().ssid.as_deref(), Some("Home"));

        let rows = panel_networks(&snapshot, false);
        let home = rows.iter().find(|row| row.ssid == "Home").expect("Home");

        assert!(home.active);
        assert_eq!(home.saved.as_deref(), Some("Home"));
        assert!(home.disconnect.is_some());
    }

    #[test]
    fn a_saved_profile_out_of_range_is_still_a_row() {
        let snapshot = snapshot(
            "radio:enabled\n\
             no:Cafe:65:WPA2\n\
             \n##saved\n\
             Cafe:802-11-wireless:wlp1s0\n\
             Far:802-11-wireless:\n",
        );

        let rows = panel_networks(&snapshot, false);

        assert_eq!(rows.len(), 2);
        let far = rows.iter().find(|row| row.ssid == "Far").expect("Far");

        assert!(!far.seen);
        assert_eq!(far.saved.as_deref(), Some("Far"));
        assert_eq!(network_detail(far), "Saved · not in range");
    }

    #[test]
    fn rows_put_the_active_network_first_then_the_scan_by_signal() {
        let snapshot = snapshot(
            "radio:enabled\n\
             no:Weak:20:WPA2\n\
             yes:Active:50:WPA2\n\
             no:Strong:90:WPA2\n\
             \n##saved\n\
             Saved:802-11-wireless:\n",
        );

        let rows = panel_networks(&snapshot, false);
        let order: Vec<&str> = rows.iter().map(|row| row.ssid.as_str()).collect();

        assert_eq!(order, ["Active", "Strong", "Weak", "Saved"]);
    }

    #[test]
    fn one_network_keeps_its_saved_profile_for_the_forget_button() {
        let snapshot = snapshot(
            "radio:enabled\n\
             no:Home:82:WPA2\n\
             \n##saved\n\
             Home:802-11-wireless:wlp1s0\n",
        );

        let rows = panel_networks(&snapshot, false);

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].saved.as_deref(), Some("Home"));
        assert_eq!(network_detail(&rows[0]), "82% · WPA2");
    }

    #[test]
    fn a_disconnected_saved_profile_takes_its_own_name_down() {
        let snapshot = snapshot(
            "radio:enabled\n\
             yes:Home:82:WPA2\n\
             \n##saved\n\
             Home:802-11-wireless:wlp1s0\n\
             \n##devices\n\
             wlp1s0:wifi:connected:Home\n",
        );

        let rows = panel_networks(&snapshot, false);
        let home = rows.iter().find(|row| row.ssid == "Home").expect("Home");

        assert_eq!(
            home.disconnect.as_deref(),
            Some("LC_MESSAGES=C nmcli --wait 20 connection down id Home")
        );
    }

    #[test]
    fn the_panel_detail_marks_a_secured_network_and_an_open_one() {
        let secured = PanelNetwork {
            kind: NetworkKind::Wifi,
            ssid: "Cafe".to_owned(),
            signal: 72,
            security: "WPA2 WPA3".to_owned(),
            active: false,
            saved: None,
            seen: true,
            interface: String::new(),
            speed: None,
            disconnect: None,
            connect: None,
            manageable: true,
        };
        let open = PanelNetwork {
            kind: NetworkKind::Wifi,
            ssid: "Guest".to_owned(),
            signal: 40,
            security: String::new(),
            active: false,
            saved: None,
            seen: true,
            interface: String::new(),
            speed: None,
            disconnect: None,
            connect: None,
            manageable: true,
        };
        let owe = PanelNetwork {
            kind: NetworkKind::Wifi,
            ssid: "Library".to_owned(),
            signal: 55,
            security: "OWE".to_owned(),
            active: false,
            saved: None,
            seen: true,
            interface: String::new(),
            speed: None,
            disconnect: None,
            connect: None,
            manageable: true,
        };
        let enterprise = PanelNetwork {
            kind: NetworkKind::Wifi,
            ssid: "eduroam".to_owned(),
            signal: 61,
            security: "WPA2 802.1X".to_owned(),
            active: false,
            saved: None,
            seen: true,
            interface: String::new(),
            speed: None,
            disconnect: None,
            connect: None,
            manageable: true,
        };

        assert_eq!(network_detail(&secured), "72% · WPA2 WPA3");
        assert_eq!(network_detail(&open), "40% · Open");
        assert_eq!(network_detail(&owe), "55% · OWE");
        assert_eq!(network_detail(&enterprise), "61% · WPA2 802.1X");
        assert!(secured.secured());
        assert!(!open.secured());
        // OWE and enterprise are encrypted (so they are not "open"), but
        // neither takes a single inline key.
        assert!(owe.secured());
        assert!(enterprise.secured());
        assert!(!nmcli::needs_key(&owe.security));
        assert!(!nmcli::needs_key(&enterprise.security));
        assert!(nmcli::is_enterprise(&enterprise.security));
    }

    #[test]
    fn a_network_snapshot_reads_interfaces_modes_and_sysfs() {
        let text = "radio:enabled\n\
                    yes:Home:82:WPA2\n\
                    \n##devices\n\
                    enp0s31f6:ethernet:connected:Wired connection 1\n\
                    wlp1s0:wifi:connected:Home\n\
                    \n##sys\n\
                    iface:enp0s31f6:ethernet:up:1:1000\n\
                    iface:wlp1s0:wifi:up:1:0\n\
                    \n##modes\n\
                    mode:wlp1s0:infrastructure\n";

        let snapshot = snapshot(text);

        assert!(snapshot.nmcli);
        assert_eq!(snapshot.interfaces.len(), 2);
        assert_eq!(snapshot.sys.len(), 2);
        assert_eq!(
            snapshot.modes.get("wlp1s0").map(String::as_str),
            Some("infrastructure")
        );
        assert_eq!(snapshot.interfaces[0].speed, Some(1000));
    }

    #[test]
    fn the_network_reading_follows_the_default_route() {
        let text = "radio:enabled\n\
                    yes:Home:82:WPA2\n\
                    \n##devices\n\
                    enp0s31f6:ethernet:connected:Wired connection 1\n\
                    wlp1s0:wifi:connected:Home\n\
                    \n##sys\n\
                    iface:enp0s31f6:ethernet:up:1:1000\n\
                    iface:wlp1s0:wifi:up:1:0\n";
        let snapshot = snapshot(text);

        let wired = network_reading_with(&snapshot, Some("enp0s31f6"));

        assert_eq!(wired.kind, NetworkKind::Wired);
        assert!(wired.connected);
        assert_eq!(wired.connection, "Wired connection 1");
        assert_eq!(wired.speed, Some(1000));
        assert_eq!(
            network_tooltip(&wired, false),
            "Wired · connected · enp0s31f6 · 1 Gbit/s"
        );

        let wifi = network_reading_with(&snapshot, Some("wlp1s0"));

        assert_eq!(wifi.kind, NetworkKind::Wifi);
        assert_eq!(wifi.ssid.as_deref(), Some("Home"));
        assert_eq!(wifi.signal, 82);
        assert_eq!(
            network_tooltip(&wifi, false),
            "Wi-Fi · connected · wlp1s0 · 82%"
        );
        assert_eq!(
            network_tooltip(&wifi, true),
            "Wi-Fi · connected · wlp1s0 · Home · 82%"
        );

        // With no default route, a connected wired link is the primary; a
        // wireless one is the fallback.
        assert_eq!(
            network_reading_with(&snapshot, None).kind,
            NetworkKind::Wired
        );
    }

    #[test]
    fn a_usb_or_ap_link_is_tethering() {
        let text = "##devices\n\
                    usb0:ethernet:connected:Phone\n\
                    wlp1s0:wifi:connected:MyHotspot\n\
                    \n##modes\n\
                    mode:wlp1s0:ap\n";
        let snapshot = snapshot(text);

        let usb = network_reading_with(&snapshot, Some("usb0"));

        assert_eq!(usb.kind, NetworkKind::Tethering);
        assert!(usb.connected);

        let hotspot = network_reading_with(&snapshot, Some("wlp1s0"));

        assert_eq!(hotspot.kind, NetworkKind::Tethering);
        assert_eq!(hotspot.connection, "MyHotspot");
    }

    #[test]
    fn sysfs_alone_gives_a_network_reading_without_nmcli() {
        let text = "##sys\n\
                        iface:enp0s31f6:ethernet:up:1:1000\n\
                        iface:usb0:tethering:up:1:480\n\
                        iface:wlp1s0:wifi:up:1:\n";
        let snapshot = snapshot(text);

        assert!(!snapshot.nmcli);
        assert_eq!(snapshot.interfaces.len(), 3);

        let wired = network_reading_with(&snapshot, Some("enp0s31f6"));

        assert!(wired.known);
        assert_eq!(wired.kind, NetworkKind::Wired);
        assert!(wired.connected);
        assert_eq!(wired.speed, Some(1000));

        let tethered = network_reading_with(&snapshot, Some("usb0"));

        assert_eq!(tethered.kind, NetworkKind::Tethering);
        assert!(tethered.connected);

        let rows = panel_networks(&snapshot, true);
        let row = rows.iter().find(|row| row.ssid == "usb0").expect("usb row");

        assert_eq!(row.kind, NetworkKind::Tethering);
        // Without NetworkManager there is nothing to connect or disconnect.
        assert!(row.connect.is_none());
        assert!(row.disconnect.is_none());

        // A Wi-Fi link read from sysfs still has a row; it points at the
        // settings editor rather than pretending it can manage the radio.
        let wifi = rows
            .iter()
            .find(|row| row.ssid == "wlp1s0" && row.kind == NetworkKind::Wifi)
            .expect("wifi row");

        assert!(!wifi.manageable);
        assert!(wifi.connect.is_none());
        assert!(wifi.disconnect.is_none());
        assert_eq!(network_detail(wifi), "Connected");
    }

    #[test]
    fn panel_rows_include_wired_only_when_asked() {
        let text = "##devices\n\
                    enp0s31f6:ethernet:disconnected:\n\
                    wlp1s0:wifi:disconnected:\n";
        let snapshot = snapshot(text);

        assert!(panel_networks(&snapshot, false).is_empty());

        let all = panel_networks(&snapshot, true);
        let wired = all
            .iter()
            .find(|row| row.ssid == "enp0s31f6")
            .expect("wired row");

        assert_eq!(wired.kind, NetworkKind::Wired);
        assert_eq!(
            wired.connect.as_deref(),
            Some("LC_MESSAGES=C nmcli --wait 20 device connect enp0s31f6")
        );
        assert_eq!(network_detail(wired), "Not connected");
    }

    #[test]
    fn the_network_panel_header_names_the_link() {
        let text = "##devices\n\
                    enp0s31f6:ethernet:connected:Wired connection 1\n\
                    \n##sys\n\
                    iface:enp0s31f6:ethernet:up:1:1000\n";
        let snapshot = snapshot(text);
        let reading = network_reading_with(&snapshot, Some("enp0s31f6"));
        let (status, detail, toggle) = network_panel_copy(&reading, false, true);

        assert_eq!(status, "Connected");
        assert_eq!(detail, "Wired · enp0s31f6 · 1 Gbit/s");
        assert_eq!(toggle, "Turn Wi-Fi off");

        let off = network_panel_copy(
            &NetworkReading {
                known: true,
                ..NetworkReading::default()
            },
            false,
            false,
        );

        assert_eq!(off.0, "No network connection");
        assert_eq!(off.1, "");
        assert_eq!(off.2, "Turn Wi-Fi on");
    }

    #[test]
    fn speeds_are_formatted_for_the_bar() {
        assert_eq!(format_speed(Some(1000)), "1 Gbit/s");
        assert_eq!(format_speed(Some(2500)), "2.5 Gbit/s");
        assert_eq!(format_speed(Some(100)), "100 Mbit/s");
        assert_eq!(format_speed(Some(0)), "");
        assert_eq!(format_speed(None), "");
    }
}
