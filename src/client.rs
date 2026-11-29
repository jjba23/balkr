// sill -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The control bus: one JSON object per line over a Unix socket.
//!
//! A bar no longer lives inside the shell, so the few things it cannot do
//! itself -- start the launcher, open the network panel, remember whether the
//! overflow shelf was open -- are asked for over this socket.  The protocol is
//! deliberately dull: a request carries an `id`, a reply echoes it, an event
//! carries none, and a client may receive an event while it waits for a reply.
//! The reader therefore dispatches on the shape of a frame, never on its order.
//!
//! Reading happens on its own thread, because the bar's main loop must keep
//! painting whatever the shell is doing; a request waits on a channel that the
//! reader fills.  Nothing here panics: a socket that closes under a request is
//! an error string, a stale frame is dropped, and the caller decides whether to
//! reconnect.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::json::Json;

/// The largest frame either side may send.  It is the shell's limit, so a
/// message that would exceed it is refused here rather than at the far end.
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

/// How long a request waits for its reply before it gives up.  The shell
/// answers on the same loop that runs the desktop, so a minute-long wait would
/// only be a frozen bar.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// One event, as the shell addressed it.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub event: String,
    pub data: Json,
}

/// Called on the reader thread for every event; the caller marshals it to
/// whichever loop owns the widgets.
pub type EventHandler = Box<dyn Fn(Event) + Send + 'static>;

/// Called once, on the reader thread, when the socket stops being readable.
pub type ClosedHandler = Box<dyn Fn() + Send + 'static>;

/// The state the two halves of a connection share.
#[derive(Default)]
struct Shared {
    /// Requests are numbered from one, so the first `hello` is id 1 as the
    /// protocol's examples show.
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Sender<Result<Json, String>>>>,
}

impl Shared {
    fn take(&self, id: u64) -> Option<Sender<Result<Json, String>>> {
        self.pending.lock().ok()?.remove(&id)
    }

    fn forget(&self, id: u64) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&id);
        }
    }

    /// Fail every request still waiting: the socket is gone, so no reply is
    /// coming, and a caller must not wait out its whole timeout for that.
    fn close(&self) {
        let waiting = match self.pending.lock() {
            Ok(mut pending) => pending.drain().map(|(_, sender)| sender).collect(),
            Err(_) => Vec::new(),
        };

        for sender in waiting {
            let _ = sender.send(Err("the shell closed the bus".to_owned()));
        }
    }
}

/// A live connection to the shell's control socket.
pub struct BusClient {
    path: PathBuf,
    writer: Mutex<UnixStream>,
    shared: Arc<Shared>,
}

impl BusClient {
    /// Connect to `path` and start reading replies and events.
    ///
    /// The handlers run on the reader thread; they are `Send` so that a caller
    /// can hand the answer to a GTK main loop with one `invoke`.
    pub fn connect(
        path: &Path,
        on_event: EventHandler,
        on_closed: ClosedHandler,
    ) -> Result<Self, String> {
        let stream = UnixStream::connect(path)
            .map_err(|error| format!("could not connect to {}: {error}", path.display()))?;
        // One socket, two halves: the reader thread blocks on its copy while
        // the caller writes on this one.  A duplicate is a second handle on the
        // same connection, not a second connection.
        let reader = stream
            .try_clone()
            .map_err(|error| format!("could not duplicate the bus socket: {error}"))?;
        let shared = Arc::new(Shared::default());

        spawn_reader(reader, Arc::clone(&shared), on_event, on_closed);

        Ok(Self {
            path: path.to_owned(),
            writer: Mutex::new(stream),
            shared,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Introduce this program by its role, and return the shell's answer.
    pub fn hello(&self, role: &str) -> Result<Json, String> {
        self.request(
            "hello",
            &Json::Object(vec![("role".to_owned(), Json::String(role.to_owned()))]),
        )
    }

    /// Send a request and wait for its reply.
    pub fn request(&self, method: &str, params: &Json) -> Result<Json, String> {
        let (sender, receiver) = mpsc::channel();
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed) + 1;

        match self.shared.pending.lock() {
            Ok(mut pending) => {
                pending.insert(id, sender);
            }
            Err(_) => return Err("the bus's request table is unusable".to_owned()),
        }

        if let Err(error) = self.send_frame(id, method, params) {
            self.shared.forget(id);

            return Err(error);
        }

        match receiver.recv_timeout(REQUEST_TIMEOUT) {
            Ok(reply) => reply,
            Err(_) => {
                self.shared.forget(id);

                Err(format!(
                    "no answer to '{method}' within {REQUEST_TIMEOUT:?}"
                ))
            }
        }
    }

    /// Send a request whose answer nobody waits for.  `preference.set` and
    /// `command` are both like this: the click has already done what it can,
    /// and a bar that froze waiting for the shell to agree would be worse than
    /// one that does not know.
    pub fn send(&self, method: &str, params: &Json) -> Result<(), String> {
        let frame = Json::Object(vec![
            ("method".to_owned(), Json::String(method.to_owned())),
            ("params".to_owned(), params.clone()),
        ]);

        self.write_frame(&frame)
    }

    fn send_frame(&self, id: u64, method: &str, params: &Json) -> Result<(), String> {
        let frame = Json::Object(vec![
            ("id".to_owned(), Json::Number(id as f64)),
            ("method".to_owned(), Json::String(method.to_owned())),
            ("params".to_owned(), params.clone()),
        ]);

        self.write_frame(&frame)
    }

    /// One frame is one line and one write, so two threads cannot interleave
    /// half a message each.
    fn write_frame(&self, frame: &Json) -> Result<(), String> {
        let mut line = frame.encode();

        line.push('\n');

        if line.len() > MAX_FRAME_BYTES {
            return Err(format!(
                "the frame is {} bytes, more than the bus's {MAX_FRAME_BYTES}",
                line.len()
            ));
        }

        let mut writer = self
            .writer
            .lock()
            .map_err(|_| "the bus's socket is unusable".to_owned())?;

        writer
            .write_all(line.as_bytes())
            .and_then(|()| writer.flush())
            .map_err(|error| format!("could not write to the bus: {error}"))
    }
}

fn spawn_reader(
    stream: UnixStream,
    shared: Arc<Shared>,
    on_event: EventHandler,
    on_closed: ClosedHandler,
) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);

        loop {
            match read_frame(&mut reader) {
                Ok(Some(line)) => dispatch(&line, &shared, &on_event),
                Ok(None) => break,
                Err(error) => {
                    eprintln!("sill: bus: {error}");

                    break;
                }
            }
        }

        shared.close();
        on_closed();
    });
}

/// One line, or `None` at end of file.
fn read_frame(reader: &mut BufReader<UnixStream>) -> Result<Option<String>, String> {
    let mut line = String::new();

    match reader.read_line(&mut line) {
        Ok(0) => Ok(None),
        Ok(_) => {
            if line.len() > MAX_FRAME_BYTES {
                return Err(format!(
                    "the shell sent {} bytes, more than the bus's {MAX_FRAME_BYTES}",
                    line.len()
                ));
            }

            Ok(Some(line))
        }
        Err(error) => Err(format!("reading the bus failed: {error}")),
    }
}

/// A reply fills the request that is waiting for it; an event goes to the
/// caller; anything else is a frame this build does not know, which is not
/// worth ending a session over.
fn dispatch(line: &str, shared: &Shared, on_event: &EventHandler) {
    let frame = match Json::parse(line) {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("sill: bus: the shell sent something that is not JSON: {error}");

            return;
        }
    };

    if let Some(id) = frame
        .get_integer("id")
        .and_then(|id| u64::try_from(id).ok())
        && let Some(sender) = shared.take(id)
    {
        let reply = match frame.get("error") {
            Some(Json::String(message)) => Err(message.clone()),
            Some(_) => Err("the shell reported an error without a message".to_owned()),
            None => Ok(frame.get("result").cloned().unwrap_or(Json::Null)),
        };

        // The receiver may have timed out already; that is its business.
        let _ = sender.send(reply);

        return;
    }

    if let Some(event) = frame.get_str("event") {
        let data = frame.get("data").cloned().unwrap_or(Json::Null);

        on_event(Event {
            event: event.to_owned(),
            data,
        });
    }

    // A reply to a request that carried no id: nothing is waiting for it.
}

thread_local! {
    /// The connection a module's click sends its command through, installed by
    /// the program that owns the bus.  A module is built from a
    /// [`crate::modules::ModuleContext`] that has no socket in it, so this is
    /// how a `wifi` click reaches the shell's network panel.
    static COMMANDS: std::cell::RefCell<Option<std::rc::Rc<BusClient>>> =
        const { std::cell::RefCell::new(None) };
}

/// Make `client` the connection clicks are sent through, or `None` when the
/// bus is down: a click then says so once instead of panicking.
pub fn install_commands(client: Option<std::rc::Rc<BusClient>>) {
    COMMANDS.with(|commands| *commands.borrow_mut() = client);
}

/// The installed connection, cloned so a caller may keep it across a borrow.
fn commands() -> Option<std::rc::Rc<BusClient>> {
    COMMANDS.with(|commands| commands.borrow().clone())
}

/// Ask the shell to perform one of its own verbs, such as opening the
/// launcher, the network panel or the clipboard picker.  False means there is
/// no bus to ask.
pub fn send_command(name: &str, argument: Option<&str>) -> bool {
    let Some(client) = commands() else {
        eprintln!("sill: bus: no shell is connected, so '{name}' was not asked for");

        return false;
    };
    let mut params = vec![("name".to_owned(), Json::String(name.to_owned()))];

    if let Some(argument) = argument {
        params.push(("argument".to_owned(), Json::String(argument.to_owned())));
    }

    match client.send("command", &Json::Object(params)) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("sill: bus: could not ask for '{name}': {error}");

            false
        }
    }
}

/// Remember one preference in the shell's own settings, which is where every
/// other reader of it already looks.
pub fn send_preference(key: &str, value: Json) -> bool {
    let Some(client) = commands() else {
        return false;
    };
    let params = Json::Object(vec![
        ("key".to_owned(), Json::String(key.to_owned())),
        ("value".to_owned(), value),
    ]);

    match client.send("preference.set", &params) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("sill: bus: could not remember '{key}': {error}");

            false
        }
    }
}
