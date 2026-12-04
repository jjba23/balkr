// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! Window tracking over `wlr-foreign-toplevel-management`.
//!
//! LabWC has no private IPC for its window list.  The protocol it does
//! implement is the one taskbars are meant to use: the compositor announces
//! every toplevel, sends its title, app id and state, and accepts activate,
//! minimize and close requests.  Niri and sway have richer native IPC and keep
//! using it; this tracker is the fallback for a wlroots compositor that has no
//! list command.
//!
//! The connection is the bar's own, like the river-status watcher: binding a
//! protocol global for the bar must not depend on GTK's display connection.
//! The socket is polled on GTK's main loop, so every callback runs on the thread
//! that owns the widgets.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::os::fd::AsRawFd;
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use gtk4 as gtk;
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_handle_v1::{
    self as handle, ZwlrForeignToplevelHandleV1,
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::{
    self as manager, ZwlrForeignToplevelManagerV1,
};

use crate::sources;

const POLL: Duration = Duration::from_millis(100);

/// One window as the compositor describes it.  `id` is stable for the life of
/// this tracker's Wayland connection, which is exactly the life of the bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedWindow {
    pub id: u32,
    pub title: String,
    pub app_id: String,
    pub activated: bool,
    pub minimized: bool,
}

struct Toplevel {
    handle: ZwlrForeignToplevelHandleV1,
    title: String,
    app_id: String,
    activated: bool,
    minimized: bool,
    maximized: bool,
    fullscreen: bool,
}

impl Toplevel {
    fn public(&self, id: u32) -> TrackedWindow {
        TrackedWindow {
            id,
            title: self.title.clone(),
            app_id: self.app_id.clone(),
            activated: self.activated,
            minimized: self.minimized,
        }
    }
}

type WindowCallback = Box<dyn FnMut(&[TrackedWindow])>;

struct State {
    _registry: wl_registry::WlRegistry,
    manager: Option<ZwlrForeignToplevelManagerV1>,
    manager_name: u32,
    seat: Option<wl_seat::WlSeat>,
    toplevels: BTreeMap<u32, Toplevel>,
    callback: WindowCallback,
}

impl State {
    fn publish(&mut self) {
        let windows: Vec<TrackedWindow> = self
            .toplevels
            .iter()
            .map(|(id, toplevel)| toplevel.public(*id))
            .collect();

        (self.callback)(&windows);
    }

    fn seat(&self) -> Option<&wl_seat::WlSeat> {
        self.seat.as_ref()
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => {
                if interface == "zwlr_foreign_toplevel_manager_v1" && state.manager.is_none() {
                    let manager: ZwlrForeignToplevelManagerV1 =
                        registry.bind(name, version.min(3), qh, ());

                    state.manager = Some(manager);
                    state.manager_name = name;
                } else if interface == "wl_seat" && state.seat.is_none() {
                    let seat: wl_seat::WlSeat = registry.bind(name, version.min(1), qh, ());

                    state.seat = Some(seat);
                }
            }
            wl_registry::Event::GlobalRemove { name } => {
                if state.manager_name == name {
                    state.manager = None;
                    state.manager_name = 0;
                }

                if state.seat.is_some() {
                    // There is no name on the bound seat.  Binding a second
                    // seat is harmless, and the protocol has no per-seat name
                    // event; the first seat stays the activation target.
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        _state: &mut Self,
        _seat: &wl_seat::WlSeat,
        _event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _manager: &ZwlrForeignToplevelManagerV1,
        event: manager::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            manager::Event::Toplevel { toplevel } => {
                let id = toplevel.id().protocol_id();

                state.toplevels.insert(
                    id,
                    Toplevel {
                        handle: toplevel,
                        title: String::new(),
                        app_id: String::new(),
                        activated: false,
                        minimized: false,
                        maximized: false,
                        fullscreen: false,
                    },
                );
            }
            manager::Event::Finished => {
                state.manager = None;
                state.toplevels.clear();
                state.publish();
            }
            _ => {}
        }
    }

    // `toplevel` is the one event of this interface that carries a new object,
    // and wayland-client asks for that child's user data through this
    // specialization.  Its default implementation panics, so a tracker without
    // it does not miss a window: it aborts the whole bar the moment the first
    // window appears after the tracker has started, which on labwc -- where
    // this protocol is the window list -- is any window at all.  The panic
    // happens inside a GLib source callback, which cannot unwind, so the
    // program dies instead of reporting it.
    wayland_client::event_created_child!(State, ZwlrForeignToplevelManagerV1, [
        manager::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        _handle: &ZwlrForeignToplevelHandleV1,
        event: handle::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let id = _handle.id().protocol_id();
        let Some(toplevel) = state.toplevels.get_mut(&id) else {
            return;
        };

        match event {
            handle::Event::Title { title } => toplevel.title = title,
            handle::Event::AppId { app_id } => toplevel.app_id = app_id,
            handle::Event::State { state: states } => {
                toplevel.activated = states.contains(&2);
                toplevel.minimized = states.contains(&1);
                toplevel.maximized = states.contains(&0);
                toplevel.fullscreen = states.contains(&3);
            }
            handle::Event::Done => {
                state.publish();
            }
            handle::Event::Closed => {
                if let Some(toplevel) = state.toplevels.remove(&id) {
                    toplevel.handle.destroy();
                }

                state.publish();
            }
            _ => {}
        }
    }
}

/// A live foreign-toplevel connection.  Dropping it stops the poll source and
/// releases the protocol objects with the connection.
pub struct Tracker {
    connection: Connection,
    queue: Rc<RefCell<EventQueue<State>>>,
    state: Rc<RefCell<State>>,
    source: Option<glib::SourceId>,
}

impl Tracker {
    /// Start tracking.  `None` when this is not a Wayland session or the
    /// compositor does not implement the protocol; a bar then stays empty
    /// rather than pretending there are no windows.
    pub fn start<F>(callback: F) -> Option<Self>
    where
        F: FnMut(&[TrackedWindow]) + 'static,
    {
        let connection = Connection::connect_to_env().ok()?;
        let mut queue = connection.new_event_queue::<State>();
        let qh = queue.handle();
        let registry = connection.display().get_registry(&qh, ());
        let mut state = State {
            _registry: registry,
            manager: None,
            manager_name: 0,
            seat: None,
            toplevels: BTreeMap::new(),
            callback: Box::new(callback),
        };

        queue.roundtrip(&mut state).ok()?;
        state.manager.as_ref()?;
        // The manager has announced the initial toplevels during this
        // roundtrip; one more settles their title, app id and state.
        queue.roundtrip(&mut state).ok()?;
        state.publish();

        let queue = Rc::new(RefCell::new(queue));
        let state = Rc::new(RefCell::new(state));
        let fd = connection.backend().poll_fd().as_raw_fd();
        let watched_connection = connection.clone();
        let watched_queue = Rc::clone(&queue);
        let watched_state = Rc::clone(&state);
        let source = glib::timeout_add_local(POLL, move || {
            let mut poll_fd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut poll_fd, 1, 0) } > 0;

            if ready && let Some(guard) = watched_connection.prepare_read() {
                let _ = guard.read();
            }

            let _ = watched_queue
                .borrow_mut()
                .dispatch_pending(&mut watched_state.borrow_mut());
            let _ = watched_connection.flush();

            glib::ControlFlow::Continue
        });

        Some(Self {
            connection,
            queue,
            state,
            source: Some(source),
        })
    }

    /// Focus `id`, restoring it first when it is minimized.  An already active
    /// window is minimized instead, which is the taskbar's toggle.
    pub fn activate_or_minimize(&self, id: u32) {
        let state = self.state.borrow();
        let Some(toplevel) = state.toplevels.get(&id) else {
            return;
        };

        if toplevel.activated && !toplevel.minimized {
            toplevel.handle.set_minimized();
        } else {
            toplevel.handle.unset_minimized();

            if let Some(seat) = state.seat() {
                toplevel.handle.activate(seat);
            }
        }

        let _ = self.connection.flush();
    }

    pub fn close(&self, id: u32) {
        let state = self.state.borrow();
        let Some(toplevel) = state.toplevels.get(&id) else {
            return;
        };

        toplevel.handle.close();
        let _ = self.connection.flush();
    }
}

impl Drop for Tracker {
    fn drop(&mut self) {
        if let Some(source) = self.source.take() {
            sources::remove(source);
        }

        let _ = self
            .queue
            .borrow_mut()
            .dispatch_pending(&mut self.state.borrow_mut());
        let _ = self.connection.flush();
    }
}

// Keep the documentation link between the tracker and the protocol's naming.
#[allow(dead_code)]
fn _protocol_types(_: ZwlrForeignToplevelHandleV1) {}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    use super::*;

    /// A tracker that meets a window must record it.
    ///
    /// The manager's `toplevel` event carries a new object, and wayland-client
    /// asks the `Dispatch` implementation for that child's user data through
    /// `event_created_child`.  Its default implementation panics, and the
    /// tracker dispatches from a GLib source callback, which cannot unwind: a
    /// bar without the specialization does not lose a window, it aborts the
    /// moment the first window appears.  The event is written on the wire here,
    /// so what is tested is the dispatch the compositor drives, not a helper.
    ///
    /// No compositor is involved: the client connection is one end of a socket
    /// pair and this test plays the server's half of the protocol.
    #[test]
    fn a_toplevel_event_the_compositor_sends_is_recorded() {
        let (client, mut server) = UnixStream::pair().expect("socket pair");
        let connection = Connection::from_socket(client).expect("wayland connection");
        let mut queue: EventQueue<State> = connection.new_event_queue();
        let qh = queue.handle();
        let registry: wl_registry::WlRegistry = connection.display().get_registry(&qh, ());
        let manager: ZwlrForeignToplevelManagerV1 = registry.bind(1, 3, &qh, ());

        // The ids wayland-client allocates: the display is 1, so the registry
        // is 2 and the manager bound from it is 3.
        assert_eq!(manager.id().protocol_id(), 3);

        let toplevel_id = 4;
        let mut state = State {
            _registry: registry,
            manager: Some(manager),
            manager_name: 1,
            seat: None,
            toplevels: BTreeMap::new(),
            callback: Box::new(|_| {}),
        };

        server
            .write_all(&event(3, manager::EVT_TOPLEVEL_OPCODE, &[toplevel_id]))
            .expect("write the toplevel event");
        read(&connection, &mut queue, &mut state);

        let recorded = state.toplevels.get(&toplevel_id);

        assert!(
            recorded.is_some(),
            "the compositor's toplevel was not recorded"
        );
        assert_eq!(
            recorded.map(|toplevel| toplevel.handle.id().protocol_id()),
            Some(toplevel_id)
        );
    }

    /// One Wayland event: the object it is sent to, its opcode, and its
    /// arguments, in the protocol's 32-bit little-endian words.
    fn event(object: u32, opcode: u16, arguments: &[u32]) -> Vec<u8> {
        let size = 8 + 4 * arguments.len() as u32;
        let mut message = Vec::with_capacity(size as usize);

        message.extend_from_slice(&object.to_le_bytes());
        message.extend_from_slice(&((size << 16) | u32::from(opcode)).to_le_bytes());

        for argument in arguments {
            message.extend_from_slice(&argument.to_le_bytes());
        }

        message
    }

    /// Let the client read what the server wrote and dispatch it.
    fn read(connection: &Connection, queue: &mut EventQueue<State>, state: &mut State) {
        let guard = connection.prepare_read().expect("a read guard");

        guard.read().expect("read the event");
        queue.dispatch_pending(state).expect("dispatch the event");
    }
}
