use rigsapp_core::decks::Key;
use rigsapp_hid::TransportError;
use rigsapp_hid::decks::Model;

use super::panel::Done;
use super::*;

/// A deck that keeps what it is shown.
pub(super) struct Shown {
    model: &'static Model,
    pub keys: Vec<u8>,
    pub others: Vec<&'static str>,
    pub brightness: u8,
    broken: Arc<AtomicBool>,
    log: Arc<Mutex<Vec<String>>>,
}

impl Shown {
    pub fn new(model: &'static Model) -> Self {
        Self {
            model,
            keys: Vec::new(),
            others: Vec::new(),
            brightness: 0,
            broken: Arc::default(),
            log: Arc::default(),
        }
    }

    fn other(&mut self, what: &'static str) -> Done {
        self.others.push(what);
        Ok(())
    }
}

impl Panel for Shown {
    fn brightness(&mut self, percent: u8) -> Done {
        self.brightness = percent;
        Ok(())
    }
    fn key(&mut self, key: u8, picture: rigsapp_core::decks::face::Raster) -> Done {
        let shape = self.model.key.unwrap();
        assert_eq!(
            (picture.width, picture.height),
            (shape.width.into(), shape.height.into())
        );
        assert_eq!(picture.rgb.len(), picture.width * picture.height * 3);
        self.keys.push(key);
        if self.broken.load(Ordering::Relaxed) {
            Err(TransportError::Disconnected("unplugged".to_owned()))
        } else {
            Ok(())
        }
    }
    fn dial(&mut self, _: u8, _: rigsapp_core::decks::face::Raster) -> Done {
        self.other("dial")
    }
    fn info(&mut self, _: rigsapp_core::decks::face::Raster) -> Done {
        self.other("info")
    }
    fn button_colour(&mut self, _: u8, _: [u8; 3]) -> Done {
        self.other("button")
    }
    fn dial_colour(&mut self, _: u8, _: [u8; 3]) -> Done {
        self.other("dial light")
    }
    fn glow(&mut self, _: [u8; 3]) -> Done {
        self.other("glow")
    }
    fn show(&mut self) -> Done {
        Ok(())
    }
    fn keep_alive_every(&self) -> Option<Duration> {
        rigsapp_hid::decks::Deck::new(rigsapp_hid::fake::FakeTransport::recording(&[0]), self.model, 0)
            .keep_alive_every()
    }
    fn keep_alive(&mut self) -> Done {
        Ok(())
    }
    fn leave(&mut self) -> Done {
        self.log.lock().unwrap().push("leave".to_owned());
        Ok(())
    }
}

#[derive(Default)]
struct Invented {
    plugged: Vec<&'static str>,
    vendor_app: Option<&'static str>,
    broken: Arc<AtomicBool>,
    log: Arc<Mutex<Vec<String>>>,
}

impl Rig for Invented {
    fn find(&mut self) -> Result<Vec<(String, &'static Model, String)>, String> {
        Ok(self
            .plugged
            .iter()
            .map(|id| ((*id).to_owned(), Model::find(id).unwrap(), String::new()))
            .collect())
    }
    fn open(&mut self, deck: &str, _: u64) -> Result<Box<dyn Panel>, String> {
        self.log.lock().unwrap().push(format!("open {deck}"));
        let mut panel = Shown::new(Model::find(deck).unwrap());
        (panel.broken, panel.log) = (Arc::clone(&self.broken), Arc::clone(&self.log));
        Ok(Box::new(panel))
    }
    fn close(&mut self, _: &str) {}
    fn vendor_app(&self, _: &Model) -> Option<&'static str> {
        self.vendor_app
    }
    fn alone(&self) -> Duration {
        Duration::ZERO
    }
}

struct Bench {
    desk: Desk<Invented>,
    now: Instant,
}

const MINI: &str = "stream-deck-mini";

impl Bench {
    fn new(rig: Invented) -> Self {
        let now = Instant::now();
        let mut desk = Desk::new(rig, None, true, mpsc::channel().0);
        desk.scan(now);
        Self { desk, now }
    }

    fn step(&mut self) -> Option<Instant> {
        self.desk.step(self.now, &mut Vec::new())
    }

    fn edit(&mut self, edit: Edit) -> Result<(), String> {
        let done = self.desk.edit(MINI, &edit, self.now);
        self.step();
        done
    }

    fn details(&self) -> DeckDetails {
        match self.desk.details(MINI, (None, None)) {
            ReplyBody::Deck(details) => *details,
            other => panic!("{other:?}"),
        }
    }

    fn log(&self) -> Vec<String> {
        self.desk.rig.log.lock().unwrap().clone()
    }
}

fn plugged() -> Invented {
    Invented {
        plugged: vec![MINI],
        ..Invented::default()
    }
}

#[test]
fn a_deck_where_nothing_was_set_is_left_alone() {
    let mut bench = Bench::new(plugged());
    assert_eq!(bench.step(), None);
    assert!(bench.log().is_empty() && !bench.details().driven);
    assert!(bench.edit(Edit::Brightness { percent: 50 }).is_err());
    bench.edit(Edit::Start { ready: true }).unwrap();
    let details = bench.details();
    assert!(details.driven && details.works && details.can_undo && !details.page.keys.is_empty());
    bench.edit(Edit::Leave).unwrap();
    assert_eq!(bench.log(), [format!("open {MINI}"), "leave".to_owned()]);
    assert!(!bench.details().driven);
}

#[test]
fn the_maker_s_program_has_the_deck_while_it_runs() {
    let mut bench = Bench::new(Invented {
        vendor_app: Some("Elgato"),
        ..plugged()
    });
    bench.edit(Edit::Start { ready: false }).unwrap();
    assert_eq!(bench.details().vendor_app.as_deref(), Some("Elgato"));
    assert!(bench.log().is_empty());
    bench.desk.rig.vendor_app = None;
    bench.now += MAKER;
    bench.step();
    assert!(bench.details().works && bench.details().vendor_app.is_none());
    // Started while Rigsapp drives the deck: it is left to it.
    bench.desk.rig.vendor_app = Some("Elgato");
    bench.now += MAKER;
    bench.step();
    assert!(!bench.details().works);
    assert_eq!(bench.details().vendor_app.as_deref(), Some("Elgato"));
}

#[test]
fn a_deck_that_fails_is_tried_again_a_few_times() {
    let mut bench = Bench::new(plugged());
    bench.edit(Edit::Start { ready: false }).unwrap();
    bench.desk.rig.broken.store(true, Ordering::Relaxed);
    bench.edit(Edit::Start { ready: true }).unwrap();
    assert!(!bench.details().works && bench.details().problem.is_some());
    for _ in 0..10 {
        bench.now += AGAIN;
        bench.step();
    }
    assert!(bench.log().len() < 8, "{:?}", bench.log());
    // Plugged in again.
    bench.desk.rig.broken.store(false, Ordering::Relaxed);
    bench.desk.scan(bench.now);
    bench.step();
    assert!(bench.details().works && bench.details().problem.is_none());
}

#[test]
fn changes_are_undone_deck_by_deck_and_followed() {
    let mut bench = Bench::new(plugged());
    bench.edit(Edit::Start { ready: false }).unwrap();
    bench.desk.take(Job::Mark, bench.now, &mut Vec::new(), &mut Vec::new());
    assert!(!bench.details().can_undo);
    let key = Key {
        press: vec![Step::NextPage],
        ..Key::default()
    };
    bench
        .edit(Edit::Key {
            profile: 0,
            page: 0,
            key: 1,
            set: Some(Box::new(key)),
        })
        .unwrap();
    bench
        .edit(Edit::AddPage {
            profile: 0,
            name: String::new(),
        })
        .unwrap();
    bench.edit(Edit::Show { profile: 0, page: 1 }).unwrap();
    assert_eq!(bench.details().shown, Some(DeckPlace { profile: 0, page: 1 }));
    assert_eq!(bench.details().page.id, 1);
    let mut replies = Vec::new();
    let undo = Job::Undo {
        client: (ClientId(1), 1),
        deck: MINI.to_owned(),
        view: (None, None),
    };
    bench.desk.take(undo, bench.now, &mut Vec::new(), &mut replies);
    let details = bench.details();
    assert!(details.page.keys.is_empty() && details.profiles[0].pages.len() == 1 && !details.can_undo);
    assert_eq!(
        (details.shown, replies.len()),
        (Some(DeckPlace { profile: 0, page: 0 }), 1)
    );
}
