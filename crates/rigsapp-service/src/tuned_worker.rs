//! The thread that makes a keyboard with magnetic switches and a small screen do what the user
//! set ([`Setup`]): the depths and actions of its keys, once each time they change, and its
//! screen, each time what it shows changes. No Win32 here.
//!
//! It opens the keyboard for itself: a clock must not wait for the devices' thread, busy a few
//! seconds with a mouse. The two never mix their questions (`steelseries_apex` takes turns).
//!
//! It sleeps on its orders until the screen is due: once a minute for a clock without seconds,
//! never for a text. A keyboard where nobody set anything is not even opened.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_core::keyboard_setup::{Setup, Touch};
use rigsapp_core::matches::Match;
use rigsapp_core::screen::{BatteryFact, Canvas};
use rigsapp_devices::kept_macros;
use rigsapp_devices::safeguards::Safeguards;
use rigsapp_devices::stored::{self, Content};
use rigsapp_devices::tuned::{self, KeyTable, Own, Sent};
use rigsapp_hid::Transport;
use rigsapp_hid::steelseries_apex::{ApexDevice, PROFILES};

use crate::app::Wake;
use crate::screen_pages::Pages;

/// A keyboard that does not answer is tried again after these, then left until it comes back.
const RETRIES: [Duration; 3] = [Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(20)];

#[derive(Debug, Clone)]
pub enum Order {
    /// What the keyboard should do from now on.
    Setup(Box<Setup>),
    /// The interface shows this keyboard: what it does by itself must be known.
    Look,
    /// It was plugged in (again), or the PC woke up: it forgot everything.
    Back,
    Gone,
    /// Someone may be looking at the screens of this PC. If not, the keyboard's rests too (an
    /// OLED wears where it is lit).
    Seen(bool),
    Batteries(Vec<BatteryFact>),
    Game(Option<Match>),
    /// Writes this in a profile (0 to 4) of the keyboard's own memory.
    Store {
        profile: u8,
        content: Box<Content>,
    },
    /// Puts a profile back as it was before Rigsapp first wrote.
    Restore {
        profile: u8,
    },
    /// Reads a profile (0 to 4) of its memory, to be the setup of `program` (`None`: the
    /// everyday one).
    Import {
        profile: u8,
        program: Option<String>,
    },
    /// What plays may have changed.
    Music,
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    /// What the keyboard does by itself: its depths, its Fn key.
    Own {
        touch: Touch,
        fn_key: Option<String>,
    },
    /// The names of the profiles in its memory; whether a backup from before Rigsapp first
    /// wrote there exists.
    Profiles {
        names: Vec<String>,
        restorable: bool,
    },
    /// An order to write its memory ended: the backup taken before (`None`: nothing had to
    /// change), or why it was not done.
    Stored {
        profile: u8,
        restored: bool,
        result: Result<Option<PathBuf>, String>,
    },
    /// What profile `profile` (0 to 4) of its memory holds, for the setup of `program`.
    Imported {
        profile: u8,
        program: Option<String>,
        result: Result<Box<Setup>, String>,
    },
    /// What was just sent, in words.
    Sent(Vec<&'static str>),
    /// It answers again.
    Works,
    Problem(String),
}

/// Opens the keyboard; its USB serial number too, as Windows knows it.
pub type Open<T> = Box<dyn FnMut() -> Result<(ApexDevice<T>, Option<String>), String> + Send>;

/// What writing the keyboard's memory goes through.
pub type Guards = Box<dyn Fn() -> Result<Safeguards, String> + Send>;

pub struct WorkerThread {
    orders: Sender<Order>,
    worker: Option<JoinHandle<()>>,
}

impl WorkerThread {
    pub fn start<T: Transport + 'static>(
        spec: DeviceSpec,
        table: KeyTable,
        open: Open<T>,
        guards: Guards,
        news: Sender<News>,
        wake: Wake,
    ) -> std::io::Result<Self> {
        let (orders, inbox) = mpsc::channel();
        let own_orders = orders.clone();
        let worker = thread::Builder::new()
            .name("keyboard screen".to_owned())
            .spawn(move || Worker::new(spec, table, open, guards, news, wake, own_orders).run(&inbox))?;
        Ok(Self {
            orders,
            worker: Some(worker),
        })
    }

    pub fn order(&self, order: Order) {
        // Fails only once the thread has stopped (a panic, logged): nothing to do then.
        let _ = self.orders.send(order);
    }
}

impl Drop for WorkerThread {
    /// The keyboard shows its own screen again; what its keys do stays until it is replugged.
    fn drop(&mut self) {
        self.order(Order::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Worker<T: Transport> {
    spec: DeviceSpec,
    table: KeyTable,
    open: Open<T>,
    guards: Guards,
    news: Sender<News>,
    wake: Wake,

    apex: Option<ApexDevice<T>>,
    unit: Option<String>,
    /// Read once: the keyboard's memory does not change behind Rigsapp's back.
    own: Option<Own>,
    /// The names of its profiles were told.
    named: bool,
    sent: Sent,
    setup: Setup,
    /// `setup` is not all sent yet.
    due: bool,
    /// The profile (0 to 4) of its memory written last.
    written: Option<u8>,
    looked_at: bool,
    present: bool,
    seen: bool,
    /// Failures in a row, and when to try again.
    failures: usize,
    retry_at: Option<Instant>,

    pages: Pages,
    /// The picture on the screen; `None`: the keyboard's own.
    shown: Option<Canvas>,
}

impl<T: Transport> Worker<T> {
    fn new(
        spec: DeviceSpec,
        table: KeyTable,
        open: Open<T>,
        guards: Guards,
        news: Sender<News>,
        wake: Wake,
        orders: Sender<Order>,
    ) -> Self {
        Self {
            // One whose profiles are not Rigsapp's to write has nothing to tell of them.
            named: !table.board().has_memory(),
            spec,
            table,
            open,
            guards,
            news,
            wake,
            apex: None,
            unit: None,
            own: None,
            sent: Sent::default(),
            setup: Setup::default(),
            due: false,
            written: None,
            looked_at: false,
            present: true,
            seen: true,
            failures: 0,
            retry_at: None,
            pages: Pages::new(move || drop(orders.send(Order::Music))),
            shown: None,
        }
    }

    fn run(mut self, inbox: &Receiver<Order>) {
        loop {
            let first = match self.step(Instant::now()) {
                Some(wait) => match inbox.recv_timeout(wait) {
                    Ok(order) => order,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match inbox.recv() {
                    Ok(order) => order,
                    Err(_) => break,
                },
            };
            // A slider dragged on the page sends many: only the last setup counts.
            let mut stop = !self.take(first);
            while let Ok(order) = inbox.try_recv() {
                stop |= !self.take(order);
            }
            if stop {
                break;
            }
        }
        if self.due {
            // The everyday setup, sent just before stopping.
            let _ = self.keys();
        }
        self.leave_macros();
        self.release_screen();
    }

    /// The service stops: the keys that ask it for a macro would do nothing any more. If a
    /// profile of the keyboard holds macros for them, the keyboard uses that one from now on,
    /// as after a replug. Its RAM only: nothing is written.
    fn leave_macros(&mut self) {
        let asked = |usage: &u8| kept_macros::asks_the_pc(&self.table, &self.setup, *usage);
        let (true, true, Some(apex)) = (self.present, self.table.board().has_memory(), &mut self.apex) else {
            return;
        };
        if !(4..=u8::MAX).any(|usage| asked(&usage)) {
            return;
        }
        let mut best: Option<(usize, u8)> = None;
        for profile in 0..PROFILES {
            let Ok(keys) = apex.read_macro_keys(profile) else {
                return;
            };
            // The one written last wins between equals.
            let rank = (keys.len(), self.written == Some(profile));
            let better = best.is_none_or(|(most, of)| rank > (most, self.written == Some(of)));
            if !keys.is_empty() && keys.iter().all(asked) && better {
                best = Some((keys.len(), profile));
            }
        }
        if let Some((_, profile)) = best {
            let _ = apex.use_profile(profile);
        }
    }

    /// `false`: stop.
    fn take(&mut self, order: Order) -> bool {
        match order {
            Order::Setup(setup) => {
                self.due |= setup.touch != self.setup.touch || setup.shortcuts != self.setup.shortcuts;
                if setup.screen != self.setup.screen {
                    self.pages.start_again();
                }
                self.setup = *setup;
                self.try_again();
            }
            Order::Look => {
                self.looked_at = true;
                self.try_again();
            }
            Order::Back => {
                self.present = true;
                self.apex = None;
                self.sent = Sent::default();
                self.shown = None;
                self.due = true;
                self.try_again();
            }
            Order::Gone => {
                self.present = false;
                self.apex = None;
            }
            Order::Seen(seen) => self.seen = seen,
            Order::Batteries(batteries) => self.pages.facts.batteries = batteries,
            Order::Game(game) => self.pages.facts.game = game,
            Order::Store { profile, content } => self.write_memory(profile, Some(&content)),
            Order::Restore { profile } => self.write_memory(profile, None),
            Order::Import { profile, program } => {
                let result = self.import(profile).map(Box::new);
                self.tell(News::Imported {
                    profile,
                    program,
                    result,
                });
            }
            Order::Music => self.pages.hear_track(),
            Order::Stop => return false,
        }
        true
    }

    fn try_again(&mut self) {
        self.failures = 0;
        self.retry_at = None;
    }

    fn tell(&self, news: News) {
        if self.news.send(news).is_ok() {
            (self.wake)();
        }
    }

    /// Does what is due; returns how long until something else is (`None`: an order).
    fn step(&mut self, now: Instant) -> Option<Duration> {
        let anything = self.setup != Setup::default() || self.due || self.shown.is_some();
        if !self.present || !(anything || (self.looked_at && !(self.own.is_some() && self.named))) {
            return None;
        }
        if let Some(retry_at) = self.retry_at
            && now < retry_at
        {
            return Some(retry_at - now);
        }
        if self.retry_at.is_none() && self.failures > RETRIES.len() {
            return None;
        }
        match self.work(now) {
            Ok(wait) => {
                if self.failures > 0 {
                    self.tell(News::Works);
                }
                self.try_again();
                wait
            }
            Err(error) => {
                self.apex = None;
                // What was sent before this may be lost.
                self.sent = Sent::default();
                self.shown = None;
                self.due = true;
                let wait = RETRIES.get(self.failures).copied();
                self.failures += 1;
                self.retry_at = wait.map(|wait| now + wait);
                self.tell(News::Problem(error));
                wait
            }
        }
    }

    fn work(&mut self, now: Instant) -> Result<Option<Duration>, String> {
        self.open()?;
        if self.looked_at && !self.named {
            self.name_profiles()?;
        }
        self.keys()?;
        self.screen(now)
    }

    /// Opens the keyboard and reads what it does by itself, if not done yet.
    fn open(&mut self) -> Result<(), String> {
        if self.apex.is_none() {
            let (apex, unit) = (self.open)()?;
            self.apex = Some(apex);
            self.unit = unit;
        }
        if self.own.is_none()
            && let Some(apex) = &mut self.apex
        {
            let own = Own::read(apex).map_err(|error| error.to_string())?;
            self.tell(News::Own {
                touch: own.touch(&self.table),
                fn_key: own.fn_key(&self.table).map(str::to_owned),
            });
            self.own = Some(own);
        }
        Ok(())
    }

    fn name_profiles(&mut self) -> Result<(), String> {
        let Some(apex) = &mut self.apex else { return Ok(()) };
        let names = stored::names(apex).map_err(|error| error.to_string())?;
        let guards = (self.guards)().ok();
        let original = guards.and_then(|guards| stored::original(&self.spec, self.unit.as_deref(), &guards));
        self.named = true;
        self.tell(News::Profiles {
            names,
            restorable: original.is_some(),
        });
        Ok(())
    }

    /// Writes profile `profile` (0 to 4) of the keyboard's memory: a setup, or
    /// (`None`) what was there before Rigsapp. Takes a few seconds.
    fn write_memory(&mut self, profile: u8, content: Option<&Content>) {
        let result = self.try_write_memory(profile, content);
        if matches!(result, Ok(None)) {
            // Nothing changed in it.
        } else {
            // Writing may have the keyboard load a profile again: all is sent once more. After
            // a failure, it is opened again too.
            self.sent = Sent::default();
            self.shown = None;
            self.due = true;
            self.named = !self.table.board().has_memory();
            if profile == 0 {
                self.own = None;
            }
            if result.is_err() {
                self.apex = None;
            }
        }
        if result.is_ok() {
            self.written = content.map(|_| profile);
        }
        self.looked_at = true;
        self.try_again();
        self.tell(News::Stored {
            profile,
            restored: content.is_none(),
            result,
        });
    }

    fn import(&mut self, profile: u8) -> Result<Setup, String> {
        if !self.present {
            return Err("the keyboard is unplugged".to_owned());
        }
        self.open()?;
        let (Some(apex), Some(own)) = (&mut self.apex, &self.own) else {
            return Err("the keyboard was not read".to_owned());
        };
        let image = apex.read_profile(profile).map_err(|error| error.to_string())?;
        Ok(self.table.setup_of(&image, own))
    }

    fn try_write_memory(&mut self, profile: u8, content: Option<&Content>) -> Result<Option<PathBuf>, String> {
        if !self.present {
            return Err("the keyboard is unplugged".to_owned());
        }
        self.open()?;
        let (Some(apex), Some(own)) = (&mut self.apex, &self.own) else {
            return Err("the keyboard was not read".to_owned());
        };
        let guards = (self.guards)()?;
        let mut keyboard = stored::Keyboard {
            apex,
            spec: &self.spec,
            unit: self.unit.as_deref(),
        };
        match content {
            Some(content) => stored::store(&mut keyboard, &self.table, own, content, profile, &guards),
            None => stored::restore(&mut keyboard, profile, &guards),
        }
        .map_err(|error| error.to_string())
    }

    fn keys(&mut self) -> Result<(), String> {
        let (true, Some(apex), Some(own)) = (self.due, &mut self.apex, &self.own) else {
            return Ok(());
        };
        let done =
            tuned::apply(apex, &self.table, own, &self.setup, &mut self.sent).map_err(|error| error.to_string())?;
        self.due = false;
        if !done.is_empty() {
            self.tell(News::Sent(done));
        }
        Ok(())
    }

    fn screen(&mut self, now: Instant) -> Result<Option<Duration>, String> {
        let screen = self.setup.screen.clone().unwrap_or_default();
        if !self.seen || screen.pages.is_empty() || !self.table.board().has_screen() {
            self.pages.rest(&screen);
            self.release_screen();
            return Ok(None);
        }
        let Some((canvas, wait)) = self.pages.draw(&screen, now) else {
            self.release_screen();
            return Ok(None);
        };
        if self.shown.as_ref() != Some(&canvas)
            && let Some(apex) = &mut self.apex
        {
            apex.show_screen(canvas.bytes()).map_err(|error| error.to_string())?;
            self.shown = Some(canvas);
        }
        Ok(wait)
    }

    fn release_screen(&mut self) {
        if self.shown.take().is_some()
            && let Some(apex) = &mut self.apex
        {
            // Unplugged: it shows its own already.
            let _ = apex.release_screen();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rigsapp_core::device_db::DeviceDb;
    use rigsapp_core::screen::{Facts, Page, Screen, Track};
    use rigsapp_hid::fake::SimulatedApex;

    use super::*;

    fn worker() -> (Worker<SimulatedApex>, Receiver<News>) {
        let db = DeviceDb::builtin().unwrap();
        let spec = db.devices().iter().find(|spec| spec.id == "apex").unwrap();
        let (news, heard) = mpsc::channel();
        let open = Box::new(|| Ok((ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses(), None)));
        let table = KeyTable::of(spec).unwrap();
        let guards = Box::new(|| Err("no backups in this test".to_owned()));
        let mut worker = Worker::new(
            spec.clone(),
            table,
            open,
            guards,
            news,
            Arc::new(|| {}),
            mpsc::channel().0,
        );
        worker.pages.silent();
        (worker, heard)
    }

    fn keyboard(worker: &Worker<SimulatedApex>) -> &SimulatedApex {
        worker.apex.as_ref().unwrap().transport()
    }

    fn pages(pages: Vec<Page>) -> Order {
        Order::Setup(Box::new(Setup {
            screen: Some(Screen { pages, stay: 5 }),
            ..Setup::default()
        }))
    }

    fn text(text: &str) -> Page {
        Page::Text { text: text.to_owned() }
    }

    #[test]
    fn a_keyboard_where_nothing_is_set_is_not_opened() {
        let (mut worker, heard) = worker();
        assert_eq!(worker.step(Instant::now()), None);
        assert!(worker.apex.is_none());
        worker.take(Order::Look);
        assert_eq!(worker.step(Instant::now()), None);
        assert!(matches!(heard.try_recv(), Ok(News::Own { fn_key: Some(key), .. }) if key == "fn"));
        assert_eq!(keyboard(&worker).screens_shown, 0);
    }

    #[test]
    fn turns_through_the_pages_that_have_something_to_show() {
        let (mut worker, _heard) = worker();
        let start = Instant::now();
        let after = |seconds: u64| start + Duration::from_secs(seconds);
        worker.take(pages(vec![text("one"), Page::Music, text("two")]));
        assert_eq!(worker.step(start), Some(Duration::from_secs(5)));
        let one = keyboard(&worker).screen.unwrap();
        assert_eq!(&one, text("one").draw(&Facts::default()).bytes());
        // Woken early: nothing is sent again.
        assert_eq!(worker.step(after(2)), Some(Duration::from_secs(3)));
        assert_eq!(keyboard(&worker).screens_shown, 1);
        // Nothing plays: that page is skipped.
        worker.step(after(5));
        assert_eq!(
            &keyboard(&worker).screen.unwrap(),
            text("two").draw(&Facts::default()).bytes()
        );
        worker.step(after(10));
        assert_eq!(keyboard(&worker).screen.unwrap(), one);
        worker.pages.facts.track = Some(Track {
            title: "Song".to_owned(),
            artist: String::new(),
            playing: true,
        });
        // The end of the page's stay.
        worker.pages.music = None;
        let facts = worker.pages.facts.clone();
        worker.pages.page_since = Some(after(10));
        let screen = worker.setup.screen.clone().unwrap();
        let (page, _) = worker.pages.turn(&screen, after(15)).unwrap();
        assert_eq!(*page, Page::Music);
        assert!(!page.is_empty(&facts));
    }

    #[test]
    fn an_animation_moves_by_itself() {
        let (mut worker, _heard) = worker();
        let frame = |words: &str| rigsapp_core::screen::Frame {
            picture: rigsapp_core::screen::Picture(Box::new(text(words).draw(&Facts::default()))),
            ms: 100,
        };
        let moving = Page::Animation {
            frames: vec![frame("one"), frame("two")],
        };
        let start = Instant::now();
        let after = |ms: u64| start + Duration::from_millis(ms);
        worker.take(pages(vec![moving.clone()]));
        assert_eq!(worker.step(start), Some(Duration::from_millis(100)));
        let one = keyboard(&worker).screen;
        assert_eq!(worker.step(after(130)), Some(Duration::from_millis(70)));
        assert_ne!(keyboard(&worker).screen, one);
        worker.step(after(200));
        assert_eq!(keyboard(&worker).screen, one);
        // The only page: its stay does not start it again.
        assert_eq!(worker.step(after(5130)), Some(Duration::from_millis(70)));
        // Nobody looks: nothing wakes this thread.
        worker.take(Order::Seen(false));
        assert_eq!(worker.step(after(5200)), None);
        // One picture: it stays.
        let Page::Animation { mut frames } = moving else {
            unreachable!()
        };
        frames.truncate(1);
        worker.take(Order::Seen(true));
        worker.take(pages(vec![Page::Animation { frames }]));
        assert_eq!(worker.step(after(6000)), None);
    }

    #[test]
    fn gives_the_screen_back_when_nobody_looks_or_nothing_is_left() {
        let (mut worker, _heard) = worker();
        worker.take(pages(vec![text("hello")]));
        assert_eq!(worker.step(Instant::now()), None, "a text never changes");
        assert!(keyboard(&worker).screen.is_some());
        worker.take(Order::Seen(false));
        worker.step(Instant::now());
        assert!(keyboard(&worker).screen.is_none());
        worker.take(Order::Seen(true));
        worker.step(Instant::now());
        assert!(keyboard(&worker).screen.is_some());
        worker.take(Order::Setup(Box::default()));
        worker.step(Instant::now());
        assert!(keyboard(&worker).screen.is_none());
    }

    #[test]
    fn sends_everything_again_after_a_replug_or_a_failure() {
        let (mut worker, heard) = worker();
        let mut setup = Setup {
            touch: Some(Touch {
                tap: true,
                ..Touch::default()
            }),
            ..Setup::default()
        };
        setup.screen = Some(Screen {
            pages: vec![text("hello")],
            stay: 5,
        });
        worker.take(Order::Setup(Box::new(setup)));
        worker.step(Instant::now());
        assert!(keyboard(&worker).ram.tuning(worker.table.board()).tap);
        worker.take(Order::Back);
        worker.step(Instant::now());
        assert!(
            keyboard(&worker).ram.tuning(worker.table.board()).tap,
            "the new one was told"
        );
        assert_eq!(keyboard(&worker).screens_shown, 1);

        let _ = heard.try_iter().count();
        worker.apex.as_mut().unwrap().transport_mut().unplugged = true;
        worker.take(Order::Setup(Box::new(Setup {
            screen: Some(Screen {
                pages: vec![text("again")],
                stay: 5,
            }),
            ..Setup::default()
        })));
        let now = Instant::now();
        assert_eq!(worker.step(now), Some(RETRIES[0]));
        assert!(matches!(heard.try_recv(), Ok(News::Problem(_))));
        assert_eq!(worker.step(now), Some(RETRIES[0]), "not before its time");
        worker.step(now + RETRIES[0]);
        assert_eq!(keyboard(&worker).screens_shown, 1);
        assert!(heard.try_iter().any(|news| news == News::Works));
    }

    #[test]
    fn stopping_leaves_the_macros_to_the_keyboard() {
        use rigsapp_core::actions::{Action, Library};
        use rigsapp_core::keyboard_setup::{KeyAction, Shortcuts};
        use rigsapp_core::macros::{Macro, Step};
        use rigsapp_hid::steelseries_apex::{KeyMacros, Layer, ProfileImage};

        let mut library = Library::default();
        let made = Macro {
            name: "Combo".to_owned(),
            steps: vec![
                Step::Key {
                    usage: 0x04,
                    down: true,
                },
                Step::Key {
                    usage: 0x04,
                    down: false,
                },
            ],
            ..Macro::default()
        };
        library.set_macro(made).unwrap();
        let play = Action::PlayMacro {
            name: "Combo".to_owned(),
        };
        let usages = library.set_action("Combo", play).unwrap().keys();
        let mut shortcuts = Shortcuts::default();
        shortcuts.normal.insert("f5".to_owned(), KeyAction::Keys { usages });
        let setup = Setup {
            shortcuts: Some(shortcuts),
            ..Setup::default()
        };
        let (_, kept): (_, KeyMacros) = {
            let db = DeviceDb::builtin().unwrap();
            let table = KeyTable::of(db.find_id("apex").unwrap()).unwrap();
            kept_macros::of(&table, &setup, &library)
        };

        // Not written in any profile: the keyboard is left on the one it uses.
        let (mut worker, _heard) = worker();
        worker.take(Order::Back);
        worker.take(Order::Setup(Box::new(setup.clone())));
        worker.step(Instant::now());
        worker.leave_macros();
        assert_eq!(keyboard(&worker).in_use, 0);

        // Profile 4 holds it; profile 2, a macro on a key the setup does not use.
        let mut keyboard_with = SimulatedApex::tkl_gen3();
        let mut hold = |profile: usize, macros: &KeyMacros| {
            let mut image = ProfileImage::factory(profile as u8 + 1);
            image.set_macros(macros).unwrap();
            keyboard_with.profiles[profile] = image.as_bytes().to_vec();
        };
        hold(3, &kept);
        hold(1, &kept.values().map(|one| (0x04, one.clone())).collect());
        worker.apex = Some(ApexDevice::new(keyboard_with).without_pauses());
        worker.leave_macros();
        assert_eq!(keyboard(&worker).in_use, 3);
        let apex = worker.apex.as_mut().unwrap();
        assert_eq!(apex.read_macro_keys(3).unwrap(), [0x3E]);
        let actions = apex.actions(Layer::Normal).unwrap();
        assert!(!matches!(
            actions[&0x3E],
            rigsapp_hid::steelseries_apex::Action::Keys(_)
        ));

        // Nothing asked of the PC any more: nothing to leave.
        worker.take(Order::Setup(Box::default()));
        worker.apex.as_mut().unwrap().use_profile(0).unwrap();
        worker.leave_macros();
        assert_eq!(keyboard(&worker).in_use, 0);
    }
}
