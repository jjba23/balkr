// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The JACK reading: whether the audio server is up, how hard it is working and
//! how many buffers it has dropped.
//!
//! `jack_control` speaks only to JACKDBus and cannot answer the load or the
//! xrun count; `jack_cpu_load` is a separate package.  The numbers themselves
//! live in `libjack`, the client library every JACK implementation installs
//! (JACK 1, JACK 2 and PipeWire's JACK compatibility), so this module opens a
//! client through it and asks the server.  The library is loaded with `dlopen`
//! and never unloaded, so a machine without JACK simply has no reading rather
//! than a build dependency or a missing-binary diagnostic.
//!
//! The client stays open for the reading's lifetime: that is what lets JACK
//! deliver xrun callbacks, and it is the same contract Waybar's module has.
//! The bar is a client with no ports and no process callback; it is never in
//! the signal path.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gtk::prelude::*;
use gtk4 as gtk;

use crate::bar::ModuleSpec;
use crate::barmodule::ModuleHost;
use crate::icons;
use crate::modules::ModuleContext;

pub const DEFAULT_INTERVAL_SECONDS: u32 = 2;
/// `JackNoStartServer`: ask the running server, never start one behind the
/// user's back.
const NO_START_SERVER: c_int = 0x01;

type Client = *mut c_void;
type OpenFn = unsafe extern "C" fn(*const c_char, c_int, *mut c_int, ...) -> Client;
type CloseFn = unsafe extern "C" fn(Client) -> c_int;
type ActivateFn = unsafe extern "C" fn(Client) -> c_int;
type LoadFn = unsafe extern "C" fn(Client) -> f32;
type FramesFn = unsafe extern "C" fn(Client) -> u32;
type RealtimeFn = unsafe extern "C" fn(Client) -> c_int;
type XrunFn = unsafe extern "C" fn(
    Client,
    Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    *mut c_void,
) -> c_int;
type ShutdownFn =
    unsafe extern "C" fn(Client, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
type ErrorFn = unsafe extern "C" fn(Option<unsafe extern "C" fn(*const c_char)>);

/// The handful of libjack functions this reading uses.  Everything is optional
/// except the six calls without which there is no reading at all.
#[derive(Clone, Copy)]
struct Api {
    open: OpenFn,
    close: CloseFn,
    activate: ActivateFn,
    load: LoadFn,
    sample_rate: FramesFn,
    buffer_size: FramesFn,
    realtime: Option<RealtimeFn>,
    xrun_callback: Option<XrunFn>,
    shutdown: Option<ShutdownFn>,
}

// SAFETY: an `Api` holds function pointers and no data pointer; the library
// behind them is never unloaded, and every function is documented as callable
// from any thread.  It is passed to the reading's worker thread by value.
unsafe impl Send for Api {}

impl Api {
    /// Load `libjack` and resolve its symbols.  `None` is a machine without
    /// JACK, which is quiet by default.
    fn load() -> Option<Self> {
        let handle =
            unsafe { libc::dlopen(c"libjack.so.0".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        let handle = if handle.is_null() {
            unsafe { libc::dlopen(c"libjack.so".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) }
        } else {
            handle
        };

        if handle.is_null() {
            return None;
        }

        // A server that is not running is a normal reading, not a line on the
        // console every two seconds.
        if let Some(set_error) = unsafe { symbol::<ErrorFn>(handle, c"jack_set_error_function") } {
            unsafe { set_error(Some(silent_error)) };
        }

        Some(Self {
            open: unsafe { symbol(handle, c"jack_client_open") }?,
            close: unsafe { symbol(handle, c"jack_client_close") }?,
            activate: unsafe { symbol(handle, c"jack_activate") }?,
            load: unsafe { symbol(handle, c"jack_cpu_load") }?,
            sample_rate: unsafe { symbol(handle, c"jack_get_sample_rate") }?,
            buffer_size: unsafe { symbol(handle, c"jack_get_buffer_size") }?,
            realtime: unsafe { optional_symbol(handle, c"jack_is_realtime") },
            xrun_callback: unsafe { optional_symbol(handle, c"jack_set_xrun_callback") },
            shutdown: unsafe { optional_symbol(handle, c"jack_on_shutdown") },
        })
    }
}

unsafe fn symbol<T: Copy>(handle: *mut c_void, name: &CStr) -> Option<T> {
    let address = unsafe { libc::dlsym(handle, name.as_ptr()) };

    if address.is_null() {
        return None;
    }

    // SAFETY: the library documents this symbol with the signature the caller
    // names; the handle is never closed, so the code behind it stays loaded.
    Some(unsafe { std::mem::transmute_copy(&address) })
}

unsafe fn optional_symbol<T: Copy>(handle: *mut c_void, name: &CStr) -> Option<T> {
    let address = unsafe { libc::dlsym(handle, name.as_ptr()) };

    if address.is_null() {
        None
    } else {
        // SAFETY: as above.
        Some(unsafe { std::mem::transmute_copy(&address) })
    }
}

unsafe extern "C" fn silent_error(_message: *const c_char) {}

unsafe extern "C" fn count_xrun(argument: *mut c_void) -> c_int {
    if !argument.is_null() {
        // SAFETY: `open` passes the pointer to a live AtomicU64 that outlives
        // the client, and JACK stops calling after jack_client_close.
        unsafe { (*(argument as *const AtomicU64)).fetch_add(1, Ordering::Relaxed) };
    }

    0
}

unsafe extern "C" fn mark_shutdown(argument: *mut c_void) {
    if !argument.is_null() {
        // SAFETY: as above, for the AtomicBool `open` allocated.
        unsafe { (*(argument as *const AtomicBool)).store(false, Ordering::Relaxed) };
    }
}

/// One live JACK client, with the counters its callbacks write.
struct ClientHandle {
    api: Api,
    client: Client,
    xruns: *mut AtomicU64,
    alive: *mut AtomicBool,
}

impl ClientHandle {
    fn open(api: &Api) -> Option<Self> {
        let name = CString::new(format!("balkr-{}", std::process::id())).ok()?;
        let client = unsafe { (api.open)(name.as_ptr(), NO_START_SERVER, std::ptr::null_mut()) };

        if client.is_null() {
            return None;
        }

        let xruns = Box::into_raw(Box::new(AtomicU64::new(0)));
        let alive = Box::into_raw(Box::new(AtomicBool::new(true)));

        if let Some(set) = api.xrun_callback {
            unsafe { set(client, Some(count_xrun), xruns.cast()) };
        }

        if let Some(set) = api.shutdown {
            unsafe { set(client, Some(mark_shutdown), alive.cast()) };
        }

        if unsafe { (api.activate)(client) } != 0 {
            unsafe { (api.close)(client) };

            // SAFETY: neither pointer has been handed to anything else.
            drop(unsafe { Box::from_raw(xruns) });
            drop(unsafe { Box::from_raw(alive) });

            return None;
        }

        Some(Self {
            api: *api,
            client,
            xruns,
            alive,
        })
    }

    fn alive(&self) -> bool {
        // SAFETY: the pointer was allocated in `open` and is freed after the
        // client is closed.
        unsafe { (*self.alive).load(Ordering::Relaxed) }
    }

    fn reading(&self) -> Reading {
        // SAFETY: the client is open and every function belongs to the
        // library that created it.
        let load = unsafe { (self.api.load)(self.client) } as f64;
        let sample_rate = unsafe { (self.api.sample_rate)(self.client) };
        let buffer_size = unsafe { (self.api.buffer_size)(self.client) };
        let realtime = self
            .api
            .realtime
            .is_some_and(|is_realtime| unsafe { is_realtime(self.client) } != 0);
        let xruns = unsafe { (*self.xruns).load(Ordering::Relaxed) };

        Reading {
            load: if load.is_finite() {
                load.clamp(0.0, 100.0)
            } else {
                0.0
            },
            xruns,
            sample_rate,
            buffer_size,
            realtime,
        }
    }
}

impl Drop for ClientHandle {
    fn drop(&mut self) {
        // Closing deactivates the client and ends its callbacks before the
        // counters they write are released.
        unsafe { (self.api.close)(self.client) };
        // SAFETY: both pointers were allocated in `open` and are not used by
        // anything after the close above.
        drop(unsafe { Box::from_raw(self.xruns) });
        drop(unsafe { Box::from_raw(self.alive) });
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Reading {
    pub load: f64,
    pub xruns: u64,
    pub sample_rate: u32,
    pub buffer_size: u32,
    pub realtime: bool,
}

impl Reading {
    /// `12.3`, the one decimal a bar has room for.
    pub fn dsp(&self) -> String {
        format!("{:.1}", self.load)
    }

    /// The buffer's length in milliseconds, from the two numbers JACK gives.
    pub fn latency_ms(&self) -> f64 {
        if self.sample_rate == 0 {
            return 0.0;
        }

        self.buffer_size as f64 * 1000.0 / self.sample_rate as f64
    }

    pub fn latency(&self) -> String {
        format!("{:.1}", self.latency_ms())
    }

    pub fn tooltip(&self) -> String {
        let mut lines = vec![
            format!("JACK is running at {}%", self.dsp()),
            format!(
                "{} Hz · {} frames ({:.1} ms)",
                self.sample_rate,
                self.buffer_size,
                self.latency_ms()
            ),
            if self.realtime {
                "Realtime scheduling".to_owned()
            } else {
                "No realtime scheduling".to_owned()
            },
        ];

        if self.xruns > 0 {
            lines.push(format!("{} xrun(s)", self.xruns));
        }

        lines.join("\n")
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

    host.add_label();

    let interval = Duration::from_secs(u64::from(DEFAULT_INTERVAL_SECONDS));
    let api = Api::load();
    let latest = Arc::new(Mutex::new(None));
    let stop = Arc::new(AtomicBool::new(false));

    if let Some(api) = api {
        let latest = Arc::clone(&latest);
        let stop = Arc::clone(&stop);

        // Every libjack call lives here, never on the GTK main loop: opening a
        // client can wait on the server socket for as long as its holder wants.
        std::thread::spawn(move || {
            let mut client: Option<ClientHandle> = None;

            while !stop.load(Ordering::Relaxed) {
                if client.as_ref().is_none_or(|running| !running.alive()) {
                    client = ClientHandle::open(&api);
                }

                let reading = client.as_ref().map(ClientHandle::reading);

                if let Ok(mut slot) = latest.lock() {
                    *slot = reading;
                }

                std::thread::sleep(interval);
            }
        });
    }

    let painted = Arc::clone(&latest);

    host.start(move |host| update(&module, host, &painted));

    root.connect_destroy(move |_| stop.store(true, Ordering::Relaxed));

    Some(root)
}

fn update(module: &ModuleSpec, host: &ModuleHost, latest: &Arc<Mutex<Option<Reading>>>) {
    let callback_host = host.clone();
    let module = module.clone();
    let show_off = module.boolean("show-off?").unwrap_or(false);
    let reading = latest.lock().ok().and_then(|slot| slot.clone());

    callback_host.remove_class("running");
    callback_host.remove_class("off");
    callback_host.remove_class("realtime");
    callback_host.remove_class("xrun");

    let Some(reading) = reading else {
        if show_off {
            callback_host.set_visible(true);
            callback_host.add_class("off");
            callback_host.present_with(
                module
                    .text("unavailable-format")
                    .as_deref()
                    .unwrap_or("no JACK"),
                icons::JACK,
                Some("JACK is not running"),
                &[],
            );
        } else {
            callback_host.set_visible(false);
        }

        return;
    };

    callback_host.set_visible(true);
    callback_host.add_class("running");

    if reading.realtime {
        callback_host.add_class("realtime");
    }

    if reading.xruns > 0 {
        callback_host.add_class("xrun");
    }

    let dsp = reading.dsp();
    let xruns = reading.xruns.to_string();
    let sample_rate = reading.sample_rate.to_string();
    let buffer_size = reading.buffer_size.to_string();
    let latency = reading.latency();
    let realtime = if reading.realtime { "yes" } else { "no" };
    let values = [
        ("load", dsp.as_str()),
        ("dsp", dsp.as_str()),
        ("xruns", xruns.as_str()),
        ("samplerate", sample_rate.as_str()),
        ("bufsize", buffer_size.as_str()),
        ("latency", latency.as_str()),
        ("realtime", realtime),
    ];
    let format = callback_host
        .settings()
        .format
        .as_deref()
        .unwrap_or("{icon} {load}%");
    let icon = callback_host
        .settings()
        .icon
        .as_deref()
        .unwrap_or(icons::JACK);

    callback_host.present_with(format, icon, Some(&reading.tooltip()), &values);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_server_reports_its_load_and_shape() {
        let reading = Reading {
            load: 12.345,
            xruns: 3,
            sample_rate: 48_000,
            buffer_size: 256,
            realtime: true,
        };

        assert_eq!(reading.dsp(), "12.3");
        assert_eq!(reading.latency(), "5.3");
        assert!(reading.tooltip().contains("JACK is running at 12.3%"));
        assert!(reading.tooltip().contains("48000 Hz · 256 frames (5.3 ms)"));
        assert!(reading.tooltip().contains("Realtime scheduling"));
        assert!(reading.tooltip().contains("3 xrun(s)"));
    }

    #[test]
    fn a_zero_rate_cannot_divide() {
        let reading = Reading {
            sample_rate: 0,
            ..Reading::default()
        };

        assert_eq!(reading.latency(), "0.0");
        assert!(reading.tooltip().contains("No realtime scheduling"));
    }

    #[test]
    fn an_xrun_callback_counts_into_its_own_client() {
        let counter = AtomicU64::new(0);

        unsafe { count_xrun((&counter as *const AtomicU64).cast_mut().cast()) };
        unsafe { count_xrun((&counter as *const AtomicU64).cast_mut().cast()) };

        assert_eq!(counter.load(Ordering::Relaxed), 2);
    }
}
