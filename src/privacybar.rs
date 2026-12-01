// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The privacy reading: a camera, a microphone or a screen in use.
//!
//! There is no single daemon that owns this answer on Linux, so the reading is
//! assembled from the three places the session already publishes:
//!
//! - a camera is a process holding a `/dev/video*` file open, read from `/proc`;
//! - a microphone is a PulseAudio/PipeWire recording stream (`pactl`);
//! - a screen share is a PipeWire `Stream/Input/Video` node (`pw-cli`).
//!
//! Each kind is a bundled mark that appears only while it is in use, and the
//! tooltip names the programs.  A screen share is the least exact of the three:
//! PipeWire calls a camera consumer a video input too, so an application that
//! reads its camera through PipeWire is named as a video input.  The answer is
//! still the useful one -- something is looking or listening -- and the module
//! never claims to know which window is doing it.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::{self, TryRecvError};
use std::time::Duration;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::a11y;
use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::icons;
use crate::modules::ModuleContext;
use crate::sources;

pub const COMMAND: &str = "printf '%s\\n' '##pactl'; \
     pactl list source-outputs 2>/dev/null; \
     printf '%s\\n' '##pipewire'; \
     pw-cli ls Node 2>/dev/null";
pub const DEFAULT_INTERVAL_SECONDS: u32 = 5;
const MIC_CLASS: &str = "Stream/Input/Audio";
const SCREEN_CLASS: &str = "Stream/Input/Video";

/// The capture streams a session has published through PulseAudio and
/// PipeWire.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Media {
    pub microphones: Vec<String>,
    pub screens: Vec<String>,
}

impl Media {
    fn add_microphone(&mut self, name: &str) {
        push_unique(&mut self.microphones, name);
    }

    fn add_screen(&mut self, name: &str) {
        push_unique(&mut self.screens, name);
    }
}

/// The camera users found in `/proc`, by process name.
pub fn camera_users() -> Vec<String> {
    camera_users_in(Path::new("/proc"))
}

/// [`camera_users`] over another root, so the scan can be reasoned about
/// without depending on this machine's cameras.
pub fn camera_users_in(root: &Path) -> Vec<String> {
    let mut names = BTreeSet::new();
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };

    for entry in entries.flatten() {
        let pid = entry.file_name().to_string_lossy().into_owned();

        if pid.is_empty() || !pid.chars().all(|character| character.is_ascii_digit()) {
            continue;
        }

        let Ok(descriptors) = fs::read_dir(root.join(&pid).join("fd")) else {
            continue;
        };

        for descriptor in descriptors.flatten() {
            let Ok(target) = fs::read_link(descriptor.path()) else {
                continue;
            };

            if target.to_string_lossy().starts_with("/dev/video") {
                names.insert(process_name(root, &pid));

                break;
            }
        }
    }

    names.into_iter().collect()
}

fn process_name(root: &Path, pid: &str) -> String {
    let comm = fs::read_to_string(root.join(pid).join("comm"))
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty());

    if let Some(comm) = comm {
        return comm;
    }

    fs::read_link(root.join(pid).join("exe"))
        .ok()
        .and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| format!("pid {pid}"))
}

/// Read the two `pactl`/`pw-cli` sections of [`COMMAND`]'s output.
pub fn parse_media(text: &str) -> Media {
    let mut media = Media::default();
    let mut section = "";
    let mut class = String::new();
    let mut application = String::new();

    for line in text.lines() {
        match line.trim() {
            "##pactl" => {
                section = "pactl";

                continue;
            }
            "##pipewire" => {
                section = "pipewire";
                class.clear();
                application.clear();

                continue;
            }
            _ => {}
        }

        match section {
            "pactl" => {
                if let Some(name) = property(line, "application.name") {
                    media.add_microphone(&name);
                }
            }
            "pipewire" => {
                let trimmed = line.trim_start();

                if trimmed.starts_with("id ") && line.contains("PipeWire:Interface:Node") {
                    classify(&mut media, &class, &application);
                    class.clear();
                    application.clear();

                    continue;
                }

                if let Some(value) = property(line, "media.class") {
                    class = value;
                }

                if let Some(value) =
                    property(line, "application.name").or_else(|| property(line, "node.name"))
                {
                    application = value;
                }
            }
            _ => {}
        }
    }

    classify(&mut media, &class, &application);

    media
}

fn classify(media: &mut Media, class: &str, application: &str) {
    if application.is_empty() {
        return;
    }

    match class {
        MIC_CLASS => media.add_microphone(application),
        SCREEN_CLASS => media.add_screen(application),
        _ => {}
    }
}

/// `application.name = "Firefox"` as `Firefox`.  A property without quotes is
/// read to the end of the line, because `pw-cli` prints both forms.
fn property(line: &str, key: &str) -> Option<String> {
    let trimmed = line.trim();
    let rest = trimmed
        .strip_prefix(key)?
        .trim_start()
        .strip_prefix('=')?
        .trim();

    let value = match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().unwrap_or_default(),
        None => rest,
    };
    let value = value.trim();

    (!value.is_empty()).then(|| value.to_owned())
}

fn push_unique(values: &mut Vec<String>, value: &str) {
    if !values.iter().any(|seen| seen == value) {
        values.push(value.to_owned());
    }
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let module = module.clone();
    let (root, host) = ModuleHost::new(
        &module,
        DEFAULT_INTERVAL_SECONDS,
        context.spacing,
        context.icon_font.as_deref(),
    );
    let camera = icons::image(icons::CAMERA);
    let microphone = icons::image(icons::MICROPHONE);
    let screen = icons::image(icons::SCREEN_SHARE);

    for image in [&camera, &microphone, &screen] {
        image.set_visible(false);
        root.append(image);
    }

    let cameras = Rc::new(RefCell::new(Vec::new()));
    let media = Rc::new(RefCell::new(Media::default()));
    let scanning = Rc::new(Cell::new(false));
    let polling = Rc::new(RefCell::new(None));

    root.connect_destroy({
        let polling = Rc::clone(&polling);

        move |_| {
            if let Some(source) = polling.borrow_mut().take() {
                sources::remove(source);
            }
        }
    });

    host.start({
        let cameras = Rc::clone(&cameras);
        let media = Rc::clone(&media);
        let scanning = Rc::clone(&scanning);
        let polling = Rc::clone(&polling);
        let camera = camera.clone();
        let microphone = microphone.clone();
        let screen = screen.clone();

        move |host| {
            update(
                &module,
                host,
                &camera,
                &microphone,
                &screen,
                &cameras,
                &media,
                &scanning,
                &polling,
            )
        }
    });

    Some(root)
}

#[allow(clippy::too_many_arguments)]
fn update(
    module: &ModuleSpec,
    host: &ModuleHost,
    camera: &gtk::Image,
    microphone: &gtk::Image,
    screen: &gtk::Image,
    cameras: &Rc<RefCell<Vec<String>>>,
    media: &Rc<RefCell<Media>>,
    scanning: &Rc<Cell<bool>>,
    polling: &Rc<RefCell<Option<gtk::glib::SourceId>>>,
) {
    let callback_host = host.clone();
    let module_for_paint = module.clone();
    let camera_for_paint = camera.clone();
    let microphone_for_paint = microphone.clone();
    let screen_for_paint = screen.clone();
    let cameras_for_paint = Rc::clone(cameras);
    let media_for_paint = Rc::clone(media);
    let media_for_command = Rc::clone(media);

    scan_cameras(
        host, module, camera, microphone, screen, cameras, media, scanning, polling,
    );

    host.run_command(COMMAND, move |text| {
        let parsed = text.as_deref().map(parse_media).unwrap_or_default();

        *media_for_command.borrow_mut() = parsed;

        paint(
            &module_for_paint,
            &callback_host,
            &camera_for_paint,
            &microphone_for_paint,
            &screen_for_paint,
            &cameras_for_paint,
            &media_for_paint,
        );
    });
}

/// The `/proc` scan walks every process's descriptors, so it runs on a worker
/// and its answer arrives on the main loop.  The command above is already
/// asynchronous; the two halves are painted together whenever either lands.
#[allow(clippy::too_many_arguments)]
fn scan_cameras(
    host: &ModuleHost,
    module: &ModuleSpec,
    camera: &gtk::Image,
    microphone: &gtk::Image,
    screen: &gtk::Image,
    cameras: &Rc<RefCell<Vec<String>>>,
    media: &Rc<RefCell<Media>>,
    scanning: &Rc<Cell<bool>>,
    polling: &Rc<RefCell<Option<gtk::glib::SourceId>>>,
) {
    if scanning.replace(true) {
        return;
    }

    let (sender, receiver) = mpsc::channel();

    std::thread::spawn(move || {
        let _ = sender.send(camera_users());
    });

    let host = host.downgrade();
    let module = module.clone();
    let camera = camera.clone();
    let microphone = microphone.clone();
    let screen = screen.clone();
    let cameras = Rc::clone(cameras);
    let media = Rc::clone(media);
    let scanning = Rc::clone(scanning);

    let source = gtk::glib::timeout_add_local(Duration::from_millis(50), move || {
        match receiver.try_recv() {
            Ok(found) => {
                *cameras.borrow_mut() = found;
                scanning.set(false);

                if let Some(host) = host.upgrade() {
                    paint(
                        &module,
                        &host,
                        &camera,
                        &microphone,
                        &screen,
                        &cameras,
                        &media,
                    );
                }

                gtk::glib::ControlFlow::Break
            }
            Err(TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
            Err(TryRecvError::Disconnected) => {
                scanning.set(false);

                gtk::glib::ControlFlow::Break
            }
        }
    });

    *polling.borrow_mut() = Some(source);
}

fn paint(
    module: &ModuleSpec,
    host: &ModuleHost,
    camera: &gtk::Image,
    microphone: &gtk::Image,
    screen: &gtk::Image,
    cameras: &Rc<RefCell<Vec<String>>>,
    media: &Rc<RefCell<Media>>,
) {
    let show_off = module.boolean("show-off?").unwrap_or(false);
    let cameras = cameras.borrow().clone();
    let microphones = media.borrow().microphones.clone();
    let screens = media.borrow().screens.clone();
    let active = !cameras.is_empty() || !microphones.is_empty() || !screens.is_empty();

    camera.set_visible(!cameras.is_empty());
    microphone.set_visible(!microphones.is_empty());
    screen.set_visible(!screens.is_empty());

    host.remove_class("active");
    host.remove_class("camera");
    host.remove_class("microphone");
    host.remove_class("screen");

    if !active && !show_off {
        host.set_visible(false);

        return;
    }

    host.set_visible(true);

    if active {
        host.add_class("active");
    }

    if !cameras.is_empty() {
        host.add_class("camera");
    }

    if !microphones.is_empty() {
        host.add_class("microphone");
    }

    if !screens.is_empty() {
        host.add_class("screen");
    }

    let mut lines = Vec::new();

    if !cameras.is_empty() {
        lines.push(format!("Camera: {}", cameras.join(", ")));
    }

    if !microphones.is_empty() {
        lines.push(format!("Microphone: {}", microphones.join(", ")));
    }

    if !screens.is_empty() {
        lines.push(format!("Screen: {}", screens.join(", ")));
    }

    if lines.is_empty() {
        lines.push("No camera, microphone or screen is in use".to_owned());
    }

    let tooltip = lines.join("\n");
    let tooltip = host.settings().tooltip.as_deref().unwrap_or(&tooltip);
    let summary = if active { "in use" } else { "idle" };

    if let Some(root) = host.root() {
        a11y::describe(
            &root,
            "privacy",
            &format!("privacy {summary}"),
            Some(tooltip),
            host.settings().actions.has_clicks(),
        );
    }

    host.set_tooltip(tooltip);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pulse_recording_stream_is_a_microphone() {
        let text = "##pactl\n\
                    Stream #0\n\
                    \tProperties:\n\
                    \t\tapplication.name = \"Firefox\"\n\
                    \t\tmedia.name = \"AudioStream\"\n\
                    ##pipewire\n";

        let media = parse_media(text);

        assert_eq!(media.microphones, vec!["Firefox"]);
        assert!(media.screens.is_empty());
    }

    #[test]
    fn pipewire_nodes_are_classified_by_their_media_class() {
        let text = "##pipewire\n\
                    id 42, type PipeWire:Interface:Node/3\n\
                    \tmedia.class = \"Stream/Input/Video\"\n\
                    \tapplication.name = \"xdg-desktop-portal-gnome\"\n\
                    id 43, type PipeWire:Interface:Node/3\n\
                    \tmedia.class = \"Stream/Input/Audio\"\n\
                    \tapplication.name = \"Firefox\"\n\
                    id 44, type PipeWire:Interface:Node/3\n\
                    \tmedia.class = \"Stream/Output/Audio\"\n\
                    \tapplication.name = \"Music\"\n";

        let media = parse_media(text);

        assert_eq!(media.microphones, vec!["Firefox"]);
        assert_eq!(media.screens, vec!["xdg-desktop-portal-gnome"]);
    }

    #[test]
    fn a_stream_named_twice_is_named_once() {
        let text = "##pactl\n\
                    \tapplication.name = \"Firefox\"\n\
                    \tapplication.name = \"Firefox\"\n\
                    ##pipewire\n\
                    id 43, type PipeWire:Interface:Node/3\n\
                    \tmedia.class = \"Stream/Input/Audio\"\n\
                    \tapplication.name = \"Firefox\"\n";

        assert_eq!(parse_media(text).microphones, vec!["Firefox"]);
    }

    #[test]
    fn a_property_is_read_with_or_without_quotes() {
        assert_eq!(
            property("\tapplication.name = \"Firefox\"", "application.name"),
            Some("Firefox".to_owned())
        );
        assert_eq!(
            property("  node.name = alsa_output.pci-0000_00_1f.3", "node.name"),
            Some("alsa_output.pci-0000_00_1f.3".to_owned())
        );
        assert_eq!(
            property("application.name = \"\"", "application.name"),
            None
        );
        assert_eq!(property("other = \"x\"", "application.name"), None);
    }

    #[test]
    fn a_missing_proc_root_is_an_empty_scan() {
        assert!(camera_users_in(Path::new("/nonexistent")).is_empty());
    }
}
