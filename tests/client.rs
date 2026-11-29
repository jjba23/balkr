// sill -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! The bus client, against a real socket: the frame it writes, the reply it
//! matches, the event it hands over while a request is waiting, and what happens
//! when the shell goes away.  Nothing here needs a display or a shell.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use sill::client::{BusClient, ClosedHandler, Event, EventHandler, send_command};
use sill::json::Json;
use tempfile::TempDir;

/// How long a test waits for something the reader thread does asynchronously.
const PATIENCE: Duration = Duration::from_secs(5);

fn ignore_events() -> EventHandler {
    Box::new(|_event: Event| {})
}

fn ignore_close() -> ClosedHandler {
    Box::new(|| {})
}

/// A socket a test can accept on, in a directory that outlives the listener.
fn listen() -> (TempDir, PathBuf, UnixListener) {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let path = directory.path().join("bus.sock");
    let listener = UnixListener::bind(&path).expect("a listening socket");

    (directory, path, listener)
}

/// Read one frame from the client.
fn read_line(reader: &mut BufReader<std::os::unix::net::UnixStream>) -> String {
    let mut line = String::new();

    reader.read_line(&mut line).expect("a frame");

    line
}

#[test]
fn hello_is_one_line_with_an_id_and_a_role() {
    let (_directory, path, listener) = listen();
    let server = thread::spawn(move || {
        let (stream, _address) = listener.accept().expect("a connection");
        let mut stream = stream;
        let mut reader = BufReader::new(stream.try_clone().expect("a second handle"));
        let line = read_line(&mut reader);

        stream
            .write_all(
                b"{\"id\":1,\"ok\":true,\"result\":{\"version\":\"0.59.0\",\"generation\":4}}\n",
            )
            .expect("a reply");
        stream.flush().expect("a flush");

        line
    });
    let client = BusClient::connect(&path, ignore_events(), ignore_close()).expect("a connection");
    let answer = client.hello("bar").expect("an answer");
    let line = server.join().expect("the server thread");

    assert_eq!(
        line.trim_end(),
        r#"{"id":1,"method":"hello","params":{"role":"bar"}}"#
    );
    assert_eq!(answer.get_str("version"), Some("0.59.0"));
    assert_eq!(answer.get_integer("generation"), Some(4));
}

#[test]
fn an_event_between_a_request_and_its_reply_is_delivered() {
    let (_directory, path, listener) = listen();
    let (events, received): (Sender<Event>, Receiver<Event>) = channel();
    let server = thread::spawn(move || {
        let (stream, _address) = listener.accept().expect("a connection");
        let mut stream = stream;
        let mut reader = BufReader::new(stream.try_clone().expect("a second handle"));

        read_line(&mut reader);
        // The shell answers its events and its replies on the same loop, so an
        // event can arrive before the reply it has nothing to do with.
        stream
            .write_all(b"{\"event\":\"config-changed\",\"data\":{\"generation\":5}}\n")
            .expect("an event");
        stream
            .write_all(b"{\"id\":1,\"ok\":true,\"result\":null}\n")
            .expect("a reply");
        stream.flush().expect("a flush");
    });
    let client = BusClient::connect(
        &path,
        Box::new(move |event| {
            let _ = events.send(event);
        }),
        ignore_close(),
    )
    .expect("a connection");
    let reply = client
        .request("ping", &Json::Object(Vec::new()))
        .expect("a reply");
    let event = received.recv_timeout(PATIENCE).expect("the event");

    assert!(reply.is_null());
    assert_eq!(event.event, "config-changed");
    assert_eq!(event.data.get_integer("generation"), Some(5));
    server.join().expect("the server thread");
}

#[test]
fn an_error_reply_is_the_shells_own_sentence() {
    let (_directory, path, listener) = listen();
    thread::spawn(move || {
        let (stream, _address) = listener.accept().expect("a connection");
        let mut stream = stream;
        let mut reader = BufReader::new(stream.try_clone().expect("a second handle"));

        read_line(&mut reader);
        stream
            .write_all(
                b"{\"id\":1,\"ok\":false,\"error\":\"the clipboard service is unavailable\"}\n",
            )
            .expect("a reply");
        stream.flush().expect("a flush");
    });
    let client = BusClient::connect(&path, ignore_events(), ignore_close()).expect("a connection");

    assert_eq!(
        client.request("clipboard.status", &Json::Object(Vec::new())),
        Err("the clipboard service is unavailable".to_owned())
    );
}

#[test]
fn a_fire_and_forget_frame_carries_no_id_and_the_documented_shape() {
    let (_directory, path, listener) = listen();
    let server = thread::spawn(move || {
        let (mut stream, _address) = listener.accept().expect("a connection");
        let mut reader = BufReader::new(stream.try_clone().expect("a second handle"));
        let line = read_line(&mut reader);

        // The shell's answer to a frame with no id is nobody's: reading it is
        // what a reader that matches on ids has to survive.
        stream
            .write_all(b"{\"ok\":true,\"result\":null}\n")
            .expect("a reply");
        line
    });
    let client = BusClient::connect(&path, ignore_events(), ignore_close()).expect("a connection");

    client
        .send(
            "preference.set",
            &Json::Object(vec![
                (
                    "key".to_owned(),
                    Json::String("bar-overflow-expanded?".to_owned()),
                ),
                ("value".to_owned(), Json::Bool(true)),
            ]),
        )
        .expect("the frame");

    assert_eq!(
        server.join().expect("the server thread").trim_end(),
        r#"{"method":"preference.set","params":{"key":"bar-overflow-expanded?","value":true}}"#
    );
}

#[test]
fn a_shell_that_disappears_fails_the_waiting_request_and_reports_it() {
    let (_directory, path, listener) = listen();
    let (closed, was_closed): (Sender<()>, Receiver<()>) = channel();
    let server = thread::spawn(move || {
        let (stream, _address) = listener.accept().expect("a connection");
        let mut reader = BufReader::new(stream.try_clone().expect("a second handle"));

        read_line(&mut reader);
        // The shell stops without answering: the socket is gone.
    });
    let client = BusClient::connect(
        &path,
        ignore_events(),
        Box::new(move || {
            let _ = closed.send(());
        }),
    )
    .expect("a connection");
    let reply = client.request("ping", &Json::Object(Vec::new()));

    assert_eq!(reply, Err("the shell closed the bus".to_owned()));
    was_closed.recv_timeout(PATIENCE).expect("the close notice");
    server.join().expect("the server thread");
}

#[test]
fn a_missing_socket_is_an_error_and_not_a_panic() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let missing = directory.path().join("bus.sock");
    let error = BusClient::connect(&missing, ignore_events(), ignore_close())
        .err()
        .expect("no socket, no connection");

    assert!(
        error.contains("could not connect"),
        "an unexpected error: {error}"
    );
}

#[test]
fn a_restarted_shell_is_reached_by_a_second_connection() {
    let (_directory, path, listener) = listen();

    // The first shell accepts one connection and goes away.
    let first = thread::spawn(move || {
        let (stream, _address) = listener.accept().expect("a connection");
        let mut reader = BufReader::new(stream.try_clone().expect("a second handle"));

        read_line(&mut reader);

        drop(listener);
    });
    let client = BusClient::connect(&path, ignore_events(), ignore_close()).expect("a connection");

    client
        .send("ping", &Json::Object(Vec::new()))
        .expect("the frame");
    first.join().expect("the first shell");

    // The socket file the dead shell left behind is what a restart replaces.
    std::fs::remove_file(&path).expect("the stale socket");
    let listener = UnixListener::bind(&path).expect("a listening socket");
    let second = thread::spawn(move || {
        let (stream, _address) = listener.accept().expect("a connection");
        let mut stream = stream;
        let mut reader = BufReader::new(stream.try_clone().expect("a second handle"));

        read_line(&mut reader);
        stream
            .write_all(b"{\"id\":1,\"ok\":true,\"result\":{\"version\":\"0.60.0\"}}\n")
            .expect("a reply");
        stream.flush().expect("a flush");
    });
    let reconnected =
        BusClient::connect(&path, ignore_events(), ignore_close()).expect("a second connection");
    let answer = reconnected.hello("bar").expect("an answer");

    assert_eq!(answer.get_str("version"), Some("0.60.0"));
    second.join().expect("the second shell");
}

#[test]
fn nothing_installed_means_no_command_and_no_panic() {
    // The program installs a connection on its own main thread; a module built
    // without one must say so rather than reach for a socket that is not there.
    assert!(!send_command("launcher", Some("app")));
}

#[test]
fn a_frame_round_trips_through_the_encoder() {
    let frame = Json::Object(vec![
        ("id".to_owned(), Json::Number(7.0)),
        (
            "method".to_owned(),
            Json::String("clipboard.copy".to_owned()),
        ),
        (
            "params".to_owned(),
            Json::Object(vec![(
                "text".to_owned(),
                Json::String("a \"quoted\"\nline \\ with a tab\t".to_owned()),
            )]),
        ),
        (
            "list".to_owned(),
            Json::Array(vec![Json::Null, Json::Bool(false), Json::Number(0.5)]),
        ),
    ]);
    let encoded = frame.encode();

    assert!(
        encoded.starts_with(r#"{"id":7,"method":"clipboard.copy","#),
        "a whole number is written as one: {encoded}"
    );
    assert_eq!(Json::parse(&encoded).expect("our own frame parses"), frame);
}
