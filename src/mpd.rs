// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! MPD, natively: the music server's own protocol.
//!
//! MPD speaks a line protocol on a socket, and the whole now-playing reading is
//! two questions (`status` and `currentsong`) and one `close`.  This module
//! asks them without `mpc`, keeps the password out of a process table, and
//! supports both a TCP address and a Unix socket because both are what
//! `MPD_HOST` already means.
//!
//! The pure half -- [`parse`], [`split_host`], [`format_time`] -- is what the
//! tests pin.  The client is deliberately short-blocking: every call has a
//! deadline, and the bar calls it on a worker thread.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixStream;
use std::time::Duration;

pub const DEFAULT_PORT: u16 = 6600;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(1);
const PREFIX: &str = "OK MPD ";

/// The three states MPD names in `status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    Playing,
    Paused,
    #[default]
    Stopped,
}

impl State {
    pub fn parse(text: &str) -> Self {
        match text.trim() {
            "play" => Self::Playing,
            "pause" => Self::Paused,
            _ => Self::Stopped,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Playing => "playing",
            Self::Paused => "paused",
            Self::Stopped => "stopped",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Playing => crate::icons::MPRIS_PLAY,
            Self::Paused => crate::icons::MPRIS_PAUSE,
            Self::Stopped => crate::icons::MPD,
        }
    }
}

/// One answer from the server.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reading {
    pub state: State,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub elapsed_seconds: Option<i64>,
    pub duration_seconds: Option<i64>,
    pub volume: Option<i32>,
    pub song: Option<i64>,
    pub playlist_length: Option<i64>,
    /// The file MPD is on, when it has no tags at all.
    pub file: String,
}

impl Reading {
    /// `3:07`, or `1:02:09` once there is an hour.
    pub fn elapsed(&self) -> String {
        format_time(self.elapsed_seconds.unwrap_or(0))
    }

    pub fn duration(&self) -> String {
        format_time(self.duration_seconds.unwrap_or(0))
    }

    pub fn progress(&self) -> u32 {
        match (self.elapsed_seconds, self.duration_seconds) {
            (Some(elapsed), Some(duration)) if duration > 0 => {
                ((elapsed.max(0) as f64 / duration as f64) * 100.0)
                    .clamp(0.0, 100.0)
                    .round() as u32
            }
            _ => 0,
        }
    }

    /// What the bar calls the track when the server has no tags: the file's own
    /// name, not its directory.
    pub fn display_title(&self) -> String {
        if !self.title.is_empty() {
            return self.title.clone();
        }

        if !self.file.is_empty() {
            return self
                .file
                .rsplit('/')
                .next()
                .unwrap_or(self.file.as_str())
                .to_owned();
        }

        String::new()
    }
}

/// `3:07`, or `1:02:09` once there is an hour.
pub fn format_time(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let seconds = seconds % 60;

    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// `password@host` as the pair MPD_HOST means.  A Unix socket path is one word
/// and never carries a password.
pub fn split_host(value: &str) -> (Option<String>, String) {
    let value = value.trim();

    if value.is_empty() {
        return (None, "localhost".to_owned());
    }

    if value.starts_with('/') {
        return (None, value.to_owned());
    }

    match value.rsplit_once('@') {
        Some((password, host)) if !password.is_empty() && !host.is_empty() => {
            (Some(password.to_owned()), host.to_owned())
        }
        _ => (None, value.to_owned()),
    }
}

/// The status and current-song lines as one reading.  `None` means the server
/// refused the request (a wrong password answers `ACK …`).
pub fn parse(status: &str, current: &str) -> Option<Reading> {
    if status.lines().any(|line| line.starts_with("ACK")) {
        return None;
    }

    let mut reading = Reading::default();
    let mut time: Option<(i64, i64)> = None;

    for line in status.lines() {
        let Some((key, value)) = line.split_once(": ") else {
            continue;
        };

        match key {
            "state" => reading.state = State::parse(value),
            "elapsed" => reading.elapsed_seconds = float_seconds(value),
            "duration" => reading.duration_seconds = float_seconds(value),
            "time" => time = parse_time(value),
            "volume" => reading.volume = value.trim().parse().ok(),
            "song" => reading.song = value.trim().parse().ok(),
            "playlistlength" => reading.playlist_length = value.trim().parse().ok(),
            _ => {}
        }
    }

    // Older servers publish `time: elapsed:duration`; newer ones publish the
    // two fields separately.  Either answer is the same reading.
    if let Some((elapsed, duration)) = time {
        reading.elapsed_seconds.get_or_insert(elapsed);
        reading.duration_seconds.get_or_insert(duration);
    }

    for line in current.lines() {
        let Some((key, value)) = line.split_once(": ") else {
            continue;
        };

        match key {
            "Title" => reading.title = value.to_owned(),
            "Artist" => reading.artist = value.to_owned(),
            "Album" => reading.album = value.to_owned(),
            "Name" => {
                if reading.title.is_empty() {
                    reading.title = value.to_owned();
                }
            }
            "file" => reading.file = value.to_owned(),
            _ => {}
        }
    }

    Some(reading)
}

fn float_seconds(value: &str) -> Option<i64> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .map(|seconds| seconds as i64)
}

fn parse_time(value: &str) -> Option<(i64, i64)> {
    let (elapsed, duration) = value.trim().split_once(':')?;

    Some((elapsed.parse().ok()?, duration.parse().ok()?))
}

/// What a click asks the player to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Toggle { playing: bool },
    Next,
    Previous,
    VolumeUp,
    VolumeDown,
}

impl Control {
    fn command(self) -> &'static str {
        match self {
            Self::Toggle { playing: true } => "pause",
            Self::Toggle { playing: false } => "play",
            Self::Next => "next",
            Self::Previous => "previous",
            Self::VolumeUp => "volume +5",
            Self::VolumeDown => "volume -5",
        }
    }
}

/// Ask the server for the reading.  A failed connection, a timeout, a wrong
/// password and a server that says nothing are all `None`: a bar with no music
/// is a normal bar.
pub fn reading(host: &str, port: u16, password: Option<&str>) -> Option<Reading> {
    let answer = ask(host, port, password, "status\ncurrentsong")?;
    let mut sections = answer.split("OK\n");
    let status = sections.next().unwrap_or_default();
    let current = sections.next().unwrap_or_default();

    parse(status, current)
}

/// Send one control command.  `password` is written on the connection, never on
/// a command line.
pub fn control(host: &str, port: u16, password: Option<&str>, control: Control) -> bool {
    ask(host, port, password, control.command()).is_some()
}

/// One session: connect, greet, authenticate if asked, write `requests`, and
/// collect every line the server answers before it closes.
fn ask(host: &str, port: u16, password: Option<&str>, requests: &str) -> Option<String> {
    let stream = connect(host, port)?;
    let mut reader = BufReader::new(stream);
    let mut greeting = String::new();

    reader.read_line(&mut greeting).ok()?;

    if !greeting.starts_with(PREFIX) {
        return None;
    }

    let mut request = String::new();

    if let Some(password) = password.filter(|password| !password.is_empty()) {
        request.push_str(&format!("password \"{}\"\n", escape(password)));
    }

    request.push_str(requests);
    request.push_str("\nclose\n");

    {
        let stream = reader.get_mut();

        stream.write_all(request.as_bytes()).ok()?;
        stream.flush().ok()?;
    }

    let mut answer = String::new();

    reader.read_to_string(&mut answer).ok()?;

    Some(answer)
}

fn connect(host: &str, port: u16) -> Option<Box<dyn ReadWrite>> {
    if host.starts_with('/') {
        let stream = UnixStream::connect(host).ok()?;

        stream.set_read_timeout(Some(DEFAULT_TIMEOUT)).ok()?;
        stream.set_write_timeout(Some(DEFAULT_TIMEOUT)).ok()?;

        return Some(Box::new(stream));
    }

    let address = (host, port).to_socket_addrs().ok()?.next()?;
    let stream = TcpStream::connect_timeout(&address, DEFAULT_TIMEOUT).ok()?;

    stream.set_read_timeout(Some(DEFAULT_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(DEFAULT_TIMEOUT)).ok()?;

    Some(Box::new(stream))
}

/// The two socket kinds MPD listens on, as one borrowed stream.
trait ReadWrite: Read + Write {}

impl<T: Read + Write> ReadWrite for T {}

fn escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = "volume: 70\nrepeat: 0\nrandom: 0\nsingle: 0\nconsume: 0\n\
                          playlist: 4\nplaylistlength: 46\nmixrampdb: 0.000000\n\
                          state: play\nsong: 12\nsongid: 30\ntime: 62:213\n\
                          elapsed: 62.421\nduration: 213.000\nbitrate: 320\n\
                          audio: 44100:24:2\nnextsong: 13\nnextsongid: 31\n";
    const CURRENT: &str = "file: Music/Albums/Nightcall.flac\nLast-Modified: 2026-01-01T00:00:00Z\n\
                           Time: 213\nArtist: Kavinsky\nAlbum: OutRun\nTitle: Nightcall\n\
                           Date: 2013\nPos: 12\nId: 30\n";

    #[test]
    fn a_playing_server_is_read_with_its_track() {
        let reading = parse(STATUS, CURRENT).expect("a reading");

        assert_eq!(reading.state, State::Playing);
        assert_eq!(reading.title, "Nightcall");
        assert_eq!(reading.artist, "Kavinsky");
        assert_eq!(reading.album, "OutRun");
        assert_eq!(reading.elapsed_seconds, Some(62));
        assert_eq!(reading.duration_seconds, Some(213));
        assert_eq!(reading.elapsed(), "1:02");
        assert_eq!(reading.duration(), "3:33");
        assert_eq!(reading.progress(), 29);
        assert_eq!(reading.song, Some(12));
        assert_eq!(reading.playlist_length, Some(46));
    }

    #[test]
    fn an_old_server_reports_time_as_one_pair() {
        let reading = parse("state: pause\ntime: 10:100\n", "").expect("a reading");

        assert_eq!(reading.state, State::Paused);
        assert_eq!(reading.elapsed_seconds, Some(10));
        assert_eq!(reading.duration_seconds, Some(100));
    }

    #[test]
    fn an_untagged_file_is_named_by_its_own_file_name() {
        let reading = parse("state: play\n", "file: Podcasts/episode-12.mp3\n").expect("a reading");

        assert_eq!(reading.display_title(), "episode-12.mp3");
    }

    #[test]
    fn a_password_is_sent_before_the_reading_questions() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let port = listener.local_addr().expect("an address").port();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("one client");
            let mut reader = BufReader::new(stream.try_clone().expect("a clone"));

            stream.write_all(b"OK MPD 0.23.5\n").expect("greeting");

            let mut lines = Vec::new();
            let mut line = String::new();

            while reader.read_line(&mut line).expect("a request") > 0 {
                lines.push(line.trim().to_owned());

                if line.trim() == "close" {
                    break;
                }

                line.clear();
            }

            if lines.first().map(String::as_str) != Some("password \"secret\"") {
                stream
                    .write_all(b"ACK [5@0] {} incorrect password\n")
                    .expect("a refusal");
            } else {
                stream
                    .write_all(
                        b"volume: 70\nstate: play\nOK\nTitle: Nightcall\nArtist: Kavinsky\nOK\n",
                    )
                    .expect("a reading");
            }
        });

        let first = reading("127.0.0.1", port, Some("secret")).expect("an authenticated reading");

        assert_eq!(first.title, "Nightcall");
        assert_eq!(first.state, State::Playing);

        server.join().expect("the server thread");

        assert!(reading("127.0.0.1", port, None).is_none());
    }

    #[test]
    fn a_wrong_password_is_not_a_reading() {
        assert!(parse("ACK [5@0] {} incorrect password\n", "").is_none());
    }

    #[test]
    fn a_host_can_carry_its_password_or_be_a_socket() {
        assert_eq!(split_host(""), (None, "localhost".to_owned()));
        assert_eq!(
            split_host("secret@music.local"),
            (Some("secret".to_owned()), "music.local".to_owned())
        );
        assert_eq!(
            split_host("/run/user/1000/mpd/socket"),
            (None, "/run/user/1000/mpd/socket".to_owned())
        );
        assert_eq!(split_host("music.local"), (None, "music.local".to_owned()));
    }

    #[test]
    fn a_control_word_is_one_line() {
        assert_eq!(Control::Toggle { playing: true }.command(), "pause");
        assert_eq!(Control::Toggle { playing: false }.command(), "play");
        assert_eq!(Control::VolumeUp.command(), "volume +5");
        assert_eq!(escape("a\"b\\c"), "a\\\"b\\\\c");
    }

    #[test]
    fn times_read_like_a_player_counter() {
        assert_eq!(format_time(0), "0:00");
        assert_eq!(format_time(65), "1:05");
        assert_eq!(format_time(3725), "1:02:05");
        assert_eq!(format_time(-5), "0:00");
    }
}
