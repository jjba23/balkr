// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The Cava reading: the audio visualizer, drawn as bars on the bar.
//!
//! Cava writes its frames to standard output when it is told to.  This module
//! writes a small private configuration, starts one `cava` for the reading,
//! and reads its `;`-separated frame from a thread: the GTK main loop only ever
//! copies the newest frame and paints it, so a visualizer cannot stall the bar.
//! The bars take the widget's CSS colour, like every bundled mark, and the
//! process lives exactly as long as the widget does.
//!
//! `#:bars` and `#:framerate` are the visualizer's shape; `#:height` caps its
//! height in pixels (the bar's own height is the default).

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::time::Duration;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::a11y;
use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::modules::ModuleContext;
use crate::sources;

pub const DEFAULT_BARS: i64 = 8;
pub const DEFAULT_FRAMERATE: i64 = 30;
const MAX_BARS: i64 = 64;
const MAX_FRAMERATE: i64 = 120;
const ASCII_MAX_RANGE: i64 = 100;

/// One frame of Cava's ASCII output (`12;80;31;0;…`) as 0…100 values.
pub fn frame(text: &str) -> Vec<u8> {
    text.trim()
        .split(';')
        .filter_map(|value| value.trim().parse::<u8>().ok())
        .map(|value| value.min(100))
        .take(MAX_BARS as usize)
        .collect()
}

/// The private configuration Cava is started with.  Raw ASCII on stdout is the
/// one output that needs no library and no terminal.
pub fn config(bars: i64, framerate: i64) -> String {
    let bars = bars.clamp(1, MAX_BARS);
    let framerate = framerate.clamp(1, MAX_FRAMERATE);

    format!(
        "[general]\n\
         bars = {bars}\n\
         framerate = {framerate}\n\
         \n\
         [output]\n\
         method = raw\n\
         raw_target = /dev/stdout\n\
         data_format = ascii\n\
         ascii_max_range = {ASCII_MAX_RANGE}\n\
         bar_delimiter = 59\n\
         frame_delimiter = 10\n"
    )
}

/// A file name that cannot collide with another bar's visualizer.
fn config_path() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("cava-{}-{serial}.conf", std::process::id());
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .map(|path| path.join("balkr"))
        .unwrap_or_else(std::env::temp_dir);

    let _ = std::fs::create_dir_all(&base);

    base.join(name)
}

pub fn module(module: &ModuleSpec, context: &ModuleContext) -> Option<gtk::Box> {
    let bars = module
        .integer("bars")
        .unwrap_or(DEFAULT_BARS)
        .clamp(1, MAX_BARS) as usize;
    let framerate = module
        .integer("framerate")
        .unwrap_or(DEFAULT_FRAMERATE)
        .clamp(1, MAX_FRAMERATE);
    let (root, host) = ModuleHost::new(module, 0, context.spacing, context.icon_font.as_deref());
    let area = gtk::DrawingArea::new();

    area.add_css_class("whelk-cava");
    area.set_valign(gtk::Align::Center);
    area.set_content_width((bars as i32 * 4).max(8));
    area.set_content_height(
        module
            .integer("height")
            .map(|height| height.clamp(6, 256) as i32)
            .unwrap_or_else(|| (context.bar.height - 8).clamp(8, 48)),
    );
    root.append(&area);

    let frames = Rc::new(RefCell::new(Vec::<u8>::new()));
    let draw_frames = Rc::clone(&frames);

    area.set_draw_func(move |area, context, width, height| {
        draw(area, context, width, height, &draw_frames.borrow())
    });

    let path = config_path();

    if std::fs::write(&path, config(bars as i64, framerate)).is_err() {
        eprintln!(
            "balkr: cava: could not write {}; the reading is left out",
            path.display()
        );

        return None;
    }

    let mut child = match Command::new("cava")
        .arg("-p")
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            eprintln!("balkr: cava: could not start cava ({error}); the reading is left out");
            let _ = std::fs::remove_file(&path);

            return None;
        }
    };
    let stdout = child.stdout.take();
    let child = Rc::new(RefCell::new(Some(child)));
    let (sender, receiver) = sync_channel::<Vec<u8>>(1);

    if let Some(stdout) = stdout {
        std::thread::spawn(move || read_frames(stdout, sender));
    }

    let source = Rc::new(RefCell::new(Some(gtk::glib::timeout_add_local(
        Duration::from_millis((1000 / framerate.max(1) as u64).max(16)),
        {
            let frames = Rc::clone(&frames);

            move || {
                let mut latest = None;

                while let Ok(frame) = receiver.try_recv() {
                    latest = Some(frame);
                }

                if let Some(frame) = latest {
                    *frames.borrow_mut() = frame;
                    area.queue_draw();
                }

                gtk::glib::ControlFlow::Continue
            }
        },
    ))));

    {
        let frames_draw = Rc::clone(&frames);

        root.connect_destroy(move |_| {
            if let Some(source) = source.borrow_mut().take() {
                sources::remove(source);
            }
            frames_draw.borrow_mut().clear();

            if let Some(mut child) = child.borrow_mut().take() {
                let _ = child.kill();
                let _ = child.wait();
            }

            let _ = std::fs::remove_file(&path);
        });
    }

    a11y::describe(
        &root,
        "cava",
        "audio visualizer",
        host.settings().tooltip.as_deref(),
        host.settings().actions.has_clicks(),
    );

    if let Some(tooltip) = host.settings().tooltip.as_deref() {
        host.set_tooltip(tooltip);
    }

    Some(root)
}

/// Copy Cava's frames into the latest-frame slot, dropping a frame the painter
/// has not taken yet rather than growing a queue nobody reads.
fn read_frames(stdout: std::process::ChildStdout, sender: SyncSender<Vec<u8>>) {
    let reader = BufReader::new(stdout);

    for line in reader.lines() {
        let Ok(line) = line else {
            return;
        };
        let frame = frame(&line);

        if frame.is_empty() {
            continue;
        }

        match sender.try_send(frame) {
            Ok(()) | Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Disconnected(_)) => return,
        }
    }
}

fn draw(
    area: &gtk::DrawingArea,
    context: &gtk::cairo::Context,
    width: i32,
    height: i32,
    frame: &[u8],
) {
    let color = area.color();
    let width = width.max(1) as f64;
    let height = height.max(1) as f64;
    let count = frame.len().max(1);
    let gap = if count > 1 { 1.5 } else { 0.0 };
    let bar_width = ((width - gap * (count as f64 - 1.0)) / count as f64).max(1.0);

    context.set_source_rgba(
        color.red() as f64,
        color.green() as f64,
        color.blue() as f64,
        f64::from(color.alpha()).max(0.85),
    );

    for (index, level) in frame.iter().enumerate() {
        let level = f64::from(*level).clamp(0.0, 100.0) / 100.0;
        let bar_height = ((height - 1.0) * level).max(2.0);
        let x = index as f64 * (bar_width + gap);
        let y = height - bar_height;

        rounded_bar(context, x, y, bar_width, bar_height);
        let _ = context.fill();
    }
}

/// A bar with a rounded top, drawn the way a meter mark looks rather than a
/// rectangle with four square corners.
fn rounded_bar(context: &gtk::cairo::Context, x: f64, y: f64, width: f64, height: f64) {
    let radius = (width / 2.0).min(height / 2.0);

    context.new_sub_path();
    context.arc(
        x + width - radius,
        y + radius,
        radius,
        -std::f64::consts::FRAC_PI_2,
        0.0,
    );
    context.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        std::f64::consts::FRAC_PI_2,
    );
    context.arc(
        x + radius,
        y + height - radius,
        radius,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    context.arc(
        x + radius,
        y + radius,
        radius,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    context.close_path();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_a_row_of_levels() {
        assert_eq!(frame("0;50;100"), vec![0, 50, 100]);
        assert_eq!(frame(" 12 ; 34 ; 250 \n"), vec![12, 34, 100]);
        assert!(frame("\n").is_empty());
        assert!(frame("garbage").is_empty());
        assert_eq!(frame("garbage;1"), vec![1]);
    }

    #[test]
    fn the_configuration_asks_for_raw_ascii_on_stdout() {
        let text = config(12, 60);

        assert!(text.contains("bars = 12"));
        assert!(text.contains("framerate = 60"));
        assert!(text.contains("method = raw"));
        assert!(text.contains("raw_target = /dev/stdout"));
        assert!(text.contains("data_format = ascii"));
        assert!(text.contains("bar_delimiter = 59"));
        assert!(text.contains("frame_delimiter = 10"));
    }

    #[test]
    fn a_frame_is_bounded_by_the_drawing() {
        assert_eq!(config(0, 0).lines().nth(1), Some("bars = 1"));
        assert_eq!(config(1000, 1000).lines().nth(1), Some("bars = 64"));
        assert_eq!(config(1000, 1000).lines().nth(2), Some("framerate = 120"));
    }
}
