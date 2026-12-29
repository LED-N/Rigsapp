//! Hears what Counter-Strike 2 and Dota 2 say of the match under way: Valve's "game state integration",
//! made for this. The game reads a small file of its own folder ([`rigsapp_core::game_reports`]) and, as
//! long as it runs, sends what the player sees (life, ammunition, score) to an address of this PC. Nothing
//! is read in the game nor added to it, and only the user's own information comes.
//!
//! The address is listened to only while a keyboard or a screen of the user's shows such matches; it is this
//! PC's own (127.0.0.1): nothing comes from the network. What a browser sends is refused (it names its page:
//! `Origin`), and at worst another program of this PC could show wrong numbers on the keyboard.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rigsapp_core::game_reports::PORT;
use serde_json::Value;

/// The largest report read; those of a player are a few kilobytes.
const MAX_BODY: u64 = 256 * 1024;
const MAX_HEAD: u64 = 8 * 1024;
const PATIENCE: Duration = Duration::from_secs(2);

/// Listens to the games until dropped.
pub struct LiveGames {
    address: SocketAddr,
    stopping: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl LiveGames {
    /// `heard` is called with each report, from this listener's own thread.
    pub fn start(heard: impl FnMut(Value) + Send + 'static) -> io::Result<Self> {
        Self::listen(PORT, heard)
    }

    fn listen(port: u16, mut heard: impl FnMut(Value) + Send + 'static) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let address = listener.local_addr()?;
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopping);
        let thread = thread::Builder::new().name("live games".to_owned()).spawn(move || {
            // Sleeps in `accept` between reports.
            for stream in listener.incoming() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                // A report cut short or malformed is dropped: another comes soon.
                if let Ok(Some(report)) = stream.and_then(|stream| receive(&stream)) {
                    heard(report);
                }
            }
        })?;
        Ok(Self {
            address,
            stopping,
            thread: Some(thread),
        })
    }
}

impl Drop for LiveGames {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Relaxed);
        // Wakes `accept`.
        let woken = TcpStream::connect_timeout(&self.address, PATIENCE).is_ok();
        if let Some(thread) = self.thread.take()
            && woken
        {
            let _ = thread.join();
        }
    }
}

/// Reads one HTTP request and answers it; `None`: nothing for us.
fn receive(stream: &TcpStream) -> io::Result<Option<Value>> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let mut reader = BufReader::new(stream);
    let mut head = Read::take(&mut reader, MAX_HEAD);
    let mut line = String::new();
    head.read_line(&mut line)?;
    let mut wanted = line.starts_with("POST ");
    let mut length = 0;
    loop {
        line.clear();
        if head.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let header = line.trim();
        if header.is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            return Ok(None);
        };
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().unwrap_or(0);
        } else if name.eq_ignore_ascii_case("origin") {
            wanted = false;
        }
    }
    wanted &= (1..=MAX_BODY).contains(&length);
    let mut body = Vec::new();
    if wanted {
        Read::take(&mut reader, length).read_to_end(&mut body)?;
    }
    let status = if wanted { "200 OK" } else { "403 Forbidden" };
    let mut stream = stream;
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )?;
    Ok(serde_json::from_slice(&body).ok())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn send(address: SocketAddr, request: &str) -> String {
        let mut stream = TcpStream::connect(address).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    #[test]
    fn hears_a_report_and_refuses_a_browser() {
        let (told, heard) = mpsc::channel();
        let games = LiveGames::listen(0, move |report| told.send(report).unwrap()).unwrap();
        let post = |headers: &str, body: &str| {
            format!(
                "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\n{headers}Content-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        let body = r#"{"provider": {"appid": 730}}"#;
        assert!(send(games.address, &post("", body)).starts_with("HTTP/1.1 200"));
        assert_eq!(heard.recv_timeout(PATIENCE).unwrap()["provider"]["appid"], 730);

        assert!(send(games.address, &post("Origin: https://example.com\r\n", body)).starts_with("HTTP/1.1 403"));
        assert!(send(games.address, "GET / HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 403"));
        assert!(heard.try_recv().is_err());
        drop(games);
    }
}
