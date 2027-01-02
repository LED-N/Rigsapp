//! What keeps the PC cool, without I/O: which fans Rigsapp drives, and when it no longer may.
//! The same for the motherboard's lights, which never delay a fan.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::messages::{BoardLight, Fan, Kind, Reply, Request, VERSION};

/// Rigsapp asks every two seconds: silent for this long, it is gone.
pub const GONE_AFTER: Duration = Duration::from_secs(7);
/// How often everything is looked at while a fan is driven.
pub const TICK: Duration = Duration::from_secs(2);
/// The processor at this temperature: every driven fan at full speed…
const TOO_HOT: f32 = 95.0;
/// …until it is back under this one.
const COOLED: f32 = 82.0;
/// The same for a graphics card and its own fans.
const GRAPHICS_TOO_HOT: f32 = 88.0;
const GRAPHICS_COOLED: f32 = 78.0;
/// The processor's temperature was known and no longer is: the motherboard's fans never turn
/// slower than this, as in Rigsapp itself.
const BLIND: u8 = 60;
/// Looks in a row without that temperature before it counts as lost.
const BLIND_AFTER: u8 = 3;
/// Looks in a row at which a fan stands still before it is given back.
const STALLED_AFTER: u8 = 3;

/// The fans themselves.
pub trait Machine {
    fn processor_c(&mut self) -> Option<f32>;
    /// The hottest graphics card whose fans can be set.
    fn graphics_c(&mut self) -> Option<f32>;
    /// What the processor draws, in watts, since this was last asked.
    fn processor_w(&mut self) -> Option<f32> {
        None
    }
    /// The motherboard's own temperature, if it says it.
    fn board_c(&mut self) -> Option<f32> {
        None
    }
    /// The hottest memory module.
    fn memory_c(&mut self) -> Option<f32> {
        None
    }
    /// `driven` and `stalled` are filled in by the keeper.
    fn fans(&mut self) -> Vec<Fan>;
    fn set(&mut self, fan: &str, speed: u8) -> Result<(), String>;
    /// Puts it back exactly as it was.
    fn release(&mut self, fan: &str) -> Result<(), String>;
    /// Why some fans cannot be seen.
    fn problem(&self) -> Option<String>;
    /// Whether the motherboard has lights that can be set.
    fn has_light(&self) -> bool;
    fn read_light(&mut self) -> Result<Vec<(u8, u8)>, String>;
    fn show(&mut self, colour: [u8; 3]) -> Result<(), String>;
    /// Only while a colour is shown.
    fn use_light_pins(&mut self) -> Result<(), String>;
    /// Puts the lights back exactly as they were.
    fn release_light(&mut self) -> Result<(), String>;
}

struct Driven {
    speed: u8,
    /// What it was last set to.
    given: Option<u8>,
    /// It has turned since Rigsapp drives it.
    turned: bool,
    still: u8,
}

pub struct Keeper<M> {
    machine: M,
    driven: BTreeMap<String, Driven>,
    /// Given back because they stood still, and at which speed.
    stalled: BTreeMap<String, u8>,
    heard: Instant,
    looked: Option<Instant>,
    too_hot: bool,
    graphics_too_hot: bool,
    /// Looks in a row without the processor's temperature; `None`: it was never known.
    unread: Option<u8>,
    lit: bool,
}

impl<M: Machine> Keeper<M> {
    pub fn new(machine: M, now: Instant) -> Self {
        Self {
            machine,
            driven: BTreeMap::new(),
            stalled: BTreeMap::new(),
            heard: now,
            looked: None,
            too_hot: false,
            graphics_too_hot: false,
            unread: None,
            lit: false,
        }
    }

    pub fn machine(&mut self) -> &mut M {
        &mut self.machine
    }

    /// Nothing is driven: the helper may sleep until the next request.
    pub fn idle(&self) -> bool {
        self.driven.is_empty() && !self.lit
    }

    pub fn answer(&mut self, request: &Request, now: Instant) -> Reply {
        self.heard = now;
        let mut problem = None;
        match request {
            Request::Read => {}
            Request::Light { colour } => return self.light(*colour),
            Request::LookAtLight => {
                let read = self.machine.read_light();
                let mut reply = self.about_light(read.as_ref().err().cloned());
                if let (Some(light), Ok(registers)) = (&mut reply.light, read) {
                    light.registers = registers;
                }
                return reply;
            }
            Request::UseLightPins => {
                let done = if self.lit {
                    self.machine.use_light_pins()
                } else {
                    Err("choose a colour first".to_owned())
                };
                return self.about_light(done.err());
            }
            Request::Set { speeds } => {
                let fans = self.machine.fans();
                for (id, speed) in speeds {
                    match fans.iter().find(|fan| fan.id == *id && fan.settable) {
                        Some(fan) => self.drive(fan, *speed),
                        None => problem = Some(format!("no such fan: {id}")),
                    }
                }
            }
            Request::Release { fans } => {
                let ids: Vec<String> = if fans.is_empty() {
                    self.driven.keys().cloned().collect()
                } else {
                    fans.clone()
                };
                for id in ids {
                    self.stalled.remove(&id);
                    if let Err(error) = self.give_back(&id) {
                        problem = Some(error);
                    }
                }
            }
        }
        let applied = self.look(now);
        self.reply(problem.or(applied))
    }

    fn light(&mut self, colour: Option<[u8; 3]>) -> Reply {
        let done = match colour {
            Some(colour) => {
                // Even if it fails: some of it may be done.
                self.lit |= self.machine.has_light();
                self.machine.show(colour)
            }
            None => self.give_light_back(),
        };
        self.about_light(done.err())
    }

    fn about_light(&self, problem: Option<String>) -> Reply {
        Reply {
            version: VERSION,
            light: self.board_light(),
            problem: self.machine.problem().or(problem),
            ..Reply::default()
        }
    }

    fn board_light(&self) -> Option<BoardLight> {
        self.machine.has_light().then(|| BoardLight {
            driven: self.lit,
            registers: Vec::new(),
        })
    }

    fn give_light_back(&mut self) -> Result<(), String> {
        if self.lit {
            self.machine.release_light()?;
            self.lit = false;
        }
        Ok(())
    }

    /// To call at least every [`TICK`] while something is driven.
    pub fn tick(&mut self, now: Instant) {
        if now.duration_since(self.heard) >= GONE_AFTER {
            self.release_all();
        } else if self.looked.is_none_or(|looked| now.duration_since(looked) >= TICK) {
            self.look(now);
        }
    }

    /// Rigsapp is gone, the PC goes to sleep, or the helper stops.
    pub fn release_all(&mut self) {
        let ids: Vec<String> = self.driven.keys().cloned().collect();
        for id in ids {
            // Tried again by the next tick when it fails: it stays driven.
            let _ = self.give_back(&id);
        }
        let _ = self.give_light_back();
        self.stalled.clear();
        self.too_hot = false;
        self.graphics_too_hot = false;
    }

    fn drive(&mut self, fan: &Fan, speed: u8) {
        let speed = speed.clamp(fan.least, 100);
        // Only a higher speed is another try.
        if self.stalled.get(&fan.id).is_some_and(|stopped| speed <= *stopped) {
            return;
        }
        self.stalled.remove(&fan.id);
        let driven = self.driven.entry(fan.id.clone()).or_insert(Driven {
            speed,
            given: None,
            turned: fan.rpm.is_some_and(|rpm| rpm > 0),
            still: 0,
        });
        driven.speed = speed;
    }

    fn give_back(&mut self, id: &str) -> Result<(), String> {
        if self.driven.contains_key(id) {
            self.machine.release(id)?;
            self.driven.remove(id);
        }
        Ok(())
    }

    /// Checks everything, and applies the speeds. Gives what went wrong.
    fn look(&mut self, now: Instant) -> Option<String> {
        self.looked = Some(now);
        if self.driven.is_empty() {
            return None;
        }
        let processor = self.machine.processor_c();
        self.too_hot = processor.is_some_and(|c| c >= if self.too_hot { COOLED } else { TOO_HOT });
        self.unread = match processor {
            Some(_) => Some(0),
            None => self.unread.map(|looks| looks.saturating_add(1)),
        };
        let blind = self.unread.is_some_and(|looks| looks >= BLIND_AFTER);
        let limit = if self.graphics_too_hot {
            GRAPHICS_COOLED
        } else {
            GRAPHICS_TOO_HOT
        };
        self.graphics_too_hot = self.driven.keys().any(|id| id.starts_with("card-"))
            && self.machine.graphics_c().is_some_and(|c| c >= limit);
        let fans = self.machine.fans();
        let mut problem = None;
        let mut stalled = Vec::new();
        for (id, driven) in &mut self.driven {
            let Some(fan) = fans.iter().find(|fan| fan.id == *id) else {
                continue;
            };
            match fan.rpm {
                Some(0) if driven.turned && driven.given.is_some() => driven.still += 1,
                Some(rpm) => {
                    driven.turned |= rpm > 0;
                    driven.still = 0;
                }
                None => {}
            }
            if driven.still >= STALLED_AFTER {
                stalled.push((id.clone(), driven.speed));
                continue;
            }
            let wanted = match fan.kind {
                Kind::Motherboard if self.too_hot => 100,
                Kind::Motherboard if blind => driven.speed.max(BLIND),
                Kind::Graphics if self.graphics_too_hot => 100,
                _ => driven.speed,
            };
            // Also when something else changed it since.
            let there = fan.speed.is_none_or(|speed| speed.abs_diff(wanted) <= 2);
            if driven.given != Some(wanted) || !there {
                match self.machine.set(id, wanted) {
                    Ok(()) => driven.given = Some(wanted),
                    Err(error) => problem = Some(error),
                }
            }
        }
        for (id, speed) in stalled {
            if self.give_back(&id).is_ok() {
                self.stalled.insert(id, speed);
            }
        }
        problem
    }

    fn reply(&mut self, problem: Option<String>) -> Reply {
        let mut fans = self.machine.fans();
        for fan in &mut fans {
            fan.driven = self.driven.contains_key(&fan.id);
            fan.stalled = self.stalled.contains_key(&fan.id);
        }
        Reply {
            version: VERSION,
            processor_c: self.machine.processor_c(),
            processor_w: self.machine.processor_w(),
            board_c: self.machine.board_c(),
            memory_c: self.machine.memory_c(),
            fans,
            too_hot: self.too_hot || self.graphics_too_hot,
            problem: problem.or_else(|| self.machine.problem()),
            light: self.board_light(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[derive(Default)]
    struct State {
        processor: Option<f32>,
        graphics: Option<f32>,
        speeds: BTreeMap<String, u8>,
        log: Vec<String>,
        /// Under this speed, the fan stands still.
        turns_from: u8,
        /// A motherboard without lights.
        dark: bool,
    }

    #[derive(Clone, Default)]
    struct Simulated(Rc<RefCell<State>>);

    impl Machine for Simulated {
        fn processor_c(&mut self) -> Option<f32> {
            self.0.borrow().processor
        }

        fn graphics_c(&mut self) -> Option<f32> {
            self.0.borrow().graphics
        }

        fn fans(&mut self) -> Vec<Fan> {
            let state = self.0.borrow();
            ["a", "b", "card-0-0"]
                .map(|id| {
                    let speed = state.speeds.get(id).copied().unwrap_or(55);
                    Fan {
                        id: id.to_owned(),
                        kind: if id == "card-0-0" {
                            Kind::Graphics
                        } else {
                            Kind::Motherboard
                        },
                        device: "chip".to_owned(),
                        number: 1,
                        rpm: Some(if speed < state.turns_from {
                            0
                        } else {
                            u16::from(speed) * 20
                        }),
                        speed: Some(speed),
                        least: 30,
                        settable: true,
                        driven: false,
                        stalled: false,
                    }
                })
                .to_vec()
        }

        fn set(&mut self, fan: &str, speed: u8) -> Result<(), String> {
            let mut state = self.0.borrow_mut();
            state.log.push(format!("{fan}={speed}"));
            state.speeds.insert(fan.to_owned(), speed);
            Ok(())
        }

        fn release(&mut self, fan: &str) -> Result<(), String> {
            let mut state = self.0.borrow_mut();
            state.log.push(format!("{fan} back"));
            state.speeds.remove(fan);
            Ok(())
        }

        fn problem(&self) -> Option<String> {
            None
        }

        fn has_light(&self) -> bool {
            !self.0.borrow().dark
        }

        fn read_light(&mut self) -> Result<Vec<(u8, u8)>, String> {
            if self.0.borrow().dark {
                return Err("no light here".to_owned());
            }
            Ok(vec![(0xE0, 1)])
        }

        fn show(&mut self, colour: [u8; 3]) -> Result<(), String> {
            self.read_light()?;
            self.0.borrow_mut().log.push(format!("light {colour:?}"));
            Ok(())
        }

        fn use_light_pins(&mut self) -> Result<(), String> {
            self.0.borrow_mut().log.push("pins".to_owned());
            Ok(())
        }

        fn release_light(&mut self) -> Result<(), String> {
            self.0.borrow_mut().log.push("light back".to_owned());
            Ok(())
        }
    }

    fn keeper() -> (Keeper<Simulated>, Simulated, Instant) {
        let machine = Simulated::default();
        machine.0.borrow_mut().processor = Some(40.0);
        let now = Instant::now();
        (Keeper::new(machine.clone(), now), machine, now)
    }

    fn set(id: &str, speed: u8) -> Request {
        Request::Set {
            speeds: vec![(id.to_owned(), speed)],
        }
    }

    fn log(machine: &Simulated) -> Vec<String> {
        std::mem::take(&mut machine.0.borrow_mut().log)
    }

    #[test]
    fn a_fan_is_driven_until_rigsapp_is_silent() {
        let (mut keeper, machine, now) = keeper();
        let reply = keeper.answer(&set("a", 10), now);
        assert_eq!(log(&machine), ["a=30"], "never under its floor");
        assert_eq!((reply.fans[0].driven, reply.fans[1].driven), (true, false));
        keeper.tick(now + Duration::from_secs(6));
        assert!(log(&machine).is_empty(), "nothing to change");
        keeper.answer(&Request::Read, now + Duration::from_secs(6));
        keeper.tick(now + Duration::from_secs(12));
        assert!(!keeper.idle());
        keeper.tick(now + Duration::from_secs(13));
        assert_eq!(log(&machine), ["a back"]);
        assert!(keeper.idle());
    }

    #[test]
    fn a_hot_processor_gets_everything() {
        let (mut keeper, machine, now) = keeper();
        keeper.answer(&set("a", 40), now);
        machine.0.borrow_mut().processor = Some(96.0);
        keeper.tick(now + TICK);
        machine.0.borrow_mut().processor = Some(88.0);
        assert!(keeper.answer(&set("a", 40), now).too_hot, "until it has cooled");
        machine.0.borrow_mut().processor = Some(80.0);
        keeper.tick(now + TICK);
        assert_eq!(log(&machine), ["a=40", "a=100", "a=40"]);
        keeper.release_all();
    }

    #[test]
    fn a_hot_graphics_card_gets_its_own_fans() {
        let (mut keeper, machine, now) = keeper();
        keeper.answer(&set("a", 40), now);
        keeper.answer(&set("card-0-0", 40), now);
        machine.0.borrow_mut().graphics = Some(89.0);
        keeper.tick(now + TICK);
        machine.0.borrow_mut().graphics = Some(80.0);
        assert!(keeper.answer(&Request::Read, now).too_hot, "until it has cooled");
        machine.0.borrow_mut().graphics = Some(70.0);
        keeper.tick(now + TICK);
        assert_eq!(log(&machine), ["a=40", "card-0-0=40", "card-0-0=100", "card-0-0=40"]);
        keeper.release_all();
    }

    #[test]
    fn a_processor_that_is_no_longer_read_is_not_left_with_slow_fans() {
        let (mut keeper, machine, now) = keeper();
        keeper.answer(&set("a", 40), now);
        machine.0.borrow_mut().processor = None;
        keeper.answer(&Request::Read, now);
        keeper.answer(&Request::Read, now);
        assert_eq!(log(&machine), ["a=40"], "a look or two may fail");
        keeper.answer(&Request::Read, now);
        assert_eq!(log(&machine), ["a=60"]);
        machine.0.borrow_mut().processor = Some(50.0);
        keeper.answer(&Request::Read, now);
        assert_eq!(log(&machine), ["a=40"]);
        keeper.release_all();

        // Never known, as on some processors: what the user chose stays.
        let (mut keeper, machine, now) = self::keeper();
        machine.0.borrow_mut().processor = None;
        for _ in 0..5 {
            keeper.answer(&set("a", 40), now);
        }
        assert_eq!(log(&machine), ["a=40"]);
        keeper.release_all();
    }

    #[test]
    fn a_fan_that_stops_turning_is_given_back() {
        let (mut keeper, machine, now) = keeper();
        machine.0.borrow_mut().turns_from = 35;
        for _ in 0..4 {
            keeper.answer(&set("a", 30), now);
        }
        assert_eq!(log(&machine), ["a=30", "a back"]);
        let reply = keeper.answer(&Request::Read, now);
        assert!(reply.fans[0].stalled && !reply.fans[0].driven);
        keeper.answer(&set("a", 30), now);
        assert!(log(&machine).is_empty(), "not tried again at the same speed");
        assert!(!keeper.answer(&set("a", 50), now).fans[0].stalled);
        assert_eq!(log(&machine), ["a=50"]);
        keeper.release_all();
    }

    #[test]
    fn another_program_does_not_keep_the_fan() {
        let (mut keeper, machine, now) = keeper();
        keeper.answer(&set("a", 60), now);
        machine.0.borrow_mut().speeds.insert("a".to_owned(), 20);
        keeper.tick(now + TICK);
        assert_eq!(log(&machine), ["a=60", "a=60"]);
        keeper.answer(&Request::Release { fans: Vec::new() }, now);
        assert!(keeper.idle());
        assert!(keeper.answer(&set("z", 60), now).problem.is_some());
    }

    #[test]
    fn the_lights_are_driven_until_rigsapp_is_silent() {
        let (mut keeper, machine, now) = keeper();
        let show = Request::Light {
            colour: Some([1, 2, 3]),
        };
        let reply = keeper.answer(&show, now);
        assert!(reply.light.unwrap().driven && reply.fans.is_empty());
        assert!(!keeper.idle());
        keeper.tick(now + Duration::from_secs(6));
        keeper.tick(now + GONE_AFTER);
        assert_eq!(log(&machine), ["light [1, 2, 3]", "light back"]);
        assert!(keeper.idle());

        assert!(keeper.answer(&Request::UseLightPins, now).problem.is_some());
        keeper.answer(&show, now);
        assert_eq!(keeper.answer(&Request::UseLightPins, now).problem, None);
        keeper.answer(&Request::Light { colour: None }, now);
        keeper.answer(&Request::Light { colour: None }, now);
        assert_eq!(
            log(&machine),
            ["light [1, 2, 3]", "pins", "light back"],
            "given back once"
        );
        let light = keeper.answer(&Request::LookAtLight, now).light.unwrap();
        assert_eq!((light.driven, light.registers), (false, vec![(0xE0, 1)]));

        machine.0.borrow_mut().dark = true;
        let reply = keeper.answer(&show, now);
        assert!(reply.light.is_none() && reply.problem.is_some() && keeper.idle());
    }

    #[test]
    fn the_fans_are_looked_at_as_often_whatever_the_lights_do() {
        let (mut keeper, machine, now) = keeper();
        keeper.answer(&set("a", 60), now);
        log(&machine);
        for tenth in 1..=30 {
            machine.0.borrow_mut().speeds.insert("a".to_owned(), 20);
            let now = now + Duration::from_millis(100 * tenth);
            keeper.answer(&Request::Light { colour: Some([0; 3]) }, now);
            keeper.tick(now);
        }
        assert_eq!(log(&machine).iter().filter(|line| *line == "a=60").count(), 1);
    }
}
