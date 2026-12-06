// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

// A typed Wi-Fi password has to reach NetworkManager's saved profile.  These
// are the two halves of that: reading nmcli's terse answers, and the editor
// script that carries the key on standard input.

use balkr::nmcli;

#[test]
fn split_plain() {
    assert_eq!(
        nmcli::split_terse("Manon-en-Joe:89:WPA2"),
        vec!["Manon-en-Joe", "89", "WPA2"]
    );
    assert_eq!(nmcli::split_terse(""), vec![""]);
}

#[test]
fn split_honours_escapes() {
    // An SSID may contain a colon, which nmcli escapes rather than lose.
    assert_eq!(
        nmcli::split_terse(r"Cafe\:Guest:77:WPA2"),
        vec!["Cafe:Guest", "77", "WPA2"]
    );

    // A backslash is escaped the same way, and a trailing one is kept.
    assert_eq!(nmcli::split_terse(r"a\\b:1"), vec![r"a\b", "1"]);
    assert_eq!(nmcli::split_terse(r"trailing\"), vec![r"trailing\"]);
    assert_eq!(nmcli::split_terse("open::88"), vec!["open", "", "88"]);
}

#[test]
fn profile_names() {
    let output = "Manon-en-Joe:802-11-wireless\n\
                  lo:loopback\n\
                  Cafe\\:Guest:802-11-wireless\n\
                  Wired:802-3-ethernet\n\
                  \n";

    assert_eq!(
        nmcli::wifi_profile_names(output),
        vec!["Manon-en-Joe", "Cafe:Guest"]
    );
    assert!(nmcli::wifi_profile_names("").is_empty());
}

#[test]
fn wifi_reading_hides_the_ssid() {
    // The bar should not name the network to anyone who can see the screen.
    assert_eq!(nmcli::wifi_format(false), "{icon}");
    assert_eq!(nmcli::wifi_tooltip(false), "Wi-Fi · {signal}%");
    assert_eq!(
        nmcli::wifi_click_hint(true, false, false),
        Some("Click: panel · Right-click: power")
    );
    assert_eq!(
        nmcli::wifi_click_hint(false, false, false),
        Some("Click: networks · Right-click: power")
    );
    assert_eq!(nmcli::wifi_click_hint(true, true, true), None);

    // #:show-ssid? #t asks for the name back, in both places.
    assert_eq!(nmcli::wifi_format(true), "{icon} {ssid}");
    assert_eq!(nmcli::wifi_tooltip(true), "{ssid} · {signal}%");
}

#[test]
fn key_script_is_literal() {
    // The editor takes the rest of the line as the value: quotes are part of
    // the key, never syntax around it, and nothing is interpolated by a shell.
    let psk = r#"p@ss "word" $x\y; rm -rf /"#;

    assert_eq!(
        nmcli::key_update_script(psk),
        Some(
            "set 802-11-wireless-security.psk p@ss \"word\" $x\\y; rm -rf /\nsave\nquit\n"
                .to_owned()
        )
    );
}

#[test]
fn key_script_refuses_unwritable_keys() {
    assert_eq!(nmcli::key_update_script(""), None);

    // A newline would end the command and begin another.
    assert_eq!(nmcli::key_update_script("first\nsave"), None);
    assert_eq!(nmcli::key_update_script("tab\there"), None);
    assert_eq!(nmcli::key_update_script("ctrl\u{0001}"), None);
    assert_eq!(nmcli::key_update_script("delete\u{007f}"), None);

    // The editor trims the value's edges, so these would be stored changed.
    assert_eq!(nmcli::key_update_script(" leading"), None);
    assert_eq!(nmcli::key_update_script("trailing "), None);
}

#[test]
fn a_scan_line_becomes_a_network_and_hidden_names_are_left_out() {
    let network = nmcli::wifi_network("yes:Cafe\\:Guest:72:WPA2 WPA3").expect("a network");

    assert_eq!(network.ssid, "Cafe:Guest");
    assert_eq!(network.signal, 72);
    assert_eq!(network.security, "WPA2 WPA3");
    assert!(network.active);
    assert!(network.secured());

    // An empty SSID is a hidden access point with no name to connect by.
    assert!(nmcli::wifi_network("no::50:WPA2").is_none());
    // A saved connection line is not a scan line.
    assert!(nmcli::wifi_network("Home:802-11-wireless").is_none());
    // A signal that is not a number is not a reading.
    assert!(nmcli::wifi_network("no:Home:warm:WPA2").is_none());
}

#[test]
fn one_ssid_carried_by_several_radios_is_one_row() {
    // nmcli lists each BSSID; the panel wants the network.  The strongest
    // signal wins, any active BSSID marks it connected, and a secured BSSID
    // under the same name makes the row secured.
    let listing = "no:Home:40:\n\
                   yes:Home:82:WPA2\n\
                   no:Home:70:WPA2 WPA3\n\
                   no:Cafe:65:\n\
                   no:Cafe:55:WPA2\n\
                   no:Office:30:WPA2\n";

    let networks = nmcli::wifi_networks(listing);

    assert_eq!(networks.len(), 3);
    assert_eq!(
        networks[0],
        nmcli::WifiNetwork {
            ssid: "Home".to_owned(),
            signal: 82,
            security: "WPA2".to_owned(),
            active: true,
        }
    );
    // An open BSSID does not hide a secured one with the same name.
    assert!(networks[1].secured());
    assert_eq!(networks[1].signal, 65);
    assert_eq!(networks[2].ssid, "Office");
}

#[test]
fn the_security_field_names_a_key_or_an_open_network() {
    assert!(nmcli::is_open(""));
    assert!(nmcli::is_open("--"));
    assert!(nmcli::is_open("none"));
    assert!(!nmcli::is_open("WEP"));
    assert!(!nmcli::is_open("WPA2 WPA3"));

    assert_eq!(nmcli::key_management("WPA2 WPA3"), Some("wpa-psk"));
    assert_eq!(nmcli::key_management("WPA1 WPA2"), Some("wpa-psk"));
    assert_eq!(nmcli::key_management("WPA3"), Some("sae"));
    assert_eq!(nmcli::key_management("WEP"), None);
    assert_eq!(nmcli::key_management(""), None);
}

#[test]
fn open_owe_enterprise_and_wep_are_told_apart() {
    assert!(nmcli::is_owe("OWE"));
    assert!(!nmcli::is_owe("WPA2"));
    assert!(nmcli::is_wep("WEP"));
    assert!(!nmcli::is_wep("WPA2"));
    assert!(nmcli::is_enterprise("WPA2 802.1X"));
    assert!(nmcli::is_enterprise("WPA3 Enterprise"));
    assert!(!nmcli::is_enterprise("WPA2 WPA3"));

    // A credential is needed by WPA and WEP, not by an open or OWE network,
    // and enterprise needs a credential but not one shared passphrase.
    assert!(nmcli::needs_key("WPA2"));
    assert!(nmcli::needs_key("WEP"));
    assert!(!nmcli::needs_key(""));
    assert!(!nmcli::needs_key("--"));
    assert!(!nmcli::needs_key("OWE"));
    assert!(!nmcli::needs_key("WPA2 802.1X"));

    // None of these gets a single inline key from this panel.
    assert_eq!(nmcli::key_management("OWE"), None);
    assert_eq!(nmcli::key_management("WPA2 802.1X"), None);
    assert_eq!(nmcli::key_management("WPA3 Enterprise"), None);
}

#[test]
fn a_password_is_checked_before_the_editor_can_ask() {
    assert_eq!(
        nmcli::password_problem("", "WPA2"),
        Some("Enter a password first.")
    );
    assert_eq!(
        nmcli::password_problem("short", "WPA2"),
        Some("A WPA password must be 8 to 63 characters.")
    );
    assert_eq!(nmcli::password_problem("long-enough", "WPA2"), None);

    // A 64-digit hexadecimal key is the other form a WPA profile accepts.
    let hex = "0123456789abcdef".repeat(4);
    assert_eq!(nmcli::password_problem(&hex, "WPA2"), None);
    assert_eq!(
        nmcli::password_problem(&"z".repeat(64), "WPA2"),
        Some("A WPA password must be 8 to 63 characters.")
    );

    // The editor trims edges and stops at a newline; refuse both.
    assert_eq!(
        nmcli::password_problem(" leading", "WPA2"),
        Some("The password has characters this program cannot save.")
    );

    // A saved-only profile has no security string; the panel assumes WPA, so
    // a short replacement key is still caught.
    assert_eq!(
        nmcli::password_problem("short", "WPA2"),
        Some("A WPA password must be 8 to 63 characters.")
    );

    // No length rule applies when the panel is not writing a WPA key.
    assert_eq!(nmcli::password_problem("short", "WEP"), None);
}

#[test]
fn a_saved_profile_and_a_wifi_interface_are_read_from_their_lines() {
    assert_eq!(
        nmcli::wifi_saved("A57 van Josep:802-11-wireless:wlp1s0"),
        Some(nmcli::WifiSaved {
            name: "A57 van Josep".to_owned(),
            device: "wlp1s0".to_owned(),
        })
    );
    assert_eq!(nmcli::wifi_saved("Wired:802-3-ethernet:eth0"), None);
    assert_eq!(nmcli::wifi_saved("lo:loopback"), None);

    assert_eq!(
        nmcli::wifi_device("wlp1s0:wifi:connected:Manon-en-Joe"),
        Some(nmcli::WifiDevice {
            device: "wlp1s0".to_owned(),
            connection: "Manon-en-Joe".to_owned(),
            connected: true,
        })
    );
    assert_eq!(
        nmcli::wifi_device("wlp1s0:wifi:disconnected:"),
        Some(nmcli::WifiDevice {
            device: "wlp1s0".to_owned(),
            connection: String::new(),
            connected: false,
        })
    );
    // wifi-p2p is a separate radio, not the machine's network interface.
    assert_eq!(
        nmcli::wifi_device("p2p-dev-wlp1s0:wifi-p2p:disconnected:"),
        None
    );
}

#[test]
fn a_device_status_line_becomes_a_network_interface() {
    let ethernet = nmcli::network_interface("enp0s31f6:ethernet:connected:Wired connection 1")
        .expect("ethernet");

    assert_eq!(ethernet.device, "enp0s31f6");
    assert_eq!(ethernet.kind, "ethernet");
    assert!(ethernet.connected);
    assert_eq!(ethernet.connection, "Wired connection 1");
    assert_eq!(ethernet.label(), "Wired connection 1");
    assert!(!ethernet.tethering);

    let usb = nmcli::network_interface("usb0:ethernet:connected:Phone").expect("usb");

    assert!(usb.tethering);
    assert_eq!(usb.label(), "Phone");

    let bnep =
        nmcli::network_interface("bnep0:bluetooth:connected:Phone PAN").expect("bluetooth PAN");

    assert!(bnep.tethering);

    // Loopback, P2P and virtual bridge devices are not rows.
    assert!(nmcli::network_interface("lo:loopback:connected:lo").is_none());
    assert!(nmcli::network_interface("p2p-dev-wlp1s0:wifi-p2p:disconnected:").is_none());
    assert!(nmcli::network_interface("docker0:bridge:connected:docker0").is_none());
}

#[test]
fn a_sysfs_interface_line_keeps_the_kernel_link_state() {
    let wired = nmcli::sys_interface("iface:enp0s31f6:ethernet:up:1:1000").expect("wired");

    assert_eq!(wired.device, "enp0s31f6");
    assert_eq!(wired.kind, "ethernet");
    assert!(wired.connected());
    assert_eq!(wired.speed, Some(1000));

    let down = nmcli::sys_interface("iface:wlp1s0:wifi:down:0:").expect("wifi");

    assert!(!down.connected());
    assert_eq!(down.speed, None);

    assert!(nmcli::sys_interface("not-an-interface").is_none());
}

#[test]
fn the_default_route_is_the_lowest_metric_default_entry() {
    // /proc/net/route: Iface Destination Gateway Flags RefCnt Use Metric Mask ...
    let table = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                 wlp1s0\t00000000\t0102A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
                 enp0s31f6\t00000000\t0102A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n\
                 enp0s31f6\t0002A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";

    assert_eq!(
        nmcli::default_route_interface(table).as_deref(),
        Some("enp0s31f6")
    );
    assert_eq!(nmcli::default_route_interface("Iface\tDestination\n"), None);
}

#[test]
fn a_wired_device_can_be_activated_without_a_profile_name() {
    assert_eq!(
        nmcli::device_connect("enp0s31f6"),
        "LC_MESSAGES=C nmcli --wait 20 device connect enp0s31f6"
    );
}

#[test]
fn network_commands_quote_every_name_that_is_not_plain() {
    assert_eq!(
        nmcli::wifi_connect_open("Cafe Guest"),
        "LC_MESSAGES=C nmcli --wait 20 dev wifi connect 'Cafe Guest'"
    );
    assert_eq!(
        nmcli::wifi_up("A57 van Josep"),
        "LC_MESSAGES=C nmcli --wait 20 connection up id 'A57 van Josep'"
    );
    assert_eq!(
        nmcli::wifi_down("A57 van Josep"),
        "LC_MESSAGES=C nmcli --wait 20 connection down id 'A57 van Josep'"
    );
    assert_eq!(
        nmcli::wifi_delete("A57 van Josep"),
        "LC_MESSAGES=C nmcli --wait 20 connection delete id 'A57 van Josep'"
    );
    assert_eq!(
        nmcli::wifi_disconnect_device("wlp1s0"),
        "LC_MESSAGES=C nmcli --wait 20 device disconnect wlp1s0"
    );
    assert_eq!(
        nmcli::wifi_rescan(Some("wlp1s0")),
        "LC_MESSAGES=C nmcli --wait 20 device wifi rescan ifname wlp1s0"
    );
    assert_eq!(
        nmcli::wifi_rescan(None),
        "LC_MESSAGES=C nmcli --wait 20 device wifi rescan"
    );
    assert_eq!(
        nmcli::wifi_list_rescan(Some("wlp1s0")),
        "LC_MESSAGES=C nmcli --wait 20 -t -f ACTIVE,SSID,SIGNAL,SECURITY device wifi list ifname wlp1s0 --rescan yes"
    );
    assert_eq!(
        nmcli::wifi_list_rescan(None),
        "LC_MESSAGES=C nmcli --wait 20 -t -f ACTIVE,SSID,SIGNAL,SECURITY device wifi list --rescan yes"
    );
    // A network name is data, not a shell expansion.
    assert_eq!(
        nmcli::wifi_connect_open("Cafe$Guest"),
        "LC_MESSAGES=C nmcli --wait 20 dev wifi connect 'Cafe$Guest'"
    );
}

#[test]
fn the_secure_script_reads_the_key_from_standard_input() {
    let update = nmcli::wifi_secure_connect_script("Cafe:Guest", None);

    assert!(update.starts_with("read -r psk || exit 1\n"));
    assert!(!update.contains("connection add"));
    assert!(update.contains("LC_MESSAGES=C nmcli connection edit id Cafe:Guest"));
    assert!(update.contains("LC_MESSAGES=C nmcli --wait 20 connection up id Cafe:Guest"));
    assert!(update.contains("set 802-11-wireless-security.psk $psk"));
    // The secret itself never appears: the script only names the variable.
    assert!(!update.contains("hunter2"));

    let create = nmcli::wifi_secure_connect_script("Cafe Guest", Some(("Cafe$Guest", "sae")));

    assert!(create.contains("LC_MESSAGES=C nmcli connection show id 'Cafe Guest'"));
    assert!(create.contains(
        "LC_MESSAGES=C nmcli --wait 20 connection add type wifi con-name 'Cafe Guest' ssid 'Cafe$Guest'"
    ));
    // An existing profile is updated, never created a second time.
    assert!(!create.contains("|| true"));
    assert!(create.contains("wifi-sec.key-mgmt sae"));
    assert!(create.contains("LC_MESSAGES=C nmcli --wait 20 connection up id 'Cafe Guest'"));
}

#[test]
fn the_hidden_script_creates_a_hidden_profile_and_connects_it() {
    let secured = nmcli::wifi_hidden_connect_script("Home", "Home", Some("wpa-psk"));

    assert!(secured.starts_with("read -r psk || exit 1\n"));
    assert!(secured.contains(
        "LC_MESSAGES=C nmcli --wait 20 connection add type wifi con-name Home ssid Home"
    ));
    assert!(secured.contains(
        "LC_MESSAGES=C nmcli --wait 20 connection modify id Home 802-11-wireless.hidden yes"
    ));
    assert!(secured.contains("wifi-sec.key-mgmt wpa-psk"));
    assert!(secured.contains("LC_MESSAGES=C nmcli --wait 20 connection up id Home"));

    // An open hidden network has no key to read and no security setting.
    let open = nmcli::wifi_hidden_connect_script("Home", "Home", None);

    assert!(!open.starts_with("read -r psk"));
    assert!(open.contains("hidden yes"));
    assert!(!open.contains("wifi-sec.key-mgmt"));
    assert!(open.contains("LC_MESSAGES=C nmcli --wait 20 connection up id Home"));

    let quoted = nmcli::wifi_hidden_connect_script("Cafe Guest", "Cafe$Guest", Some("sae"));

    assert!(quoted.contains("con-name 'Cafe Guest' ssid 'Cafe$Guest'"));
    assert!(quoted.contains("wifi-sec.key-mgmt sae"));
}
