//! A Windows named pipe in message mode: each `send` arrives whole, as one message, on the
//! other side.
//!
//! - Only the current user can open it (its security descriptor names that user alone, as
//!   owner too), never from the network (`PIPE_REJECT_REMOTE_CLIENTS`), and a server refuses a
//!   name another program already holds (`FILE_FLAG_FIRST_PIPE_INSTANCE`).
//! - A client checks that the pipe belongs to its own user (or to Windows: [`Audience`]), and lets the server identify it,
//!   never act as it (`SECURITY_IDENTIFICATION`).
//! - [`PipeServer`] runs one thread, asleep in the system until a client connects or writes, or
//!   the program has something to send ([`Outbox`]): 0 % CPU at rest. At most [`MAX_CLIENTS`]
//!   at a time; a client that sends more than [`MAX_MESSAGE_BYTES`] at once, or does not read
//!   what it is sent (more than [`MAX_QUEUED`] messages waiting), is disconnected.

use std::time::Duration;

pub use crate::protocol::MAX_MESSAGE_BYTES;

#[cfg(windows)]
mod win32;
#[cfg(windows)]
pub use win32::{Outbox, PipeClient, PipeServer, session_id};

/// Clients connected at the same time; the next one waits for a place.
pub const MAX_CLIENTS: usize = 8;
/// Messages waiting for a client to read them.
pub const MAX_QUEUED: usize = 64;
/// When the server stops, how long what it still has to send may take.
pub const FLUSH_TIME: Duration = Duration::from_millis(500);

/// A connected client, numbered by the server from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClientId(pub u64);

/// Whom a pipe is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// A program of the current user, for that user alone.
    CurrentUser,
    /// A service of the system, for whoever is logged in at this PC (never from the network).
    EveryoneHere,
}

/// What happens on the server's side, reported from its thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerEvent {
    Connected {
        client: ClientId,
        /// The client's process, when Windows tells.
        process_id: Option<u32>,
    },
    Message {
        client: ClientId,
        bytes: Vec<u8>,
    },
    /// Gone: it closed the pipe, or the server closed it (`reason`).
    Disconnected {
        client: ClientId,
        reason: &'static str,
    },
    /// The server stopped working (it no longer waits for anything): why.
    Failed(String),
}

#[cfg(not(windows))]
mod unsupported {
    use std::io;

    use super::*;

    fn unsupported() -> io::Error {
        io::Error::new(io::ErrorKind::Unsupported, "the local channel needs Windows")
    }

    pub fn session_id() -> io::Result<u32> {
        Err(unsupported())
    }

    pub struct PipeServer;

    #[derive(Clone)]
    pub struct Outbox;

    impl PipeServer {
        pub fn start(_name: &str, _on_event: impl FnMut(ServerEvent) + Send + 'static) -> io::Result<Self> {
            Err(unsupported())
        }

        pub fn start_for(
            _name: &str,
            _audience: Audience,
            _on_event: impl FnMut(ServerEvent) + Send + 'static,
        ) -> io::Result<Self> {
            Err(unsupported())
        }

        pub fn outbox(&self) -> Outbox {
            Outbox
        }
    }

    impl Outbox {
        pub fn send(&self, _client: ClientId, _bytes: Vec<u8>) {}

        pub fn close(&self, _client: ClientId) {}
    }

    pub struct PipeClient;

    impl PipeClient {
        pub fn connect(_name: &str, _timeout: Duration) -> io::Result<Self> {
            Err(unsupported())
        }

        pub fn connect_to(_name: &str, _audience: Audience, _timeout: Duration) -> io::Result<Self> {
            Err(unsupported())
        }

        pub fn server_process_id(&self) -> Option<u32> {
            None
        }

        pub fn send(&mut self, _bytes: &[u8]) -> io::Result<()> {
            Err(unsupported())
        }

        pub fn receive(&mut self, _timeout: Option<Duration>) -> io::Result<Option<Vec<u8>>> {
            Err(unsupported())
        }
    }
}
#[cfg(not(windows))]
pub use unsupported::{Outbox, PipeClient, PipeServer, session_id};

/// A pipe name for tests, unique to this process and `tag` (never the service's).
#[cfg(test)]
pub(crate) fn test_name(tag: &str) -> String {
    format!(r"\\.\pipe\Rigsapp.Test-{}-{tag}", std::process::id())
}

#[cfg(all(test, windows))]
mod tests {
    use std::io;
    use std::sync::mpsc::{self, Receiver};
    use std::thread;
    use std::time::Instant;

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    fn server(tag: &str) -> (PipeServer, Receiver<ServerEvent>, String) {
        let name = test_name(tag);
        let (sender, events) = mpsc::channel();
        let server = PipeServer::start(&name, move |event| {
            let _ = sender.send(event);
        })
        .unwrap();
        (server, events, name)
    }

    fn next(events: &Receiver<ServerEvent>) -> ServerEvent {
        events.recv_timeout(WAIT).expect("an event from the server")
    }

    fn connected(events: &Receiver<ServerEvent>) -> ClientId {
        match next(events) {
            ServerEvent::Connected { client, process_id } => {
                assert_eq!(process_id, Some(std::process::id()));
                client
            }
            other => panic!("expected a connection, got {other:?}"),
        }
    }

    fn message(events: &Receiver<ServerEvent>) -> (ClientId, Vec<u8>) {
        match next(events) {
            ServerEvent::Message { client, bytes } => (client, bytes),
            other => panic!("expected a message, got {other:?}"),
        }
    }

    #[test]
    fn messages_go_both_ways_whole() {
        let (server, events, name) = server("both-ways");
        let mut client = PipeClient::connect(&name, WAIT).unwrap();
        assert_eq!(client.server_process_id(), Some(std::process::id()));
        let id = connected(&events);

        client.send(b"hello").unwrap();
        // Larger than a typical pipe buffer, still one message.
        let big = vec![b'x'; 60_000];
        client.send(&big).unwrap();
        assert_eq!(message(&events), (id, b"hello".to_vec()));
        assert_eq!(message(&events), (id, big));

        server.outbox().send(id, b"welcome".to_vec());
        server.outbox().send(id, b"again".to_vec());
        assert_eq!(client.receive(Some(WAIT)).unwrap(), Some(b"welcome".to_vec()));
        assert_eq!(client.receive(Some(WAIT)).unwrap(), Some(b"again".to_vec()));
        // Nothing more: a timeout, and the same read keeps waiting for the next message.
        assert_eq!(client.receive(Some(Duration::from_millis(50))).unwrap(), None);
        server.outbox().send(id, b"later".to_vec());
        assert_eq!(client.receive(Some(WAIT)).unwrap(), Some(b"later".to_vec()));
    }

    #[test]
    fn each_client_gets_its_own_replies() {
        let (server, events, name) = server("several");
        let mut clients = Vec::new();
        for _ in 0..3 {
            let client = PipeClient::connect(&name, WAIT).unwrap();
            clients.push((connected(&events), client));
        }
        for (index, (_, client)) in clients.iter_mut().enumerate() {
            client.send(format!("from {index}").as_bytes()).unwrap();
        }
        for _ in 0..3 {
            let (id, bytes) = message(&events);
            server.outbox().send(id, bytes);
        }
        for (index, (_, client)) in clients.iter_mut().enumerate() {
            assert_eq!(
                client.receive(Some(WAIT)).unwrap(),
                Some(format!("from {index}").into_bytes())
            );
        }
    }

    #[test]
    fn a_client_that_leaves_is_reported() {
        let (_server, events, name) = server("leaves");
        let client = PipeClient::connect(&name, WAIT).unwrap();
        let id = connected(&events);
        drop(client);
        assert_eq!(
            next(&events),
            ServerEvent::Disconnected {
                client: id,
                reason: "closed"
            }
        );
    }

    #[test]
    fn too_big_a_message_closes_the_client() {
        let (_server, events, name) = server("too-big");
        let mut client = PipeClient::connect(&name, WAIT).unwrap();
        let id = connected(&events);
        // The client side refuses it first.
        assert_eq!(
            client.send(&vec![0; MAX_MESSAGE_BYTES + 1]).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        // A client that does not check: the server closes it.
        client.send_unchecked(&vec![0; MAX_MESSAGE_BYTES + 1]).unwrap();
        assert_eq!(
            next(&events),
            ServerEvent::Disconnected {
                client: id,
                reason: "message too big"
            }
        );
        assert!(client.receive(Some(WAIT)).is_err(), "closed");
    }

    #[test]
    fn a_client_waits_for_a_free_place() {
        let (_server, events, name) = server("full");
        let mut clients = Vec::new();
        for _ in 0..MAX_CLIENTS {
            clients.push(PipeClient::connect(&name, WAIT).unwrap());
            connected(&events);
        }
        let started = Instant::now();
        let refused = PipeClient::connect(&name, Duration::from_millis(200))
            .err()
            .expect("no place");
        assert_eq!(refused.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() >= Duration::from_millis(150));

        // A place frees up: the next client gets it.
        clients.pop();
        assert!(matches!(next(&events), ServerEvent::Disconnected { .. }));
        // Kept: one that leaves before the server's thread sees it is never reported.
        let _client = PipeClient::connect(&name, WAIT).unwrap();
        connected(&events);
    }

    #[test]
    fn clients_that_leave_at_once_never_close_the_channel() {
        let (_server, events, name) = server("hasty");
        thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..500 {
                        // Always there for the next one: neither missing nor out of places.
                        drop(PipeClient::connect(&name, WAIT).unwrap());
                    }
                });
            }
        });
        let mut client = PipeClient::connect(&name, WAIT).unwrap();
        client.send(b"still here").unwrap();
        loop {
            if let ServerEvent::Message { bytes, .. } = next(&events) {
                assert_eq!(bytes, b"still here");
                break;
            }
        }
    }

    #[test]
    fn stopping_sends_what_is_waiting_then_closes() {
        let (server, events, name) = server("stop");
        let mut client = PipeClient::connect(&name, WAIT).unwrap();
        let id = connected(&events);
        server.outbox().send(id, b"bye".to_vec());
        drop(server);
        assert_eq!(client.receive(Some(WAIT)).unwrap(), Some(b"bye".to_vec()));
        let closed = client.receive(Some(WAIT)).unwrap_err();
        assert_eq!(closed.kind(), io::ErrorKind::BrokenPipe, "{closed}");
        // The name is free again.
        assert_eq!(
            PipeClient::connect(&name, Duration::from_millis(100))
                .err()
                .map(|error| error.kind()),
            Some(io::ErrorKind::NotFound)
        );
    }

    #[test]
    fn a_name_in_use_is_refused() {
        let (_server, _events, name) = server("in-use");
        assert!(PipeServer::start(&name, |_| {}).is_err());
    }

    #[test]
    fn a_missing_service_is_told_at_once() {
        let started = Instant::now();
        let error = PipeClient::connect(&test_name("nobody"), WAIT)
            .err()
            .expect("no server");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn many_connections_in_a_row() {
        let (server, events, name) = server("many");
        for round in 0..300u32 {
            let mut client = PipeClient::connect(&name, WAIT).unwrap();
            let id = connected(&events);
            client.send(&round.to_le_bytes()).unwrap();
            let (_, bytes) = message(&events);
            server.outbox().send(id, bytes);
            assert_eq!(client.receive(Some(WAIT)).unwrap(), Some(round.to_le_bytes().to_vec()));
            drop(client);
            assert!(matches!(next(&events), ServerEvent::Disconnected { .. }));
        }
    }

    #[test]
    fn a_client_that_does_not_read_is_closed() {
        let (server, events, name) = server("not-reading");
        let _client = PipeClient::connect(&name, WAIT).unwrap();
        let id = connected(&events);
        // 64 KB messages: Windows' buffer fills up, then the queue.
        for _ in 0..MAX_QUEUED + 8 {
            server.outbox().send(id, vec![b'x'; MAX_MESSAGE_BYTES]);
        }
        assert_eq!(
            next(&events),
            ServerEvent::Disconnected {
                client: id,
                reason: "not reading"
            }
        );
    }
}
