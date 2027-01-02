use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};

use rigsapp_ipc::pipe::{ClientId, Outbox, PipeServer, ServerEvent};
use rigsapp_ipc::protocol::{self, Event, Levels, Message, Meter, Reply, ReplyBody, Request, State};

use crate::app::Wake;
use crate::log;

struct Client {
    process_id: Option<u32>,
    /// Subscribed; `true`: to the levels too.
    subscribed: Option<bool>,
    /// Its program shows a level meter (`watch-levels`).
    watches_levels: bool,
}

pub struct Channel {
    /// Dropped with the channel: sends what is queued, then closes the pipe.
    _server: PipeServer,
    outbox: Outbox,
    incoming: Receiver<ServerEvent>,
    clients: BTreeMap<ClientId, Client>,
    /// The state the subscribers have.
    published: Option<State>,
    /// Shared with the voice: some client wants the levels.
    meters_wanted: Arc<AtomicBool>,
    /// Shared with the voice: some program shows a level meter, and the screen can be seen.
    levels_wanted: Arc<AtomicBool>,
    screen_seen: bool,
    /// The service's own menu shows the voice.
    menu_shows_levels: bool,

    headset_user: Option<(ClientId, Option<u32>)>,
    /// That program has no connection left since the last [`Channel::take_headset_user_gone`].
    headset_user_gone: bool,
}

impl Channel {
    /// Opens the pipe `name`; `wake` asks the tray's thread to call [`Channel::take_requests`].
    pub fn start(
        name: &str,
        wake: Wake,
        meters_wanted: Arc<AtomicBool>,
        levels_wanted: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        let (sender, incoming) = mpsc::channel();
        let server = PipeServer::start(name, move |event| {
            if sender.send(event).is_ok() {
                wake();
            }
        })?;
        Ok(Self {
            outbox: server.outbox(),
            _server: server,
            incoming,
            clients: BTreeMap::new(),
            published: None,
            meters_wanted,
            levels_wanted,
            screen_seen: true,
            menu_shows_levels: false,
            headset_user: None,
            headset_user_gone: false,
        })
    }

    /// The requests received since the last call. Connections, departures and unreadable
    /// messages are dealt with here.
    pub fn take_requests(&mut self) -> Vec<(ClientId, Request)> {
        let mut requests = Vec::new();
        while let Ok(event) = self.incoming.try_recv() {
            match event {
                ServerEvent::Connected { client, process_id } => {
                    self.clients.insert(
                        client,
                        Client {
                            process_id,
                            subscribed: None,
                            watches_levels: false,
                        },
                    );
                }
                ServerEvent::Message { client, bytes } => match protocol::decode_request(&bytes) {
                    Ok(request) => requests.push((client, request)),
                    Err(bad) => {
                        log::line(format_args!(
                            "Unreadable request from {}: {}",
                            self.who(client),
                            bad.error
                        ));
                        self.reply(client, bad.id.unwrap_or(0), ReplyBody::Error { message: bad.error });
                    }
                },
                ServerEvent::Disconnected { client, reason } => {
                    if reason != "closed" {
                        log::line(format_args!(
                            "Local channel: {} disconnected ({reason}).",
                            self.who(client)
                        ));
                    }
                    self.clients.remove(&client);
                    self.update_meters();
                    self.update_levels();
                    if self.headset_user.is_some_and(|user| !self.program_connected(user)) {
                        self.headset_user = None;
                        self.headset_user_gone = true;
                    }
                }
                ServerEvent::Failed(error) => log::line(format_args!("Local channel stopped: {error}")),
            }
        }
        requests
    }

    /// The client's process, for the log.
    pub fn who(&self, client: ClientId) -> String {
        match self.clients.get(&client).and_then(|client| client.process_id) {
            Some(process_id) => format!("process {process_id}"),
            None => format!("client {}", client.0),
        }
    }

    pub fn reply(&self, client: ClientId, id: u32, body: ReplyBody) {
        let message = Message::reply(Reply { id, body });
        self.outbox.send(client, protocol::encode_message(&message));
    }

    /// From now on, `client` gets the state at each change (`state`, the current one, right
    /// away) and, with `meters`, the levels.
    pub fn subscribe(&mut self, client: ClientId, meters: bool, state: State) {
        if let Some(subscriber) = self.clients.get_mut(&client) {
            subscriber.subscribed = Some(meters);
        }
        self.send_event(client, Event::State(Box::new(state.clone())));
        // The others have it already: it is sent after each change.
        self.published = Some(state);
        self.update_meters();
        self.update_levels();
    }

    /// On: `client`'s program shows a level meter, and gets the quick levels on its subscribed
    /// connections; off: no longer.
    pub fn watch_levels(&mut self, client: ClientId, on: bool) {
        if let Some(watcher) = self.clients.get_mut(&client) {
            watcher.watches_levels = on;
        }
        self.update_levels();
    }

    /// The headset plays (or keeps a take) for `client`'s program, until it has no connection
    /// left ([`Channel::take_headset_user_gone`]).
    pub fn set_headset_user(&mut self, client: ClientId) {
        let process_id = self.clients.get(&client).and_then(|client| client.process_id);
        self.headset_user = Some((client, process_id));
        self.headset_user_gone = false;
    }

    /// Whether the program the headset played for left (its window closed) since the last
    /// call.
    pub fn take_headset_user_gone(&mut self) -> bool {
        std::mem::take(&mut self.headset_user_gone)
    }

    /// Whether the program of `(client, process)` still has a connection.
    fn program_connected(&self, (client, process_id): (ClientId, Option<u32>)) -> bool {
        self.clients
            .iter()
            .any(|(&id, other)| id == client || (process_id.is_some() && other.process_id == process_id))
    }

    /// The menu of the tray icon shows the user's voice, or no longer does.
    pub fn show_levels_in_menu(&mut self, shown: bool) {
        self.menu_shows_levels = shown;
        self.update_levels();
    }

    /// Whether anyone may be looking at the screen: the level meters are worth measuring only
    /// then.
    pub fn set_screen_seen(&mut self, seen: bool) {
        self.screen_seen = seen;
        self.update_levels();
    }

    pub fn has_subscribers(&self) -> bool {
        self.clients.values().any(|client| client.subscribed.is_some())
    }

    /// Sends `state` to the subscribers, unless it is the one they have.
    pub fn publish(&mut self, state: State) {
        if self.published.as_ref() == Some(&state) {
            return;
        }
        let subscribers: Vec<ClientId> = self
            .clients
            .iter()
            .filter(|(_, client)| client.subscribed.is_some())
            .map(|(&id, _)| id)
            .collect();
        for client in subscribers {
            self.send_event(client, Event::State(Box::new(state.clone())));
        }
        self.published = Some(state);
    }

    /// Tells the subscribers that the service stops: the pipe closing next is not a crash.
    pub fn publish_stopping(&self) {
        for (&id, client) in &self.clients {
            if client.subscribed.is_some() {
                self.send_event(id, Event::Stopping);
            }
        }
    }

    pub fn publish_meter(&self, meter: Meter) {
        for (&id, client) in &self.clients {
            if client.subscribed == Some(true) {
                self.send_event(id, Event::Meter(meter));
            }
        }
    }

    pub fn publish_levels(&self, levels: Levels) {
        for client in self.level_receivers() {
            self.send_event(client, Event::Levels(levels));
        }
    }

    /// The subscribed connections of the programs that show a level meter.
    fn level_receivers(&self) -> Vec<ClientId> {
        let watchers: Vec<(ClientId, Option<u32>)> = self
            .clients
            .iter()
            .filter(|(_, client)| client.watches_levels)
            .map(|(&id, client)| (id, client.process_id))
            .collect();
        self.clients
            .iter()
            .filter(|&(&id, client)| {
                client.subscribed.is_some()
                    && watchers.iter().any(|&(watcher, process_id)| {
                        watcher == id || (process_id.is_some() && process_id == client.process_id)
                    })
            })
            .map(|(&id, _)| id)
            .collect()
    }

    fn send_event(&self, client: ClientId, event: Event) {
        self.outbox
            .send(client, protocol::encode_message(&Message::Event(event)));
    }

    fn update_meters(&self) {
        let wanted = self.clients.values().any(|client| client.subscribed == Some(true));
        self.meters_wanted.store(wanted, Ordering::Relaxed);
    }

    fn update_levels(&self) {
        let wanted = self.screen_seen && (self.menu_shows_levels || !self.level_receivers().is_empty());
        self.levels_wanted.store(wanted, Ordering::Relaxed);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::sync::mpsc::RecvTimeoutError;
    use std::thread;
    use std::time::Duration;

    use rigsapp_ipc::protocol::{Listening, MicrophoneState, PROTOCOL, RequestBody, Status};
    use rigsapp_ipc::{Client, ClientError};

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    fn state(status: Status) -> State {
        State {
            microphone: MicrophoneState {
                on: status != Status::Off,
                bypass: false,
                chosen: Some("Microphone (Yeti Classic)".to_owned()),
                preset: Some("voice-clean".to_owned()),
                preset_revision: 0,
                status,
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
            lights: rigsapp_ipc::protocol::LightsState::default(),
            lamps: rigsapp_ipc::LampsState::default(),
            equalizer: rigsapp_ipc::EqualizerState::default(),
            mix_rules: rigsapp_core::mix_rules::MixRules::default(),
            habits: rigsapp_core::habits::Habits::default(),
        }
    }

    /// Answers the next request as the tray would (hello and subscribe only).
    fn answer_next(channel: &mut Channel, woken: &Receiver<()>, current: &State) -> RequestBody {
        loop {
            woken.recv_timeout(WAIT).expect("woken by the pipe");
            if let Some((client, request)) = channel.take_requests().into_iter().next() {
                let body = match &request.body {
                    RequestBody::Hello { .. } => ReplyBody::Welcome {
                        protocol: PROTOCOL,
                        service: "test".to_owned(),
                    },
                    RequestBody::Subscribe { meters } => {
                        channel.subscribe(client, *meters, current.clone());
                        ReplyBody::Done { warnings: Vec::new() }
                    }
                    RequestBody::WatchLevels { on } => {
                        channel.watch_levels(client, *on);
                        ReplyBody::Done { warnings: Vec::new() }
                    }
                    RequestBody::Listen { to: Listening::Live } => {
                        channel.set_headset_user(client);
                        ReplyBody::Done { warnings: Vec::new() }
                    }
                    _ => ReplyBody::Error {
                        message: "not in this test".to_owned(),
                    },
                };
                channel.reply(client, request.id, body);
                return request.body;
            }
        }
    }

    #[test]
    fn subscribers_get_each_new_state_once() {
        let name = format!(r"\\.\pipe\Rigsapp.Test-{}-service-channel", std::process::id());
        let (wake, woken) = mpsc::channel();
        let meters_wanted = Arc::new(AtomicBool::new(false));
        let levels_wanted = Arc::new(AtomicBool::new(false));
        let mut channel = Channel::start(
            &name,
            Arc::new(move || {
                let _ = wake.send(());
            }),
            Arc::clone(&meters_wanted),
            Arc::clone(&levels_wanted),
        )
        .unwrap();

        let (go_on, client_may_leave) = mpsc::channel::<()>();
        let client = thread::spawn(move || -> Result<Vec<Event>, ClientError> {
            let mut client = Client::connect_to(&name, "test")?;
            client.request(RequestBody::Subscribe { meters: true })?;
            // As Rigsapp's window does: a level meter asked for on another connection of the
            // same program.
            let mut commands = Client::connect_to(&name, "test commands")?;
            commands.request(RequestBody::WatchLevels { on: true })?;
            let mut events = Vec::new();
            for _ in 0..5 {
                events.extend(client.next_event(Some(WAIT))?);
            }
            // Leaves once told.
            let _ = client_may_leave.recv_timeout(WAIT);
            Ok(events)
        });

        let starting = state(Status::Starting);
        assert!(matches!(
            answer_next(&mut channel, &woken, &starting),
            RequestBody::Hello { .. }
        ));
        assert!(!channel.has_subscribers());
        assert!(matches!(
            answer_next(&mut channel, &woken, &starting),
            RequestBody::Subscribe { meters: true }
        ));
        assert!(channel.has_subscribers());
        assert!(meters_wanted.load(Ordering::Relaxed), "the voice now sends the levels");
        assert!(!levels_wanted.load(Ordering::Relaxed), "no level meter on screen yet");
        assert!(matches!(
            answer_next(&mut channel, &woken, &starting),
            RequestBody::Hello { .. }
        ));
        assert!(matches!(
            answer_next(&mut channel, &woken, &starting),
            RequestBody::WatchLevels { on: true }
        ));
        assert!(levels_wanted.load(Ordering::Relaxed), "now measured");
        channel.set_screen_seen(false);
        assert!(!levels_wanted.load(Ordering::Relaxed), "no one can see the screen");
        channel.set_screen_seen(true);
        assert!(levels_wanted.load(Ordering::Relaxed), "seen again");

        // The same state again: not sent. A new one: sent once.
        channel.publish(starting.clone());
        let running = state(Status::Running {
            input: "Microphone (Yeti Classic)".to_owned(),
            output: "CABLE Input (VB-Audio Virtual Cable)".to_owned(),
        });
        channel.publish(running.clone());
        channel.publish(running.clone());
        let meter = Meter {
            input_dbfs: -25.0,
            output_dbfs: -14.0,
            buffer_ms: 25.0,
            load: 0.015,
        };
        channel.publish_meter(meter);
        let levels = Levels {
            input_dbfs: -20.0,
            output_dbfs: -12.0,
        };
        channel.publish_levels(levels);
        channel.publish_stopping();

        go_on.send(()).unwrap();
        let events = client.join().unwrap().unwrap();
        assert_eq!(
            events,
            [
                Event::State(Box::new(starting)),
                Event::State(Box::new(running)),
                Event::Meter(meter),
                Event::Levels(levels),
                Event::Stopping
            ]
        );

        // Gone: no one wants the levels any more.
        loop {
            match woken.recv_timeout(WAIT) {
                Ok(()) => {
                    channel.take_requests();
                    if !channel.has_subscribers() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => panic!("the client never left"),
            }
        }
        assert!(!meters_wanted.load(Ordering::Relaxed));
        assert!(!levels_wanted.load(Ordering::Relaxed));
    }

    /// Reads the channel until `count` clients are left.
    fn wait_for_clients(channel: &mut Channel, woken: &Receiver<()>, count: usize) {
        while channel.clients.len() != count {
            woken.recv_timeout(WAIT).expect("a client left");
            channel.take_requests();
        }
    }

    #[test]
    fn the_headset_user_leaves_with_its_last_connection() {
        let name = format!(r"\\.\pipe\Rigsapp.Test-{}-headset-user", std::process::id());
        let (wake, woken) = mpsc::channel();
        let mut channel = Channel::start(
            &name,
            Arc::new(move || {
                let _ = wake.send(());
            }),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

        let (next, wait_next) = mpsc::channel::<()>();
        let client = thread::spawn(move || -> Result<(), ClientError> {
            // As Rigsapp's window: one connection for the events, one for the requests.
            let events = Client::connect_to(&name, "test events")?;
            let mut commands = Client::connect_to(&name, "test commands")?;
            commands.request(RequestBody::Listen { to: Listening::Live })?;
            let _ = wait_next.recv_timeout(WAIT);
            drop(commands);
            let _ = wait_next.recv_timeout(WAIT);
            drop(events);
            Ok(())
        });

        let current = state(Status::Off);
        for _ in 0..2 {
            assert!(matches!(
                answer_next(&mut channel, &woken, &current),
                RequestBody::Hello { .. }
            ));
        }
        assert_eq!(
            answer_next(&mut channel, &woken, &current),
            RequestBody::Listen { to: Listening::Live }
        );
        assert!(!channel.take_headset_user_gone());

        // The connection that asked leaves; its program still has one.
        next.send(()).unwrap();
        wait_for_clients(&mut channel, &woken, 1);
        assert!(!channel.take_headset_user_gone(), "the window is still there");

        // The window closed.
        next.send(()).unwrap();
        wait_for_clients(&mut channel, &woken, 0);
        assert!(channel.take_headset_user_gone());
        assert!(!channel.take_headset_user_gone(), "said once");
        client.join().unwrap().unwrap();
    }
}
