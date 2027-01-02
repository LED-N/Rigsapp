//! What a client of the service uses: connect (which checks the version), send requests and
//! wait for their replies, receive events.

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::time::{Duration, Instant};

use crate::pipe::PipeClient;
use crate::protocol::{self, Event, Message, PROTOCOL, ReplyBody, Request, RequestBody};

/// How long to wait for a free place in the service.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// How long to wait for each reply.
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum ClientError {
    /// No service runs in this Windows session.
    NotRunning,
    /// The service running speaks another version (from another build).
    Version {
        service: String,
        protocol: u32,
    },
    /// The service refused the request: why.
    Refused(String),
    /// The service closed the channel: it stopped.
    Closed,
    /// No answer in time.
    TimedOut,
    /// A message that could not be read.
    Protocol(String),
    Io(io::Error),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning => write!(f, "Rigsapp's service is not running"),
            Self::Version { service, protocol } => write!(
                f,
                "the service running is version {service} (protocol {protocol}), this program speaks \
                 protocol {PROTOCOL}: restart the service"
            ),
            Self::Refused(message) => write!(f, "{message}"),
            Self::Closed => write!(f, "the service closed the channel (it stopped)"),
            Self::TimedOut => write!(f, "the service did not answer in time"),
            Self::Protocol(message) => write!(f, "{message}"),
            Self::Io(error) => write!(f, "local channel: {error}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<io::Error> for ClientError {
    fn from(error: io::Error) -> Self {
        // 109 ERROR_BROKEN_PIPE, 232 ERROR_NO_DATA, 233 ERROR_PIPE_NOT_CONNECTED: the other end
        // closed the pipe.
        match (error.kind(), error.raw_os_error()) {
            (io::ErrorKind::BrokenPipe, _) | (_, Some(109 | 232 | 233)) => Self::Closed,
            (io::ErrorKind::NotFound, _) => Self::NotRunning,
            (io::ErrorKind::TimedOut, _) => Self::TimedOut,
            _ => Self::Io(error),
        }
    }
}

pub struct Client {
    pipe: PipeClient,
    next_id: u32,
    /// Events that came while waiting for a reply.
    events: VecDeque<Event>,
    service_version: String,
    service_protocol: u32,
}

impl Client {
    /// Connects to the service of this Windows session; `client` names the program and its
    /// version, for the service's log.
    pub fn connect(client: &str) -> Result<Self, ClientError> {
        Self::connect_to(&crate::service_pipe_name()?, client)
    }

    /// Connects to the pipe `name` (tests use their own).
    pub fn connect_to(name: &str, client: &str) -> Result<Self, ClientError> {
        let this = Self::open(name, client)?;
        if this.service_protocol != PROTOCOL {
            return Err(ClientError::Version {
                service: this.service_version,
                protocol: this.service_protocol,
            });
        }
        Ok(this)
    }

    /// Connects even to a service of another version: only for what every version reads the
    /// same way (`quit`), to stop a service from an older build.
    pub fn connect_any_version(client: &str) -> Result<Self, ClientError> {
        Self::open(&crate::service_pipe_name()?, client)
    }

    /// Connects and says hello, whatever the service's version.
    fn open(name: &str, client: &str) -> Result<Self, ClientError> {
        let pipe = PipeClient::connect(name, CONNECT_TIMEOUT)?;
        let mut this = Self {
            pipe,
            next_id: 1,
            events: VecDeque::new(),
            service_version: String::new(),
            service_protocol: 0,
        };
        let hello = RequestBody::Hello {
            protocol: PROTOCOL,
            client: client.to_owned(),
        };
        match this.request(hello)? {
            ReplyBody::Welcome { protocol, service } => {
                this.service_version = service;
                this.service_protocol = protocol;
            }
            other => return Err(ClientError::Protocol(format!("unexpected answer to hello: {other:?}"))),
        }
        Ok(this)
    }

    pub fn service_version(&self) -> &str {
        &self.service_version
    }

    pub fn service_process_id(&self) -> Option<u32> {
        self.pipe.server_process_id()
    }

    /// Sends a request and waits for its reply; events that come meanwhile are kept for
    /// [`Client::next_event`]. An error reply comes back as [`ClientError::Refused`].
    pub fn request(&mut self, body: RequestBody) -> Result<ReplyBody, ClientError> {
        self.request_waiting(body, REPLY_TIMEOUT)
    }

    /// [`Client::request`] for a request that takes longer than most (`timeout` instead of
    /// 5 s): applying a profile talks to each device.
    pub fn request_waiting(&mut self, body: RequestBody, timeout: Duration) -> Result<ReplyBody, ClientError> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.pipe.send(&protocol::encode_request(&Request { id, body }))?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let bytes = self.pipe.receive(Some(left))?.ok_or(ClientError::TimedOut)?;
            match protocol::decode_message(&bytes).map_err(ClientError::Protocol)? {
                Message::Reply(reply) if reply.id == id => {
                    return match reply.body {
                        ReplyBody::Error { message } => Err(ClientError::Refused(message)),
                        body => Ok(body),
                    };
                }
                // The reply to an earlier request, given up on.
                Message::Reply(_) => {}
                Message::Event(event) => self.events.push_back(event),
            }
        }
    }

    /// The next event (those kept first), waiting at most `timeout` (`None`: as long as it
    /// takes); `Ok(None)` when none came in time.
    pub fn next_event(&mut self, timeout: Option<Duration>) -> Result<Option<Event>, ClientError> {
        if let Some(event) = self.events.pop_front() {
            return Ok(Some(event));
        }
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        loop {
            let left = deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
            let Some(bytes) = self.pipe.receive(left)? else {
                return Ok(None);
            };
            match protocol::decode_message(&bytes).map_err(ClientError::Protocol)? {
                Message::Event(event) => return Ok(Some(event)),
                Message::Reply(_) => {}
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::sync::mpsc;
    use std::thread;

    use super::*;
    use crate::pipe::{PipeServer, ServerEvent, test_name};
    use crate::protocol::{MicrophoneState, Reply, State, Status, decode_request, encode_message};

    fn state(on: bool) -> State {
        State {
            microphone: MicrophoneState {
                on,
                bypass: false,
                chosen: None,
                preset: None,
                preset_revision: 0,
                status: if on { Status::Starting } else { Status::Off },
                can_undo: false,
                muted: false,
                disguise: None,
                headset: None,
            },
            autostart: false,
            taskbar_battery: false,
            profile: None,
            game_profile: None,
            batteries: Vec::new(),
            devices: Vec::new(),
            inventory: Vec::new(),
            mouse_revision: 0,
            keyboard_revision: 0,
            headset_revision: 0,
            setup_revision: 0,
            logitech: Vec::new(),
            logitech_revision: 0,
            cooling: false,
            decks: Vec::new(),
            deck_revision: 0,
            sounds_revision: 0,
            sounds_playing: Vec::new(),
            lights: crate::protocol::LightsState::default(),
            lamps: crate::protocol::LampsState::default(),
            equalizer: crate::protocol::EqualizerState::default(),
            mix_rules: rigsapp_core::mix_rules::MixRules::default(),
            habits: rigsapp_core::habits::Habits::default(),
        }
    }

    /// A service that answers hello with `protocol`, then each request with an event followed
    /// by its reply.
    fn fake_service(tag: &str, protocol: u32) -> (PipeServer, String) {
        let name = test_name(tag);
        let (sender, events) = mpsc::channel();
        let server = PipeServer::start(&name, move |event| {
            let _ = sender.send(event);
        })
        .unwrap();
        let outbox = server.outbox();
        thread::spawn(move || {
            while let Ok(event) = events.recv() {
                let ServerEvent::Message { client, bytes } = event else {
                    continue;
                };
                let request = decode_request(&bytes).unwrap();
                let body = match request.body {
                    RequestBody::Hello { .. } => ReplyBody::Welcome {
                        protocol,
                        service: "9.9.9".to_owned(),
                    },
                    RequestBody::SetMicrophoneOn { on } => {
                        outbox.send(
                            client,
                            encode_message(&Message::Event(Event::State(Box::new(state(on))))),
                        );
                        ReplyBody::Done { warnings: Vec::new() }
                    }
                    _ => ReplyBody::Error {
                        message: "not here".to_owned(),
                    },
                };
                outbox.send(client, encode_message(&Message::reply(Reply { id: request.id, body })));
            }
        });
        (server, name)
    }

    #[test]
    fn requests_get_their_replies_and_events_are_kept() {
        let (_service, name) = fake_service("client", PROTOCOL);
        let mut client = Client::connect_to(&name, "test").unwrap();
        assert_eq!(client.service_version(), "9.9.9");
        assert_eq!(client.service_process_id(), Some(std::process::id()));

        let reply = client.request(RequestBody::SetMicrophoneOn { on: true }).unwrap();
        assert_eq!(reply, ReplyBody::Done { warnings: Vec::new() });
        assert_eq!(
            client.next_event(Some(Duration::ZERO)).unwrap(),
            Some(Event::State(Box::new(state(true)))),
            "the event that came before the reply"
        );
        assert_eq!(client.next_event(Some(Duration::from_millis(50))).unwrap(), None);

        match client.request(RequestBody::Quit) {
            Err(ClientError::Refused(message)) => assert_eq!(message, "not here"),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn another_version_is_refused() {
        let (_service, name) = fake_service("version", PROTOCOL + 1);
        match Client::connect_to(&name, "test") {
            Err(ClientError::Version { service, protocol }) => {
                assert_eq!((service.as_str(), protocol), ("9.9.9", PROTOCOL + 1));
            }
            other => panic!("expected a version error, got {:?}", other.err()),
        }
        // Still reachable, to be stopped.
        let client = Client::open(&name, "test").unwrap();
        assert_eq!(client.service_version(), "9.9.9");
    }

    #[test]
    fn says_when_the_service_is_not_running_or_stops() {
        assert!(matches!(
            Client::connect_to(&test_name("absent"), "test"),
            Err(ClientError::NotRunning)
        ));
        let (service, name) = fake_service("stops", PROTOCOL);
        let mut client = Client::connect_to(&name, "test").unwrap();
        drop(service);
        assert!(matches!(client.next_event(None), Err(ClientError::Closed)));
    }
}
