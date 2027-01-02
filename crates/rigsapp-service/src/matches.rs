//! The match being played, whatever its game, and how each keyboard shows it, as the user chose.
//!
//! Each game is followed in its own way, and only while a keyboard or a small screen shows its matches:
//! - League of Legends is asked twice a second during a match ([`rigsapp_devices::league`]);
//! - Rocket League speaks by itself to whoever listens;
//! - Counter-Strike 2 and Dota 2 send their reports here ([`crate::live_game`]);
//! - the others tell nobody, and are read on the screen ([`crate::game_screen`]).
//!
//! The first two have a thread that sleeps until the game comes to the front (`tray.rs` knows), and again
//! once it is closed.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Read};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::matches::{Game, Look, Looks, Match, counter_strike, dota, league, rocket_league};
use rigsapp_core::{game_reports, process_list, storage};
use rigsapp_devices::league::Reader;
use serde_json::Value;

use crate::app::Wake;
use crate::game_screen;
use crate::live_game::LiveGames;
use crate::log;

const FILE: &str = "matches.json";
const MAX_FILE: u64 = 64 * 1024;

/// Between two questions, during a match.
const PACE: Duration = Duration::from_millis(500);
/// The same while the game loads, or shows somebody else's match.
const SLOW: Duration = Duration::from_secs(2);
/// How many questions in a row the game may leave without an answer before the match counts as over.
const SILENT: u32 = 6;
/// Valve's games report at least every 20 seconds: without news for longer, the match is over.
const SILENCE: Duration = Duration::from_secs(45);
/// How long Rocket League is listened to before looking whether somebody still wants to know.
const LISTEN: Duration = Duration::from_secs(1);
/// The most a message of Rocket League can take; they are a few kilobytes.
const MAX_MESSAGE: usize = 1024 * 1024;

/// What the user chose, by keyboard.
#[derive(Default)]
pub struct Choices {
    all: BTreeMap<String, Looks>,
    file: Option<PathBuf>,
}

impl Choices {
    /// The pages no longer offer the matches: one turned on with an earlier version could not be turned
    /// off any more. So none is, until somebody asks again (`rigsapp-cli`).
    pub fn load() -> Self {
        match storage::folder() {
            Ok(folder) => {
                let mut choices = Self::at(folder.join(FILE));
                choices.all.clear();
                choices
            }
            Err(error) => {
                log::line(format_args!("Matches: the choices are not kept: {error}."));
                Self::default()
            }
        }
    }

    pub fn at(file: PathBuf) -> Self {
        Self {
            all: storage::load_mended(&file, MAX_FILE),
            file: Some(file),
        }
    }

    pub fn of(&self, device: &str) -> Looks {
        self.all.get(device).cloned().unwrap_or_default()
    }

    pub fn set(&mut self, device: &str, game: Game, look: Look) -> Result<(), String> {
        let mut looks = self.of(device);
        if looks.of(game) == look {
            return Ok(());
        }
        looks.set(game, look);
        let mut all = self.all.clone();
        all.insert(device.to_owned(), looks);
        if let Some(file) = &self.file {
            storage::save(file, &all).map_err(|error| format!("the choice could not be saved: {error}"))?;
        }
        self.all = all;
        Ok(())
    }
}

/// The match being played, as long as somebody wants to know.
pub struct Matches {
    wake: Wake,
    tell: Sender<News>,
    told: Receiver<News>,
    league: Option<Following>,
    rocket_league: Option<Following>,
    valve: Option<LiveGames>,
    /// Told which of these games is in front, or that none is.
    screen: Option<Sender<Option<Game>>>,
    /// Those somebody wants to know about.
    wanted: BTreeSet<Game>,
    /// What was last told.
    now: Option<Match>,
}

/// Who speaks, and the match, or none any more.
type News = (Source, Option<Match>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    League,
    RocketLeague,
    Valve,
    Screen,
}

impl Source {
    fn of(game: Game) -> Self {
        match game {
            Game::League => Self::League,
            Game::RocketLeague => Self::RocketLeague,
            Game::CounterStrike | Game::Dota => Self::Valve,
            Game::Fortnite | Game::Warzone | Game::Apex | Game::Overwatch | Game::Minecraft => Self::Screen,
        }
    }
}

/// A thread that follows a game. Told when the game may have started; dropped, the thread stops.
struct Following(Sender<()>);

impl Following {
    /// `follow` returns once its receiver is closed.
    fn start(name: &str, follow: impl FnOnce(&Receiver<()>) + Send + 'static) -> Option<Self> {
        let (look, looks) = mpsc::channel();
        match thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || follow(&looks))
        {
            Ok(_) => {
                // A match may be under way.
                let _ = look.send(());
                Some(Self(look))
            }
            Err(error) => {
                log::line(format_args!("Matches: the {name} cannot be followed: {error}."));
                None
            }
        }
    }
}

impl Matches {
    pub fn new(wake: Wake) -> Self {
        let (tell, told) = mpsc::channel();
        Self {
            wake,
            tell,
            told,
            league: None,
            rocket_league: None,
            valve: None,
            screen: None,
            wanted: BTreeSet::new(),
            now: None,
        }
    }

    /// The games somebody wants to know about. `true`: the match shown is of none of them any more, it must
    /// go.
    pub fn want(&mut self, games: &BTreeSet<Game>) -> bool {
        let wanted = |source| games.iter().any(|game| Source::of(*game) == source);
        if !wanted(Source::League) {
            self.league = None;
        } else if self.league.is_none() {
            let mut tell = self.teller(Source::League);
            self.league = Following::start("league match", move |looks| {
                let mut reader = Reader::default();
                watch(
                    looks,
                    &mut || reader.read(),
                    &|| runs(Game::League),
                    &mut |game| tell(game.map(|game| Match::League(Box::new(game)))),
                    (PACE, SLOW),
                );
            });
        }
        if !wanted(Source::RocketLeague) {
            self.rocket_league = None;
        } else if self.rocket_league.is_none() {
            let mut tell = self.teller(Source::RocketLeague);
            self.rocket_league = Following::start("rocket league match", move |looks| {
                hear(
                    looks,
                    &game_reports::rocket_league_port,
                    &|| runs(Game::RocketLeague),
                    &mut |game| tell(game.map(|game| Match::RocketLeague(Box::new(game)))),
                    SLOW,
                );
            });
        }
        if !wanted(Source::Valve) {
            self.valve = None;
        } else if self.valve.is_none() {
            game_reports::renew();
            match self.listen() {
                Ok(valve) => self.valve = Some(valve),
                Err(error) => log::line(format_args!("Matches: Valve's games cannot be heard: {error}.")),
            }
        }
        if !wanted(Source::Screen) {
            self.screen = None;
        } else if self.screen.is_none() {
            self.screen = self.look();
        }
        self.wanted.clone_from(games);
        let gone = self.now.as_ref().is_some_and(|now| !games.contains(&now.game()));
        if gone {
            self.now = None;
        }
        gone
    }

    fn teller(&self, source: Source) -> impl FnMut(Option<Match>) -> bool + Send + 'static {
        let (tell, wake) = (self.tell.clone(), self.wake.clone());
        move |game| {
            let told = tell.send((source, game)).is_ok();
            wake();
            told
        }
    }

    /// Valve's games do not say that they close: a thread of its own notices their silence.
    fn listen(&self) -> std::io::Result<LiveGames> {
        let (report, reports) = mpsc::channel();
        let mut tell = self.teller(Source::Valve);
        thread::Builder::new()
            .name("valve match".to_owned())
            .spawn(move || follow_reports(&reports, &mut tell, SILENCE))?;
        LiveGames::start(move |told| drop(report.send(told)))
    }

    fn look(&self) -> Option<Sender<Option<Game>>> {
        let (front, fronts) = mpsc::channel();
        let mut tell = self.teller(Source::Screen);
        let paces = (game_screen::PACE, game_screen::SLOW);
        thread::Builder::new()
            .name("seen match".to_owned())
            .spawn(move || game_screen::follow(&fronts, &game_screen::open, &mut tell, paces))
            .inspect_err(|error| log::line(format_args!("Matches: the screen cannot be followed: {error}.")))
            .ok()?;
        Some(front)
    }

    /// This program came to the front.
    pub fn in_front(&self, program: &str) {
        let game = Game::of_program(program);
        if let Some(front) = &self.screen {
            let _ = front.send(game.filter(|game| game.is_seen() && self.wanted.contains(game)));
        }
        let following = match game {
            Some(Game::League) => &self.league,
            Some(Game::RocketLeague) => &self.rocket_league,
            _ => return,
        };
        if let Some(Following(look)) = following {
            let _ = look.send(());
        }
    }

    /// The match now, if there was any news since the last call: `Some(None)`, none any more.
    pub fn take(&mut self) -> Option<Option<&Match>> {
        let mut news = false;
        for (source, game) in self.told.try_iter() {
            // One game closing says nothing of another's match.
            let same = self.now.as_ref().is_none_or(|now| Source::of(now.game()) == source);
            // Its last words, when nobody wants to know any more, may still be on their way.
            let followed = match source {
                Source::League => self.league.is_some(),
                Source::RocketLeague => self.rocket_league.is_some(),
                Source::Valve => self.valve.is_some(),
                Source::Screen => self.screen.is_some(),
            };
            if (game.is_some() && followed) || (game.is_none() && same) {
                self.now = game;
                news = true;
            }
        }
        news.then_some(self.now.as_ref())
    }
}

fn runs(game: Game) -> bool {
    process_list::running_processes()
        .is_ok_and(|processes| processes.iter().any(|found| game.is_played_by(&found.name)))
}

pub fn say_whether_shown(game: Game, shown: bool) {
    log::line(format_args!(
        "{}: {}",
        game.name(),
        if shown {
            "a match is played, shown from now on."
        } else {
            "no match of the user's any more."
        }
    ));
}

/// What Valve's games report, until nobody listens. `tell` returns `false` then.
fn follow_reports(reports: &Receiver<Value>, tell: &mut dyn FnMut(Option<Match>) -> bool, silence: Duration) {
    let start = Instant::now();
    let mut last: Option<Match> = None;
    loop {
        let report = match &last {
            // Nothing to notice: this sleeps until a game speaks.
            None => reports.recv().ok(),
            Some(_) => match reports.recv_timeout(silence) {
                Ok(report) => Some(report),
                Err(RecvTimeoutError::Timeout) => Some(Value::Null),
                Err(RecvTimeoutError::Disconnected) => None,
            },
        };
        let Some(report) = report else { return };
        let now = u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX);
        let game = match (report.pointer("/provider/appid").and_then(Value::as_u64), &last) {
            (Some(730), Some(Match::CounterStrike(before))) => counter_strike(&report, Some(before), now),
            (Some(730), _) => counter_strike(&report, None, now),
            (Some(570), Some(Match::Dota(before))) => dota(&report, Some(before), now),
            (Some(570), _) => dota(&report, None, now),
            _ => None,
        };
        if game.is_none() && last.is_none() {
            continue;
        }
        if let Some(shown) = game.as_ref().or(last.as_ref())
            && game.is_some() != last.is_some()
        {
            say_whether_shown(shown.game(), game.is_some());
        }
        last.clone_from(&game);
        if !tell(game) {
            return;
        }
    }
}

fn counter_strike(report: &Value, before: Option<&counter_strike::Match>, now: u32) -> Option<Match> {
    counter_strike::Match::read(report, before, now).map(|game| Match::CounterStrike(Box::new(game)))
}

fn dota(report: &Value, before: Option<&dota::Match>, now: u32) -> Option<Match> {
    dota::Match::read(report, before, now).map(|game| Match::Dota(Box::new(game)))
}

/// Waits for Rocket League, listens to it as long as it runs, and again. `tell` returns `false` when nobody
/// wants to know.
fn hear(
    looks: &Receiver<()>,
    port: &dyn Fn() -> u16,
    runs: &dyn Fn() -> bool,
    tell: &mut dyn FnMut(Option<rocket_league::Match>) -> bool,
    again: Duration,
) {
    while looks.recv().is_ok() {
        let mut heard = false;
        while runs() {
            let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port()));
            if let Ok(stream) = TcpStream::connect_timeout(&address, LISTEN) {
                if !heard {
                    log::line("Rocket League: it tells its matches.");
                    heard = true;
                }
                if !follow_stream(stream, looks, tell) {
                    return;
                }
            }
            match looks.recv_timeout(again) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

/// `true`: the game closed the connection, `false`: nobody wants to know any more.
fn follow_stream(
    mut stream: TcpStream,
    looks: &Receiver<()>,
    tell: &mut dyn FnMut(Option<rocket_league::Match>) -> bool,
) -> bool {
    let start = Instant::now();
    let mut waiting = Vec::new();
    let mut piece = vec![0; 16 * 1024];
    let mut last = None;
    // Without this, the end of a wait could not be told from that of the match.
    if stream.set_read_timeout(Some(LISTEN)).is_err() {
        return true;
    }
    loop {
        if looks.try_iter().count() == 0 && looks.try_recv() == Err(TryRecvError::Disconnected) {
            return false;
        }
        match stream.read(&mut piece) {
            Ok(0) => break,
            Ok(read) => waiting.extend_from_slice(&piece[..read]),
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(_) => break,
        }
        let before = last.clone();
        let mut messages = serde_json::Deserializer::from_slice(&waiting).into_iter::<Value>();
        let now = u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX);
        let mut broken = false;
        // The messages follow one another with nothing between them; the last may not be whole yet.
        for message in messages.by_ref() {
            match message {
                Ok(message) => last = rocket_league::Match::follow(last, &message, now),
                Err(error) => {
                    broken = !error.is_eof();
                    // Going on would count what is missing as read.
                    break;
                }
            }
        }
        let done = messages.byte_offset();
        waiting.drain(..done);
        if last != before {
            if last.is_some() != before.is_some() {
                say_whether_shown(Game::RocketLeague, last.is_some());
            }
            if !tell(last.clone()) {
                return false;
            }
        }
        if broken || waiting.len() > MAX_MESSAGE {
            log::line("Rocket League: what it says cannot be read, starting over.");
            break;
        }
    }
    last.is_none() || tell(None)
}

/// Waits for League of Legends, follows its match, and again. `tell` returns `false` when nobody listens.
fn watch(
    looks: &Receiver<()>,
    read: &mut dyn FnMut() -> Result<Option<league::Match>, String>,
    runs: &dyn Fn() -> bool,
    tell: &mut dyn FnMut(Option<league::Match>) -> bool,
    (pace, slow): (Duration, Duration),
) {
    while looks.recv().is_ok() {
        let mut playing = false;
        let mut silent = 0;
        // Asked again each time the game does not answer, never while it does.
        while silent == 0 || runs() {
            let wait = match read() {
                Ok(game) => {
                    silent = 0;
                    let is_there = game.is_some();
                    if is_there != playing {
                        say_whether_shown(Game::League, is_there);
                    }
                    if (is_there || playing) && !tell(game) {
                        return;
                    }
                    playing = is_there;
                    if is_there { pace } else { slow }
                }
                Err(error) => {
                    silent += 1;
                    if silent == SILENT && playing {
                        log::line(format_args!("League of Legends: the match is over ({error})."));
                        playing = false;
                        if !tell(None) {
                            return;
                        }
                    }
                    if playing { pace } else { slow }
                }
            };
            match looks.recv_timeout(wait) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        if playing && !tell(None) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use rigsapp_core::matches::Part;
    use serde_json::json;
    use std::io::Write;
    use std::net::TcpListener;

    use super::*;

    const QUICK: (Duration, Duration) = (Duration::from_millis(1), Duration::from_millis(1));

    #[test]
    fn a_match_is_followed_from_its_loading_to_the_closing_of_the_game() {
        let (look, looks) = mpsc::channel();
        look.send(()).unwrap();
        let game = |time| {
            let mut game = league::Match::default();
            game.time = time;
            game
        };
        // Loading, two answers, one missed, another, then closed.
        let answers = RefCell::new(vec![
            Err("closed".to_owned()),
            Err("refused".to_owned()),
            Ok(Some(game(3))),
            Err("busy".to_owned()),
            Ok(Some(game(2))),
            Ok(Some(game(1))),
            Ok(None),
            Err("refused".to_owned()),
        ]);
        let told = RefCell::new(Vec::new());
        let asked = Cell::new(0);
        let mut look = Some(look);
        watch(
            &looks,
            &mut || {
                asked.set(asked.get() + 1);
                let answer = answers.borrow_mut().pop().unwrap();
                if answers.borrow().is_empty() {
                    look = None;
                }
                answer
            },
            &|| !answers.borrow().is_empty(),
            &mut |game| {
                told.borrow_mut().push(game.map(|game| game.time));
                true
            },
            QUICK,
        );
        assert_eq!(*told.borrow(), [Some(1), Some(2), Some(3)]);
        assert_eq!(asked.get(), 8);
    }

    #[test]
    fn a_game_that_closes_ends_its_match() {
        let (look, looks) = mpsc::channel();
        look.send(()).unwrap();
        let mut look = Some(look);
        let mut answers = vec![Err("refused".to_owned()), Ok(Some(league::Match::default()))];
        let told = RefCell::new(Vec::new());
        watch(
            &looks,
            &mut || answers.pop().unwrap(),
            &|| false,
            &mut |game| {
                told.borrow_mut().push(game.is_some());
                look = look.take().filter(|_| game.is_some());
                true
            },
            QUICK,
        );
        assert_eq!(*told.borrow(), [true, false]);
    }

    #[test]
    fn the_choices_are_kept_by_keyboard_and_by_game() {
        let file = std::env::temp_dir().join(format!("rigsapp-matches-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let mut choices = Choices::at(file.clone());
        assert_eq!(choices.of("apex"), Looks::default());
        let mut look = Look {
            on: true,
            ..Look::default()
        };
        look.show(Part::Mana, false);
        choices.set("apex", Game::Dota, look.clone()).unwrap();
        let again = Choices::at(file.clone());
        assert_eq!(again.of("apex").of(Game::Dota), look);
        assert_eq!(again.of("apex").of(Game::League), Look::default());
        assert_eq!(again.of("ministreak"), Looks::default());
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_silent_game_ends_its_match() {
        let (report, reports) = mpsc::channel();
        let round = json!({
            "provider": {"appid": 730, "steamid": "1"}, "map": {"name": "de_nuke"},
            "player": {"steamid": "1", "state": {"health": 80}}
        });
        report.send(json!({"provider": {"appid": 730}, "player": {}})).unwrap();
        report.send(round.clone()).unwrap();
        let mut report = Some(report);
        let mut told = Vec::new();
        follow_reports(
            &reports,
            &mut |game| {
                told.push(game.is_some());
                if game.is_none() {
                    report = None;
                }
                true
            },
            Duration::from_millis(20),
        );
        assert_eq!(told, [true, false], "the menus say nothing");
    }

    #[test]
    fn rocket_league_is_heard_in_pieces() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let game = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let update = |boost: u32| {
                let data = json!({
                    "Players": [{"Name": "a {brace}", "Boost": boost}, {"Name": "b"}],
                    "Game": {"Teams": [{"TeamNum": 0, "Score": 1}, {"TeamNum": 1, "Score": 0}], "TimeSeconds": 200}
                });
                json!({"Event": "UpdateState", "Data": data.to_string()}).to_string()
            };
            let all = update(33) + &update(50);
            let (first, second) = all.split_at(all.len() - 20);
            stream.write_all(first.as_bytes()).unwrap();
            thread::sleep(Duration::from_millis(50));
            stream.write_all(second.as_bytes()).unwrap();
        });
        let (look, looks) = mpsc::channel();
        look.send(()).unwrap();
        let mut look = Some(look);
        let mut told = Vec::new();
        hear(
            &looks,
            &|| port,
            &|| true,
            &mut |game| {
                told.push(game.map(|game| game.boost));
                if told.last() == Some(&None) {
                    look = None;
                }
                true
            },
            Duration::from_millis(1),
        );
        assert_eq!(told, [Some(Some(33)), Some(Some(50)), None]);
        game.join().unwrap();
    }

    #[test]
    fn one_game_closing_leaves_the_match_of_another() {
        let mut matches = Matches::new(std::sync::Arc::new(|| {}));
        // As if both were followed.
        matches.league = Some(Following(mpsc::channel().0));
        matches.rocket_league = Some(Following(mpsc::channel().0));
        let sample = |game| Some(Match::sample(game, Duration::ZERO));
        assert_eq!(matches.take(), None);
        matches.tell.send((Source::League, sample(Game::League))).unwrap();
        matches.tell.send((Source::RocketLeague, None)).unwrap();
        assert_eq!(matches.take(), Some(sample(Game::League).as_ref()));
        matches.tell.send((Source::League, None)).unwrap();
        assert_eq!(matches.take(), Some(None));
        matches.tell.send((Source::League, sample(Game::League))).unwrap();
        matches.take();
        assert!(matches.want(&BTreeSet::new()));
        // A last word on its way.
        matches.tell.send((Source::League, sample(Game::League))).unwrap();
        assert_eq!(matches.take(), None);
    }
}
