// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The pieces of `nmcli`'s output and input a panel needs, ported from
//! `util/nmcli.c`.

use crate::command;

/// One line of `nmcli -t` output, split on `:` while honouring the backslash
/// escapes nmcli uses for a `:` or `\\` inside a field.
pub fn split_terse(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut characters = line.chars();

    while let Some(character) = characters.next() {
        if character == '\\' {
            if let Some(escaped) = characters.next() {
                current.push(escaped);
                continue;
            }

            // A trailing backslash has nothing to escape, so it is data.
            current.push('\\');
            continue;
        }

        if character == ':' {
            fields.push(current);
            current = String::new();
            continue;
        }

        current.push(character);
    }

    fields.push(current);
    fields
}

/// The names of the Wi-Fi profiles in `nmcli -t -f NAME,TYPE connection show`
/// output, in the order nmcli listed them.
pub fn wifi_profile_names(terse_output: &str) -> Vec<String> {
    let mut names = Vec::new();

    for line in terse_output.lines() {
        let fields = split_terse(line);

        if fields.len() < 2 {
            continue;
        }

        let name = &fields[0];
        let kind = &fields[1];

        if !name.is_empty() && kind == "802-11-wireless" {
            names.push(name.clone());
        }
    }

    names
}

/// One network in `nmcli -t -f ACTIVE,SSID,SIGNAL,SECURITY dev wifi` output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub signal: i32,
    /// The SECURITY field: `WPA2 WPA3`, `WEP`, or empty for an open network.
    pub security: String,
    pub active: bool,
}

impl WifiNetwork {
    /// True when the network asks for a key.  `nmcli` writes `--` for an open
    /// network and nothing at all when the field is not in the listing.
    pub fn secured(&self) -> bool {
        !is_open(&self.security)
    }
}

/// One saved Wi-Fi profile from `nmcli -t -f NAME,TYPE,DEVICE connection show`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiSaved {
    /// The profile name, which is what `nmcli connection up` takes.
    pub name: String,
    /// The interface it is bound to, or empty for any.
    pub device: String,
}

/// The Wi-Fi interface's own line from `nmcli -t -f
/// DEVICE,TYPE,STATE,CONNECTION dev status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiDevice {
    pub device: String,
    /// The profile carrying the device's traffic, or empty when it is idle.
    pub connection: String,
    pub connected: bool,
}

/// True when the SECURITY field names no key.
pub fn is_open(security: &str) -> bool {
    let security = security.trim();

    security.is_empty() || security == "--" || security.eq_ignore_ascii_case("none")
}

/// True for an Enhanced Open (OWE) network: encrypted, but with no password to
/// type.  `nmcli` connects to one by name, so the panel does too.
pub fn is_owe(security: &str) -> bool {
    security.to_ascii_uppercase().contains("OWE")
}

/// True for a WEP network.  WEP is legacy enough that the panel sends the
/// reader to the desktop's editor instead of writing a key that only half the
/// machines accept.
pub fn is_wep(security: &str) -> bool {
    security.to_ascii_uppercase().contains("WEP")
}

/// True for an enterprise network (802.1X/EAP): it asks for an identity and a
/// method, not one shared password, so the panel cannot finish it inline.
pub fn is_enterprise(security: &str) -> bool {
    let security = security.to_ascii_uppercase();

    security.contains("802.1X")
        || security.contains("EAP")
        || security.contains("ENTERPRISE")
        || security.contains("SUITE-B-192")
}

/// True when the network needs a credential.  Open and OWE networks do not;
/// enterprise networks do, but not a single passphrase.  WEP and WPA do.
pub fn needs_key(security: &str) -> bool {
    !is_open(security) && !is_owe(security) && !is_enterprise(security)
}

/// The key-management setting a WPA network needs, or `None` when this build
/// will not set a key inline.
///
/// WPA3-only networks use `sae`; WPA, WPA2 and the WPA3 transition mode share
/// `wpa-psk`.  Open, OWE and enterprise networks have no single key, and WEP
/// uses a different property the panel does not write.
pub fn key_management(security: &str) -> Option<&'static str> {
    if is_open(security) || is_owe(security) || is_enterprise(security) || is_wep(security) {
        return None;
    }

    let security = security.to_ascii_uppercase();

    if security.contains("WPA3") && !security.contains("WPA2") && !security.contains("WPA1") {
        Some("sae")
    } else if security.contains("WPA") {
        Some("wpa-psk")
    } else {
        None
    }
}

/// Why `psk` cannot be written as the key for `security`, or `None` when it
/// can.  A WPA passphrase is 8 to 63 characters (or a 64-digit hex key); the
/// editor verifies it, and a short one would leave it asking a question the
/// panel never answers.  The message is meant for the panel's error line.
pub fn password_problem(psk: &str, security: &str) -> Option<&'static str> {
    if psk.is_empty() {
        return Some("Enter a password first.");
    }

    if key_update_script(psk).is_none() {
        return Some("The password has characters this program cannot save.");
    }

    if key_management(security).is_some() {
        let length = psk.chars().count();
        let hex = length == 64 && psk.chars().all(|character| character.is_ascii_hexdigit());

        if !(8..=63).contains(&length) && !hex {
            return Some("A WPA password must be 8 to 63 characters.");
        }
    }

    None
}

/// One scan line, or `None` for a line that is not a network.  An empty SSID
/// is a hidden access point: it has no name to connect by, so it is left out
/// rather than drawn as an empty row.
pub fn wifi_network(line: &str) -> Option<WifiNetwork> {
    let fields = split_terse(line);

    if fields.len() < 3 {
        return None;
    }

    let ssid = fields[1].clone();

    if ssid.is_empty() {
        return None;
    }

    let signal = fields[2].trim().parse::<i32>().ok()?.clamp(0, 100);
    let security = fields
        .get(3)
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    let active = matches!(fields[0].trim(), "yes" | "*");

    Some(WifiNetwork {
        ssid,
        signal,
        security,
        active,
    })
}

/// Collapse the access points that share a name into the strongest reading.
///
/// One SSID is often carried by several radios; the bar's panel wants one row
/// per network, marked active when any of them is in use, carrying the
/// strongest signal, and secured when any of them asks for a key.
pub fn collapse_networks(networks: Vec<WifiNetwork>) -> Vec<WifiNetwork> {
    let mut collapsed: Vec<WifiNetwork> = Vec::new();

    for network in networks {
        match collapsed
            .iter_mut()
            .find(|known| known.ssid == network.ssid)
        {
            Some(known) => {
                known.signal = known.signal.max(network.signal);
                known.active |= network.active;

                if is_open(&known.security) && !is_open(&network.security) {
                    known.security = network.security;
                }
            }
            None => collapsed.push(network),
        }
    }

    collapsed
}

/// Every network in a scan listing, one row per SSID.
pub fn wifi_networks(text: &str) -> Vec<WifiNetwork> {
    collapse_networks(text.lines().filter_map(wifi_network).collect())
}

/// One saved profile line, or `None` for a connection that is not Wi-Fi.
pub fn wifi_saved(line: &str) -> Option<WifiSaved> {
    let fields = split_terse(line);

    if fields.len() < 2 || fields[1] != "802-11-wireless" {
        return None;
    }

    let name = fields[0].clone();

    if name.is_empty() {
        return None;
    }

    Some(WifiSaved {
        name,
        device: fields.get(2).cloned().unwrap_or_default(),
    })
}

/// One interface line, or `None` for a device that is not a Wi-Fi radio.
pub fn wifi_device(line: &str) -> Option<WifiDevice> {
    let fields = split_terse(line);

    if fields.len() < 3 || fields[1] != "wifi" {
        return None;
    }

    let device = fields[0].clone();

    if device.is_empty() {
        return None;
    }

    Some(WifiDevice {
        device,
        connection: fields.get(3).cloned().unwrap_or_default(),
        connected: fields[2].starts_with("connected"),
    })
}

/// One interface in `nmcli -t -f DEVICE,TYPE,STATE,CONNECTION dev status`.
///
/// The network reading covers the interfaces a bar cares about: wired,
/// wireless, mobile and the USB/Bluetooth links a phone or a PAN shares.
/// Bridges, veth pairs and tunnels are left out; their underlying device is the
/// one the reading names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkInterface {
    pub device: String,
    pub kind: String,
    pub state: String,
    pub connection: String,
    pub connected: bool,
    /// The kernel's link speed in Mbit/s, when sysfs reports one.
    pub speed: Option<u64>,
    /// A USB/Bluetooth tethered interface, or a Wi-Fi access point.
    pub tethering: bool,
}

impl NetworkInterface {
    /// The name a row draws: the profile when there is one, the device
    /// otherwise.
    pub fn label(&self) -> &str {
        if self.connection.is_empty() {
            &self.device
        } else {
            &self.connection
        }
    }

    /// True for a USB, RNDIS or Bluetooth PAN link, which is what a phone's
    /// tethering presents itself as.
    pub fn tethering_name(device: &str) -> bool {
        device.starts_with("usb") || device.starts_with("rndis") || device.starts_with("bnep")
    }

    fn wanted(kind: &str, device: &str) -> bool {
        matches!(
            kind,
            "ethernet" | "wifi" | "wwan" | "gsm" | "cdma" | "bluetooth"
        ) || Self::tethering_name(device)
    }
}

pub fn network_interface(line: &str) -> Option<NetworkInterface> {
    let fields = split_terse(line);

    if fields.len() < 3 {
        return None;
    }

    let device = fields[0].clone();
    let kind = fields[1].clone();

    if device.is_empty() || !NetworkInterface::wanted(&kind, &device) {
        return None;
    }

    let state = fields[2].clone();

    Some(NetworkInterface {
        connected: state.starts_with("connected"),
        tethering: NetworkInterface::tethering_name(&device) || kind == "bluetooth",
        device,
        kind,
        state,
        connection: fields.get(3).cloned().unwrap_or_default(),
        speed: None,
    })
}

/// One interface from the `/sys/class/net` listing the bar asks for directly.
/// It is the fallback for a machine without NetworkManager: the kernel still
/// knows the link, even when nothing can be told to bring it up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SysInterface {
    pub device: String,
    pub kind: String,
    pub state: String,
    pub carrier: bool,
    pub speed: Option<u64>,
}

impl SysInterface {
    pub fn connected(&self) -> bool {
        self.carrier && matches!(self.state.as_str(), "up" | "unknown")
    }
}

pub fn sys_interface(line: &str) -> Option<SysInterface> {
    let rest = line.strip_prefix("iface:")?;
    let fields: Vec<&str> = rest.split(':').collect();

    if fields.len() < 5 || fields[0].is_empty() {
        return None;
    }

    Some(SysInterface {
        device: fields[0].to_owned(),
        kind: fields[1].to_owned(),
        state: fields[2].to_owned(),
        carrier: fields[3] == "1",
        speed: fields[4].parse::<u64>().ok().filter(|speed| *speed > 0),
    })
}

/// The interface carrying the default route in `/proc/net/route`, or the one
/// with the lowest metric when several do.
pub fn default_route_interface(text: &str) -> Option<String> {
    let mut best: Option<(u64, String)> = None;

    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();

        if fields.len() < 8 || fields[1] != "00000000" || fields[7] != "00000000" {
            continue;
        }

        let metric = fields[6].parse::<u64>().unwrap_or(0);

        if best.as_ref().is_none_or(|(best, _)| metric < *best) {
            best = Some((metric, fields[0].to_owned()));
        }
    }

    best.map(|(_, device)| device)
}

/// Connect to an open network.  NetworkManager creates the profile itself and
/// names it after the SSID.  `--wait` bounds the activation, so an out-of-range
/// network cannot hold the panel forever.
pub fn wifi_connect_open(ssid: &str) -> String {
    format!(
        "LC_MESSAGES=C nmcli --wait 20 dev wifi connect {}",
        command::shell_quote(ssid)
    )
}

/// Bring a saved profile up by name.
pub fn wifi_up(profile: &str) -> String {
    format!(
        "LC_MESSAGES=C nmcli --wait 20 connection up id {}",
        command::shell_quote(profile)
    )
}

/// Take a saved profile down by name.
pub fn wifi_down(profile: &str) -> String {
    format!(
        "LC_MESSAGES=C nmcli --wait 20 connection down id {}",
        command::shell_quote(profile)
    )
}

/// Disconnect the Wi-Fi device when no profile name is known.
pub fn wifi_disconnect_device(device: &str) -> String {
    format!(
        "LC_MESSAGES=C nmcli --wait 20 device disconnect {}",
        command::shell_quote(device)
    )
}

/// Bring a device up through NetworkManager when no profile name is needed.
/// It is what a wired interface with no saved connection uses.
pub fn device_connect(device: &str) -> String {
    format!(
        "LC_MESSAGES=C nmcli --wait 20 device connect {}",
        command::shell_quote(device)
    )
}

/// Forget a saved profile.
pub fn wifi_delete(profile: &str) -> String {
    format!(
        "LC_MESSAGES=C nmcli --wait 20 connection delete id {}",
        command::shell_quote(profile)
    )
}

/// Ask the radio for a fresh scan.  The listing is read back separately, so
/// the caller refreshes a moment later.
pub fn wifi_rescan(device: Option<&str>) -> String {
    match device.filter(|device| !device.is_empty()) {
        Some(device) => format!(
            "LC_MESSAGES=C nmcli --wait 20 device wifi rescan ifname {}",
            command::shell_quote(device)
        ),
        None => "LC_MESSAGES=C nmcli --wait 20 device wifi rescan".to_owned(),
    }
}

/// The scan that waits for the radio to finish before answering, so the panel
/// can refresh with the new listing instead of guessing a delay.
pub fn wifi_list_rescan(device: Option<&str>) -> String {
    let fields = "-t -f ACTIVE,SSID,SIGNAL,SECURITY";

    match device.filter(|device| !device.is_empty()) {
        Some(device) => format!(
            "LC_MESSAGES=C nmcli --wait 20 {fields} device wifi list ifname {} --rescan yes",
            command::shell_quote(device)
        ),
        None => format!("LC_MESSAGES=C nmcli --wait 20 {fields} device wifi list --rescan yes"),
    }
}

/// The shell script that saves a Wi-Fi key without putting it on a command
/// line.  The key is read from the script's standard input, so `ps` sees only
/// the script text.
///
/// `create` is `Some((ssid, key_management))` when the profile does not exist
/// yet: the script adds it (the SSID arrives as an argument, where spaces and
/// punctuation are safe) before writing the key.  `None` updates the key of a
/// saved profile.  Either way the last command is `nmcli connection up`, whose
/// exit status is the script's.
///
/// The add is guarded by a lookup: the first attempt with a wrong key leaves
/// the profile behind, and the reader's next attempt has to update it instead
/// of creating a duplicate or meeting "connection already exists" and giving
/// up.  The modify that follows catches a profile that was never created.
pub fn wifi_secure_connect_script(profile: &str, create: Option<(&str, &str)>) -> String {
    let profile = command::shell_quote(profile);
    let mut script = String::from("read -r psk || exit 1\n");

    if let Some((ssid, key_management)) = create {
        let ssid = command::shell_quote(ssid);

        script.push_str(&format!(
            "LC_MESSAGES=C nmcli connection show id {profile} >/dev/null 2>&1 || \
             LC_MESSAGES=C nmcli --wait 20 connection add type wifi con-name {profile} ssid {ssid} >/dev/null 2>&1 || exit 1\n\
             LC_MESSAGES=C nmcli --wait 20 connection modify id {profile} wifi-sec.key-mgmt {key_management} >/dev/null 2>&1 || exit 1\n"
        ));
    }

    script.push_str(&format!(
        "printf '%s\\n' \"set 802-11-wireless-security.psk $psk\" save quit | \
         LC_MESSAGES=C nmcli connection edit id {profile} >/dev/null 2>&1 || exit 1\n\
         LC_MESSAGES=C nmcli --wait 20 connection up id {profile} 2>&1\n"
    ));

    script
}

/// The script that creates or updates a hidden Wi-Fi profile and connects it.
///
/// `key_management` is `None` for an open network; otherwise the key is read
/// from standard input exactly as in [`wifi_secure_connect_script`].  The
/// profile is marked hidden so NetworkManager keeps probing the name instead
/// of waiting for it to appear in a scan.
pub fn wifi_hidden_connect_script(
    profile: &str,
    ssid: &str,
    key_management: Option<&str>,
) -> String {
    let profile = command::shell_quote(profile);
    let ssid = command::shell_quote(ssid);
    let mut script = String::new();

    if key_management.is_some() {
        script.push_str("read -r psk || exit 1\n");
    }

    script.push_str(&format!(
        "LC_MESSAGES=C nmcli connection show id {profile} >/dev/null 2>&1 || \
         LC_MESSAGES=C nmcli --wait 20 connection add type wifi con-name {profile} ssid {ssid} >/dev/null 2>&1 || exit 1\n\
         LC_MESSAGES=C nmcli --wait 20 connection modify id {profile} 802-11-wireless.hidden yes >/dev/null 2>&1 || exit 1\n"
    ));

    if let Some(key_management) = key_management {
        script.push_str(&format!(
            "LC_MESSAGES=C nmcli --wait 20 connection modify id {profile} wifi-sec.key-mgmt {key_management} >/dev/null 2>&1 || exit 1\n\
             printf '%s\\n' \"set 802-11-wireless-security.psk $psk\" save quit | \
             LC_MESSAGES=C nmcli connection edit id {profile} >/dev/null 2>&1 || exit 1\n"
        ));
    }

    script.push_str(&format!(
        "LC_MESSAGES=C nmcli --wait 20 connection up id {profile} 2>&1\n"
    ));

    script
}

/// The connected reading's format: the icon alone, or the icon and the SSID.
/// Hiding the name is the default, so a bar does not announce which network
/// the machine is on to anyone who can see the screen.
pub fn wifi_format(show_ssid: bool) -> &'static str {
    if show_ssid { "{icon} {ssid}" } else { "{icon}" }
}

/// The connected reading's hover text.  It names the network only when
/// `show_ssid` is true; the signal is always there.  The click hint is added
/// by [`wifi_click_hint`] because it depends on the configuration.
pub fn wifi_tooltip(show_ssid: bool) -> &'static str {
    if show_ssid {
        "{ssid} · {signal}%"
    } else {
        "Wi-Fi · {signal}%"
    }
}

/// The click hint for a Wi-Fi reading, or `None` when both buttons are the
/// configuration's own commands.  `panel` is false when the panel is disabled
/// or a custom primary command took its place; the fallback primary action is
/// then the desktop network editor.
pub fn wifi_click_hint(
    panel: bool,
    primary_custom: bool,
    secondary_custom: bool,
) -> Option<&'static str> {
    match (primary_custom, secondary_custom, panel) {
        (false, false, true) => Some("Click: panel · Right-click: power"),
        (false, false, false) => Some("Click: networks · Right-click: power"),
        (false, true, true) => Some("Click: panel"),
        (false, true, false) => Some("Click: networks"),
        (true, false, _) => Some("Right-click: power"),
        (true, true, _) => None,
    }
}

/// The script the interactive editor (`nmcli connection edit`) reads on its
/// standard input to replace a saved key, or `None` when the key cannot be
/// written that way.
///
/// The editor takes the rest of the line as the value, literally: quotes are
/// part of the key, not syntax around it.  That suits a secret, which must
/// never be on a command line where `ps` would show it, but it also means a
/// key with a newline, a control character, or leading/trailing whitespace has
/// no faithful spelling -- such a key is refused rather than stored wrong.
pub fn key_update_script(psk: &str) -> Option<String> {
    if psk.is_empty() {
        return None;
    }

    // The editor trims the value's edges, so a key that begins or ends in
    // whitespace cannot be written without changing it.
    if psk.as_bytes().first().is_some_and(u8::is_ascii_whitespace)
        || psk.as_bytes().last().is_some_and(u8::is_ascii_whitespace)
    {
        return None;
    }

    // A newline would end the `set` command and start another; a control
    // character cannot appear in a keyfile at all.  Refuse rather than
    // truncate: a saved key that is not the typed one is worse than a refusal.
    if psk.bytes().any(|byte| byte < 0x20 || byte == 0x7f) {
        return None;
    }

    Some(format!(
        "set 802-11-wireless-security.psk {psk}\nsave\nquit\n"
    ))
}
