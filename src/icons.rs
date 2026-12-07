// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The bar's own icons, drawn from vectors that ship inside the binary.
//!
//! A reading's icon is one of the SVGs in `resources/icons`, compiled in with
//! `include_bytes!`.  The bar asks GTK for it by name, so the artwork is
//! rendered at whatever size and device scale the output uses and recoloured
//! with the widget's CSS colour: a critical battery and a muted speaker take
//! the bar's palette without a font, a bitmap set or the desktop's icon theme.
//! That is what makes a reading render the same on a machine with no Nerd Font
//! and no Adwaita installed at all.
//!
//! The artwork is a set of *filled silhouettes*, not hairlines.  GTK's symbolic
//! path paints fills and drops strokes -- a stroked path and the same path
//! filled do not both survive `GtkIconPaintable.snapshot_symbolic` -- so every
//! mark is drawn as a filled outline, with round caps and joins, and holes cut
//! by winding (the inner subpath runs the other way).
//!
//! The set was drawn the way a menu bar's own marks are: one ink weight for the
//! whole family (about 1.6 units at 16 px, so a stroke reads at 1× and at 2×),
//! one vocabulary of discs, rings, annular arcs, capsules and rounded
//! rectangles, and a mark for each familiar idea -- a speaker with its waves, a
//! battery with its cap, the Bluetooth rune, a magnifier, a gear.
//! `resources/icons/marks.py` holds the geometry that drew them; the SVGs are
//! committed, so a build never runs it.
//!
//! The marks share one grid: a 16×16 box, ink kept inside a half-unit margin,
//! and every mark placed on its own optical centre -- with a level family (the
//! speaker's waves, the battery's fill, the Wi-Fi fan) on the centre of its
//! widest member, so a reading does not shift when the number beside it
//! changes.  A disarmed mark (Wi-Fi off, Bluetooth off) leaves its crossings
//! out and lays a slash across them, instead of erasing a band: an erasure is
//! only a hole where the mark is filled, and a band that reaches outside it
//! would paint the outside.
//!
//! The icons are extracted once per build into a private icon theme under
//! `$XDG_RUNTIME_DIR/balkr/icons/<hash>/hicolor/scalable/apps/`, and that
//! directory is added to the display's [`gtk::IconTheme`] search path.  The
//! extraction needs no build tool, an installed copy carries no extra files
//! beside the binary, and a session whose theme has no icons at all still draws
//! the whole bar.  The hash is over the artwork, so a rebuild with new icons
//! writes a fresh directory instead of serving the previous set from GTK's
//! caches.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use gtk::prelude::*;
use gtk4 as gtk;

/// The size a reading draws its icon at, in pixels at scale 1.
pub const SIZE: i32 = 16;

/// Every icon in the set, by GTK icon name.
pub const BUNDLED: &[(&str, &[u8])] = &[
    (
        "balkr-audio-0-symbolic",
        include_bytes!("../resources/icons/balkr-audio-0-symbolic.svg"),
    ),
    (
        "balkr-audio-1-symbolic",
        include_bytes!("../resources/icons/balkr-audio-1-symbolic.svg"),
    ),
    (
        "balkr-audio-2-symbolic",
        include_bytes!("../resources/icons/balkr-audio-2-symbolic.svg"),
    ),
    (
        "balkr-audio-3-symbolic",
        include_bytes!("../resources/icons/balkr-audio-3-symbolic.svg"),
    ),
    (
        "balkr-audio-muted-symbolic",
        include_bytes!("../resources/icons/balkr-audio-muted-symbolic.svg"),
    ),
    (
        "balkr-backlight-symbolic",
        include_bytes!("../resources/icons/balkr-backlight-symbolic.svg"),
    ),
    (
        "balkr-battery-0-symbolic",
        include_bytes!("../resources/icons/balkr-battery-0-symbolic.svg"),
    ),
    (
        "balkr-battery-100-symbolic",
        include_bytes!("../resources/icons/balkr-battery-100-symbolic.svg"),
    ),
    (
        "balkr-battery-25-symbolic",
        include_bytes!("../resources/icons/balkr-battery-25-symbolic.svg"),
    ),
    (
        "balkr-battery-50-symbolic",
        include_bytes!("../resources/icons/balkr-battery-50-symbolic.svg"),
    ),
    (
        "balkr-battery-75-symbolic",
        include_bytes!("../resources/icons/balkr-battery-75-symbolic.svg"),
    ),
    (
        "balkr-battery-charging-symbolic",
        include_bytes!("../resources/icons/balkr-battery-charging-symbolic.svg"),
    ),
    (
        "balkr-bluetooth-off-symbolic",
        include_bytes!("../resources/icons/balkr-bluetooth-off-symbolic.svg"),
    ),
    (
        "balkr-bluetooth-symbolic",
        include_bytes!("../resources/icons/balkr-bluetooth-symbolic.svg"),
    ),
    (
        "balkr-caps-lock-symbolic",
        include_bytes!("../resources/icons/balkr-caps-lock-symbolic.svg"),
    ),
    (
        "balkr-chevron-down-symbolic",
        include_bytes!("../resources/icons/balkr-chevron-down-symbolic.svg"),
    ),
    (
        "balkr-chevron-left-symbolic",
        include_bytes!("../resources/icons/balkr-chevron-left-symbolic.svg"),
    ),
    (
        "balkr-chevron-right-symbolic",
        include_bytes!("../resources/icons/balkr-chevron-right-symbolic.svg"),
    ),
    (
        "balkr-chevron-up-symbolic",
        include_bytes!("../resources/icons/balkr-chevron-up-symbolic.svg"),
    ),
    (
        "balkr-clipboard-symbolic",
        include_bytes!("../resources/icons/balkr-clipboard-symbolic.svg"),
    ),
    (
        "balkr-clock-symbolic",
        include_bytes!("../resources/icons/balkr-clock-symbolic.svg"),
    ),
    (
        "balkr-cpu-symbolic",
        include_bytes!("../resources/icons/balkr-cpu-symbolic.svg"),
    ),
    (
        "balkr-disk-symbolic",
        include_bytes!("../resources/icons/balkr-disk-symbolic.svg"),
    ),
    (
        "balkr-ethernet-symbolic",
        include_bytes!("../resources/icons/balkr-ethernet-symbolic.svg"),
    ),
    (
        "balkr-inhibit-symbolic",
        include_bytes!("../resources/icons/balkr-inhibit-symbolic.svg"),
    ),
    (
        "balkr-language-symbolic",
        include_bytes!("../resources/icons/balkr-language-symbolic.svg"),
    ),
    (
        "balkr-lock-symbolic",
        include_bytes!("../resources/icons/balkr-lock-symbolic.svg"),
    ),
    (
        "balkr-log-out-symbolic",
        include_bytes!("../resources/icons/balkr-log-out-symbolic.svg"),
    ),
    (
        "balkr-memory-symbolic",
        include_bytes!("../resources/icons/balkr-memory-symbolic.svg"),
    ),
    (
        "balkr-mpris-next-symbolic",
        include_bytes!("../resources/icons/balkr-mpris-next-symbolic.svg"),
    ),
    (
        "balkr-mpris-pause-symbolic",
        include_bytes!("../resources/icons/balkr-mpris-pause-symbolic.svg"),
    ),
    (
        "balkr-mpris-play-symbolic",
        include_bytes!("../resources/icons/balkr-mpris-play-symbolic.svg"),
    ),
    (
        "balkr-mpris-previous-symbolic",
        include_bytes!("../resources/icons/balkr-mpris-previous-symbolic.svg"),
    ),
    (
        "balkr-mpris-stop-symbolic",
        include_bytes!("../resources/icons/balkr-mpris-stop-symbolic.svg"),
    ),
    (
        "balkr-night-light-symbolic",
        include_bytes!("../resources/icons/balkr-night-light-symbolic.svg"),
    ),
    (
        "balkr-notifications-symbolic",
        include_bytes!("../resources/icons/balkr-notifications-symbolic.svg"),
    ),
    (
        "balkr-palette-symbolic",
        include_bytes!("../resources/icons/balkr-palette-symbolic.svg"),
    ),
    (
        "balkr-power-profile-balanced-symbolic",
        include_bytes!("../resources/icons/balkr-power-profile-balanced-symbolic.svg"),
    ),
    (
        "balkr-power-profile-performance-symbolic",
        include_bytes!("../resources/icons/balkr-power-profile-performance-symbolic.svg"),
    ),
    (
        "balkr-power-profile-saver-symbolic",
        include_bytes!("../resources/icons/balkr-power-profile-saver-symbolic.svg"),
    ),
    (
        "balkr-restart-symbolic",
        include_bytes!("../resources/icons/balkr-restart-symbolic.svg"),
    ),
    (
        "balkr-search-symbolic",
        include_bytes!("../resources/icons/balkr-search-symbolic.svg"),
    ),
    (
        "balkr-settings-symbolic",
        include_bytes!("../resources/icons/balkr-settings-symbolic.svg"),
    ),
    (
        "balkr-shut-down-symbolic",
        include_bytes!("../resources/icons/balkr-shut-down-symbolic.svg"),
    ),
    (
        "balkr-sleep-symbolic",
        include_bytes!("../resources/icons/balkr-sleep-symbolic.svg"),
    ),
    (
        "balkr-start-symbolic",
        include_bytes!("../resources/icons/balkr-start-symbolic.svg"),
    ),
    (
        "balkr-temperature-symbolic",
        include_bytes!("../resources/icons/balkr-temperature-symbolic.svg"),
    ),
    (
        "balkr-wallpaper-symbolic",
        include_bytes!("../resources/icons/balkr-wallpaper-symbolic.svg"),
    ),
    (
        "balkr-widgets-symbolic",
        include_bytes!("../resources/icons/balkr-widgets-symbolic.svg"),
    ),
    (
        "balkr-wifi-1-symbolic",
        include_bytes!("../resources/icons/balkr-wifi-1-symbolic.svg"),
    ),
    (
        "balkr-wifi-2-symbolic",
        include_bytes!("../resources/icons/balkr-wifi-2-symbolic.svg"),
    ),
    (
        "balkr-wifi-3-symbolic",
        include_bytes!("../resources/icons/balkr-wifi-3-symbolic.svg"),
    ),
    (
        "balkr-wifi-off-symbolic",
        include_bytes!("../resources/icons/balkr-wifi-off-symbolic.svg"),
    ),
    (
        "balkr-camera-symbolic",
        include_bytes!("../resources/icons/balkr-camera-symbolic.svg"),
    ),
    (
        "balkr-capture-symbolic",
        include_bytes!("../resources/icons/balkr-capture-symbolic.svg"),
    ),
    (
        "balkr-cava-symbolic",
        include_bytes!("../resources/icons/balkr-cava-symbolic.svg"),
    ),
    (
        "balkr-gamemode-symbolic",
        include_bytes!("../resources/icons/balkr-gamemode-symbolic.svg"),
    ),
    (
        "balkr-gps-symbolic",
        include_bytes!("../resources/icons/balkr-gps-symbolic.svg"),
    ),
    (
        "balkr-jack-symbolic",
        include_bytes!("../resources/icons/balkr-jack-symbolic.svg"),
    ),
    (
        "balkr-microphone-symbolic",
        include_bytes!("../resources/icons/balkr-microphone-symbolic.svg"),
    ),
    (
        "balkr-mpd-symbolic",
        include_bytes!("../resources/icons/balkr-mpd-symbolic.svg"),
    ),
    (
        "balkr-screen-share-symbolic",
        include_bytes!("../resources/icons/balkr-screen-share-symbolic.svg"),
    ),
    (
        "balkr-warning-symbolic",
        include_bytes!("../resources/icons/balkr-warning-symbolic.svg"),
    ),
    (
        "balkr-wwan-symbolic",
        include_bytes!("../resources/icons/balkr-wwan-symbolic.svg"),
    ),
    (
        "balkr-about-symbolic",
        include_bytes!("../resources/icons/balkr-about-symbolic.svg"),
    ),
    (
        "balkr-home-symbolic",
        include_bytes!("../resources/icons/balkr-home-symbolic.svg"),
    ),
    (
        "balkr-monitor-symbolic",
        include_bytes!("../resources/icons/balkr-monitor-symbolic.svg"),
    ),
    (
        "balkr-software-symbolic",
        include_bytes!("../resources/icons/balkr-software-symbolic.svg"),
    ),
    (
        "balkr-system-settings-symbolic",
        include_bytes!("../resources/icons/balkr-system-settings-symbolic.svg"),
    ),
    (
        "balkr-terminal-symbolic",
        include_bytes!("../resources/icons/balkr-terminal-symbolic.svg"),
    ),
];

/// The mark on the bar's leftmost key.
pub const START: &str = "balkr-start-symbolic";
/// The processor.
pub const CPU: &str = "balkr-cpu-symbolic";
/// Memory.
pub const MEMORY: &str = "balkr-memory-symbolic";
/// A mount point.
pub const DISK: &str = "balkr-disk-symbolic";
/// The hottest sensor.
pub const TEMPERATURE: &str = "balkr-temperature-symbolic";
/// Screen brightness.
pub const BACKLIGHT: &str = "balkr-backlight-symbolic";
/// The audio reading's speaker, when the volume names no level of its own.
pub const AUDIO: &str = "balkr-audio-2-symbolic";
/// Audio, silenced.
pub const AUDIO_MUTED: &str = "balkr-audio-muted-symbolic";
/// Bluetooth, on.
pub const BLUETOOTH: &str = "balkr-bluetooth-symbolic";
/// Bluetooth, off.
pub const BLUETOOTH_OFF: &str = "balkr-bluetooth-off-symbolic";
/// Wi-Fi, off or with no network.
pub const WIFI_OFF: &str = "balkr-wifi-off-symbolic";
/// A wired network.
pub const ETHERNET: &str = "balkr-ethernet-symbolic";
/// Caps Lock is on.
pub const CAPS_LOCK: &str = "balkr-caps-lock-symbolic";
/// The keyboard layout.
pub const LANGUAGE: &str = "balkr-language-symbolic";
/// The time.
pub const CLOCK: &str = "balkr-clock-symbolic";
/// Something is holding an idle inhibitor.
pub const INHIBIT: &str = "balkr-inhibit-symbolic";
/// A charging plug: no bundled mark is a lightning bolt, so a charging
/// battery and a power profile can never show the same bolt.
pub const BATTERY_CHARGING: &str = "balkr-battery-charging-symbolic";
/// The media player, playing.
pub const MPRIS_PLAY: &str = "balkr-mpris-play-symbolic";
/// The media player, paused.
pub const MPRIS_PAUSE: &str = "balkr-mpris-pause-symbolic";
/// The media player, stopped.
pub const MPRIS_STOP: &str = "balkr-mpris-stop-symbolic";
/// The media player's previous track.
pub const MPRIS_PREVIOUS: &str = "balkr-mpris-previous-symbolic";
/// The media player's next track.
pub const MPRIS_NEXT: &str = "balkr-mpris-next-symbolic";
/// The launcher's search field.
pub const SEARCH: &str = "balkr-search-symbolic";
/// Bálkr's own settings.
pub const SETTINGS: &str = "balkr-settings-symbolic";
/// The desktop's system settings.
pub const SYSTEM_SETTINGS: &str = "balkr-system-settings-symbolic";
/// About Bálkr.
pub const ABOUT: &str = "balkr-about-symbolic";
/// The home folder.
pub const HOME: &str = "balkr-home-symbolic";
/// A terminal.
pub const TERMINAL: &str = "balkr-terminal-symbolic";
/// The system monitor.
pub const SYSTEM_MONITOR: &str = "balkr-monitor-symbolic";
/// The software centre.
pub const SOFTWARE: &str = "balkr-software-symbolic";
/// The lock screen.
pub const LOCK: &str = "balkr-lock-symbolic";
/// Suspend.
pub const SLEEP: &str = "balkr-sleep-symbolic";
/// Restart the machine.
pub const RESTART: &str = "balkr-restart-symbolic";
/// Power the machine off.
pub const SHUT_DOWN: &str = "balkr-shut-down-symbolic";
/// End the session.
pub const LOG_OUT: &str = "balkr-log-out-symbolic";

/// The widget cards (gagn).
pub const WIDGETS: &str = "balkr-widgets-symbolic";

/// Night light (kveld).
pub const NIGHT_LIGHT: &str = "balkr-night-light-symbolic";
/// The notification centre (gná).
pub const NOTIFICATIONS: &str = "balkr-notifications-symbolic";

/// The background (skýla).
pub const WALLPAPER: &str = "balkr-wallpaper-symbolic";
/// A position from gpsd.
pub const GPS: &str = "balkr-gps-symbolic";
/// A modem's signal (ModemManager).
pub const WWAN: &str = "balkr-wwan-symbolic";
/// The JACK audio server.
pub const JACK: &str = "balkr-jack-symbolic";
/// The Cava visualizer.
pub const CAVA: &str = "balkr-cava-symbolic";
/// The MPD player.
pub const MPD: &str = "balkr-mpd-symbolic";
/// A camera in use.
pub const CAMERA: &str = "balkr-camera-symbolic";
/// A microphone in use.
pub const MICROPHONE: &str = "balkr-microphone-symbolic";
/// A screen being shared.
pub const SCREEN_SHARE: &str = "balkr-screen-share-symbolic";
/// Feral GameMode.
pub const GAMEMODE: &str = "balkr-gamemode-symbolic";
/// A failed systemd unit.
pub const WARNING: &str = "balkr-warning-symbolic";
/// The shelf is closed.
pub const CHEVRON_DOWN: &str = "balkr-chevron-down-symbolic";
/// The shelf is open, on a bar along the bottom edge.
pub const CHEVRON_UP: &str = "balkr-chevron-up-symbolic";
/// The shelf is closed, on a vertical bar on the left edge.
pub const CHEVRON_RIGHT: &str = "balkr-chevron-right-symbolic";
/// The shelf is open, on a vertical bar on the left edge.
pub const CHEVRON_LEFT: &str = "balkr-chevron-left-symbolic";

/// The speaker that matches `volume` (0…150) and `muted`.
pub fn audio(volume: i32, muted: bool) -> &'static str {
    if muted {
        return AUDIO_MUTED;
    }

    match volume.clamp(0, 150) {
        0 => "balkr-audio-0-symbolic",
        1..=33 => "balkr-audio-1-symbolic",
        34..=66 => "balkr-audio-2-symbolic",
        _ => "balkr-audio-3-symbolic",
    }
}

/// The battery at `capacity`, or the charging reading while it takes power.
/// The nearest quarter is drawn, so the icon reads the state rather than
/// repeating the number beside it.
pub fn battery(capacity: i32, charging: bool) -> &'static str {
    if charging {
        return BATTERY_CHARGING;
    }

    match capacity.clamp(0, 100) {
        0..=12 => "balkr-battery-0-symbolic",
        13..=37 => "balkr-battery-25-symbolic",
        38..=62 => "balkr-battery-50-symbolic",
        63..=87 => "balkr-battery-75-symbolic",
        _ => "balkr-battery-100-symbolic",
    }
}

/// Wi-Fi at `signal` percent: one arc is a weak link, three a strong one.
pub fn wifi(signal: i32) -> &'static str {
    match signal.clamp(0, 100) {
        0..=30 => "balkr-wifi-1-symbolic",
        31..=60 => "balkr-wifi-2-symbolic",
        _ => "balkr-wifi-3-symbolic",
    }
}

/// The power profile's own reading: a rocket for performance, a leaf for the
/// power saver, and the disc at half the daemon calls balanced.
///
/// Performance wears a rocket.  It used to wear a bolt, and a charging battery
/// used to as well; a bar can show both readings at once, so the charging mark
/// is now a plug and no bundled mark is a bolt at all.  The rocket keeps
/// performance fast without borrowing the battery's mark.
pub fn power_profile(profile: &str) -> &'static str {
    let profile = profile.trim().to_ascii_lowercase();

    if profile.contains("performance") {
        "balkr-power-profile-performance-symbolic"
    } else if profile.contains("power") && profile.contains("saver") {
        "balkr-power-profile-saver-symbolic"
    } else {
        "balkr-power-profile-balanced-symbolic"
    }
}

/// True for a name that is an icon rather than a glyph: the bar's own set, or
/// any symbolic name the desktop's icon theme answers.
///
/// `-symbolic` cannot be the name of a character, so a configuration that says
/// `#:icon "view-app-grid-symbolic"` gets the icon it asked for; a Nerd Font
/// glyph keeps the text path it always had.
pub fn is_icon_name(value: &str) -> bool {
    value.starts_with("balkr-") || value.ends_with("-symbolic")
}

/// How far the bundled set has got with this thread's display.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Installed {
    /// No display has been seen yet, or the theme has not been written.
    Pending,
    /// The theme is registered, and every name resolves to the bundled file.
    Ready,
    /// Every candidate directory refused the write; the bar draws without
    /// marks and does not try again on every module.
    Failed,
}

thread_local! {
    /// Whether the bundled set is registered with this thread's display.  A
    /// thread without one leaves the state pending, so a later call can finish
    /// the job once a display exists.
    static INSTALLED: Cell<Installed> = const { Cell::new(Installed::Pending) };
}

/// Make the bundled set the first answer for its names on the default display.
///
/// Idempotent, and cheap after the first call: the files are written only when
/// they are missing or stale, and a write that failed everywhere is remembered
/// so a bar of twenty modules does not print twenty failures.
pub fn install() {
    INSTALLED.with(|state| {
        if state.get() != Installed::Pending {
            return;
        }

        let Some(display) = gtk::gdk::Display::default() else {
            return;
        };

        let hash = format!("{:016x}", artwork_hash());
        let mut failure = None;

        for directory in icon_bases().into_iter().map(|base| base.join(&hash)) {
            match extract(&directory) {
                Ok(()) => {
                    gtk::IconTheme::for_display(&display).add_search_path(&directory);
                    state.set(Installed::Ready);

                    return;
                }
                Err(error) => failure = Some((directory, error)),
            }
        }

        if let Some((directory, error)) = failure {
            eprintln!(
                "balkr: icons: could not write {} ({error}); readings draw without icons",
                directory.display()
            );
        }

        state.set(Installed::Failed);
    });
}

/// An application's own icon: a theme name or an absolute file.  A desktop
/// entry can name an icon nobody installed, so a missing name or file wears the
/// bar's mark rather than GTK's broken-image glyph.
pub fn application(icon: Option<&str>) -> gtk::Image {
    install();

    let Some(icon) = icon else {
        return image(START);
    };

    if icon.starts_with('/') {
        let path = std::path::Path::new(icon);

        if !path.is_file() {
            return image(START);
        }

        let image = gtk::Image::from_file(path);

        image.set_pixel_size(SIZE);
        image.add_css_class("balkr-icon");

        return image;
    }

    if !has_icon(icon) {
        return image(START);
    }

    let image = gtk::Image::from_icon_name(icon);

    image.set_pixel_size(SIZE);
    image.add_css_class("balkr-icon");

    image
}

/// One bundled icon as a bar image, recoloured by the reading's CSS colour.
///
/// A name the display cannot find becomes an empty image, not GTK's
/// broken-image circle: a reading without its mark is quieter than a bar full
/// of errors, and a sandbox that refuses the theme still draws the numbers.
pub fn image(name: &str) -> gtk::Image {
    let image = gtk::Image::new();

    image.set_pixel_size(SIZE);
    image.set_valign(gtk::Align::Center);
    image.add_css_class("balkr-icon");

    show(&image, name);

    image
}

/// Point `image` at `name`, or leave it blank and hidden when the theme cannot
/// find it.  `GtkImage` would otherwise paint its missing-image mark, which is
/// exactly the visible failure this set exists to avoid.
pub fn show(image: &gtk::Image, name: &str) {
    install();

    let found = has_icon(name);

    image.set_icon_name(if found { Some(name) } else { None });
    image.set_visible(found);
}

/// Whether the display's theme (including the extracted set) knows `name`.
pub fn has_icon(name: &str) -> bool {
    gtk::gdk::Display::default()
        .is_some_and(|display| gtk::IconTheme::for_display(&display).has_icon(name))
}

/// The places the theme may be written, best first.  The runtime directory is
/// the session's own; a sandbox can make it read-only, so the cache is the next
/// answer and the temporary directory the last.
fn icon_bases() -> Vec<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(|value| PathBuf::from(value).join("balkr/icons"));
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .filter(|value| !value.is_empty())
        .map(|value| PathBuf::from(value).join("balkr/icons"))
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|value| PathBuf::from(value).join(".cache/balkr/icons"))
        });
    let fallback = std::env::temp_dir().join("balkr/icons");

    bases(runtime, cache, fallback)
}

/// `runtime`, `cache` and `fallback`, in that order, without a duplicate.
fn bases(runtime: Option<PathBuf>, cache: Option<PathBuf>, fallback: PathBuf) -> Vec<PathBuf> {
    let mut bases = Vec::new();

    for base in [runtime, cache, Some(fallback)].into_iter().flatten() {
        if !bases.contains(&base) {
            bases.push(base);
        }
    }

    bases
}

/// FNV-1a over every name and its bytes: cheap, stable, and enough to tell one
/// build's artwork from another's.
fn artwork_hash() -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;

    for (name, bytes) in BUNDLED {
        for byte in name.as_bytes().iter().chain(bytes.iter()) {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    hash
}

/// Write the set into `directory` as a `hicolor` icon theme.
///
/// A file already holding these bytes is left alone: the extraction usually
/// happens once per build, not once per run.
fn extract(directory: &Path) -> std::io::Result<()> {
    let apps = directory.join("hicolor/scalable/apps");

    std::fs::create_dir_all(&apps)?;

    for (name, bytes) in BUNDLED {
        let path = apps.join(format!("{name}.svg"));

        if std::fs::read(&path).ok().as_deref() == Some(*bytes) {
            continue;
        }

        let temporary = apps.join(format!(".{name}.svg.tmp"));

        std::fs::write(&temporary, bytes)?;
        std::fs::rename(&temporary, &path)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_name_is_in_the_set() {
        for name in [
            START,
            CPU,
            MEMORY,
            DISK,
            TEMPERATURE,
            BACKLIGHT,
            AUDIO,
            AUDIO_MUTED,
            BLUETOOTH,
            BLUETOOTH_OFF,
            WIFI_OFF,
            ETHERNET,
            CAPS_LOCK,
            LANGUAGE,
            CLOCK,
            INHIBIT,
            BATTERY_CHARGING,
            MPRIS_PLAY,
            MPRIS_PAUSE,
            MPRIS_STOP,
            MPRIS_PREVIOUS,
            MPRIS_NEXT,
            SEARCH,
            SETTINGS,
            SYSTEM_SETTINGS,
            ABOUT,
            HOME,
            TERMINAL,
            SYSTEM_MONITOR,
            SOFTWARE,
            LOCK,
            SLEEP,
            RESTART,
            SHUT_DOWN,
            LOG_OUT,
            WIDGETS,
            NIGHT_LIGHT,
            NOTIFICATIONS,
            WALLPAPER,
            GPS,
            WWAN,
            JACK,
            CAVA,
            MPD,
            CAMERA,
            MICROPHONE,
            SCREEN_SHARE,
            GAMEMODE,
            WARNING,
            CHEVRON_DOWN,
            CHEVRON_UP,
            CHEVRON_LEFT,
            CHEVRON_RIGHT,
        ] {
            assert!(
                BUNDLED.iter().any(|(bundled, _)| *bundled == name),
                "{name} is named but not bundled"
            );
        }
    }

    #[test]
    fn the_set_is_extracted_as_a_hicolor_theme() {
        // A GTK icon theme is a directory tree: `hicolor/scalable/apps` is
        // where GTK looks for a vector the current theme does not own.  The
        // display's own lookup needs a running GTK, which a test binary has
        // no display for; this pins the half the bar owns.
        let directory = tempfile::tempdir().expect("temp dir");
        let apps = directory.path().join("hicolor/scalable/apps");

        extract(directory.path()).expect("extract");

        for (name, bytes) in BUNDLED {
            let path = apps.join(format!("{name}.svg"));

            assert_eq!(
                std::fs::read(&path).expect("extracted icon"),
                *bytes,
                "{name}"
            );
        }
    }

    #[test]
    fn a_stale_extraction_is_replaced() {
        let directory = tempfile::tempdir().expect("temp dir");
        let (name, bytes) = BUNDLED[0];
        let path = directory
            .path()
            .join("hicolor/scalable/apps")
            .join(format!("{name}.svg"));

        std::fs::create_dir_all(path.parent().expect("directory")).expect("create");
        std::fs::write(&path, b"<svg>the previous build's artwork</svg>").expect("write");

        extract(directory.path()).expect("extract");

        assert_eq!(std::fs::read(&path).expect("icon"), *bytes);
    }

    #[test]
    fn the_theme_falls_back_from_the_runtime_directory_to_the_cache() {
        let runtime = PathBuf::from("/run/user/1000/balkr/icons");
        let cache = PathBuf::from("/home/me/.cache/balkr/icons");
        let temp = PathBuf::from("/tmp/balkr/icons");

        assert_eq!(
            bases(Some(runtime.clone()), Some(cache.clone()), temp.clone()),
            vec![runtime.clone(), cache.clone(), temp.clone()]
        );
        assert_eq!(
            bases(None, Some(cache.clone()), temp.clone()),
            vec![cache, temp.clone()]
        );
        assert_eq!(
            bases(Some(temp.clone()), Some(temp.clone()), temp.clone()),
            vec![temp]
        );
    }

    #[test]
    fn an_installation_into_a_file_is_an_error() {
        let directory = tempfile::tempdir().expect("temp dir");
        let file = directory.path().join("not-a-directory");

        std::fs::write(&file, b"<svg/>").expect("write");

        assert!(extract(&file).is_err());
    }

    #[test]
    fn the_artwork_is_a_filled_silhouette() {
        // GTK's symbolic path paints fills: a stroke is dropped or flattened,
        // and a `fill="none"` shape is painted solid.  The set is drawn for
        // that pipeline, and this keeps a future edit from reintroducing line
        // art that renders as a blot.
        for (name, bytes) in BUNDLED {
            let svg = std::str::from_utf8(bytes).expect("utf-8");

            assert!(svg.starts_with("<svg "), "{name} is not an SVG");
            assert!(
                svg.contains("viewBox=\"0 0 16 16\""),
                "{name} is not on the 16 grid"
            );
            assert!(
                !svg.contains("fill=\"none\""),
                "{name} leans on fill=\"none\""
            );
            assert!(!svg.contains("stroke="), "{name} leans on a stroke");
            assert!(
                name.ends_with("-symbolic"),
                "{name} would not be recoloured by GTK"
            );
            assert!(
                !svg.contains("<text") && !svg.contains("font-family"),
                "{name} draws a glyph instead of a shape"
            );
        }
    }

    #[test]
    fn every_mark_is_drawn_once() {
        let mut seen = std::collections::HashMap::<Vec<u8>, &str>::new();

        for (name, bytes) in BUNDLED {
            if let Some(other) = seen.insert(bytes.to_vec(), name) {
                panic!("{name} and {other} are the same artwork");
            }
        }
    }

    #[test]
    fn a_charging_battery_and_a_performance_profile_do_not_wear_one_mark() {
        let charging = artwork(BATTERY_CHARGING);
        let performance = artwork(power_profile("performance"));

        assert_ne!(charging, performance, "the two readings share a mark");
        assert!(
            !charging.contains("M9.30 1.70L4.20 8.90"),
            "the charging mark is still the old lightning bolt"
        );
        assert!(
            !performance.contains("M9.30 1.70L4.20 8.90"),
            "the performance mark is still the old lightning bolt"
        );
        assert_eq!(battery(3, true), BATTERY_CHARGING);
    }

    #[test]
    fn no_bundled_mark_is_a_lightning_bolt() {
        // The bolt the charging battery and performance profile once shared.
        // It must not come back into any mark: a charging battery now wears a
        // plug, and the performance profile a rocket.
        for (name, bytes) in BUNDLED {
            let svg = String::from_utf8(bytes.to_vec()).expect("utf-8");
            assert!(
                !svg.contains("M9.30 1.70L4.20 8.90"),
                "{name} draws the retired lightning bolt"
            );
        }
    }

    #[test]
    fn every_mark_is_drawn_inside_the_grid() {
        // Each mark is centred on its own ink inside a 16-unit box.  A mark
        // that reaches the edge has its cap clipped once GTK paints it at
        // 16 px, so no painted point may sit within half a unit of the edge.
        for (name, bytes) in BUNDLED {
            let svg = std::str::from_utf8(bytes).expect("utf-8");
            let points = coordinates(svg);

            assert!(!points.is_empty(), "{name} paints nothing");

            for (x, y) in points {
                assert!(
                    (0.5..=15.5).contains(&x) && (0.5..=15.5).contains(&y),
                    "{name} paints ({x}, {y}) outside its margin"
                );
            }
        }
    }

    #[test]
    fn a_level_family_keeps_its_speaker_still() {
        // The speaker is the first subpath of every audio mark and the waves
        // are added after it.  A level that moved the speaker would make the
        // bar jump every time the volume changed.
        let quiet = artwork(audio(0, false));

        for name in [
            audio(20, false),
            audio(50, false),
            audio(100, false),
            AUDIO_MUTED,
        ] {
            assert!(
                artwork(name).starts_with(&quiet),
                "{name} does not draw the speaker where silence draws it"
            );
        }
    }

    #[test]
    fn a_level_family_keeps_its_shell_and_its_fan_still() {
        // A battery is its shell and its cap, then its fill; a Wi-Fi mark is its
        // dot, then its arcs.  A level that redrew the shell or the dot would
        // make the bar jump every time the number changed.
        let empty = artwork(battery(0, false));

        for name in [
            battery(30, false),
            battery(50, false),
            battery(80, false),
            battery(100, false),
        ] {
            assert!(
                artwork(name).starts_with(&empty),
                "{name} does not draw the shell where an empty battery draws it"
            );
        }

        let weak = artwork(wifi(10));

        for name in [wifi(50), wifi(90)] {
            assert!(
                artwork(name).starts_with(&weak),
                "{name} does not draw the fan where a weak signal draws it"
            );
        }
    }

    /// The path data of a bundled mark, subpath by subpath in draw order.
    fn artwork(name: &str) -> String {
        let (_, bytes) = BUNDLED
            .iter()
            .find(|(candidate, _)| *candidate == name)
            .expect("bundled mark");
        let svg = std::str::from_utf8(bytes).expect("utf-8");

        paths(svg).join("")
    }

    /// Every `d` attribute in an SVG, in document order.
    fn paths(svg: &str) -> Vec<&str> {
        let mut found = Vec::new();
        let mut rest = svg;

        while let Some(start) = rest.find("d=\"") {
            let after = &rest[start + 3..];
            let Some(end) = after.find('"') else {
                break;
            };

            found.push(&after[..end]);
            rest = &after[end..];
        }

        found
    }

    /// Every point a mark paints.  The artwork is written with absolute `M`,
    /// `L` and `A` commands only, so a small reader is enough: an `A` carries
    /// two radii, a rotation, two flags and then its end point.
    fn coordinates(svg: &str) -> Vec<(f64, f64)> {
        let mut points = Vec::new();

        for path in paths(svg) {
            let mut commands: Vec<(char, Vec<f64>)> = Vec::new();
            let mut number = String::new();

            for character in path.chars() {
                if character.is_ascii_alphabetic() {
                    flush(&mut number, &mut commands);
                    commands.push((character, Vec::new()));
                } else if character.is_ascii_digit() || character == '.' || character == '-' {
                    number.push(character);
                } else {
                    flush(&mut number, &mut commands);
                }
            }

            flush(&mut number, &mut commands);

            for (command, values) in commands {
                let ends = match command {
                    'M' | 'L' => values.chunks(2).map(|pair| (pair[0], pair[1])).collect(),
                    'A' => values
                        .chunks(7)
                        .filter(|arc| arc.len() == 7)
                        .map(|arc| (arc[5], arc[6]))
                        .collect(),
                    _ => Vec::new(),
                };

                points.extend(ends);
            }
        }

        points
    }

    /// Hand the number being read to the command before it.
    fn flush(number: &mut String, commands: &mut [(char, Vec<f64>)]) {
        if number.is_empty() {
            return;
        }

        if let Some((_, values)) = commands.last_mut()
            && let Ok(value) = number.parse::<f64>()
        {
            values.push(value);
        }

        number.clear();
    }

    #[test]
    fn a_level_is_the_nearest_icon_the_set_has() {
        assert_eq!(audio(0, false), "balkr-audio-0-symbolic");
        assert_eq!(audio(20, false), "balkr-audio-1-symbolic");
        assert_eq!(audio(50, false), "balkr-audio-2-symbolic");
        assert_eq!(audio(100, false), "balkr-audio-3-symbolic");
        assert_eq!(audio(70, true), AUDIO_MUTED);

        assert_eq!(battery(0, false), "balkr-battery-0-symbolic");
        assert_eq!(battery(30, false), "balkr-battery-25-symbolic");
        assert_eq!(battery(50, false), "balkr-battery-50-symbolic");
        assert_eq!(battery(80, false), "balkr-battery-75-symbolic");
        assert_eq!(battery(100, false), "balkr-battery-100-symbolic");
        assert_eq!(battery(3, true), BATTERY_CHARGING);

        assert_eq!(wifi(10), "balkr-wifi-1-symbolic");
        assert_eq!(wifi(50), "balkr-wifi-2-symbolic");
        assert_eq!(wifi(90), "balkr-wifi-3-symbolic");

        assert_eq!(
            power_profile("performance"),
            "balkr-power-profile-performance-symbolic"
        );
        assert_eq!(
            power_profile("power-saver"),
            "balkr-power-profile-saver-symbolic"
        );
        assert_eq!(
            power_profile("balanced"),
            "balkr-power-profile-balanced-symbolic"
        );
        assert_eq!(
            power_profile("something new"),
            "balkr-power-profile-balanced-symbolic"
        );
    }

    #[test]
    fn an_icon_name_is_told_from_a_glyph() {
        assert!(is_icon_name("balkr-audio-2-symbolic"));
        assert!(is_icon_name("view-app-grid-symbolic"));
        assert!(!is_icon_name("view-app-grid"));
        assert!(!is_icon_name("\u{f028}"));
    }
}
