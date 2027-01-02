//! What one deck shows, and what a press on it means. No thread and no Win32: `decks.rs` tells
//! it what happens and when, and does what it answers.
//!
//! Only what changed is drawn again: a page that nobody touches costs nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{BuildHasher, RandomState};
use std::time::{Duration, Instant};

use rigsapp_core::actions::Action;
use rigsapp_core::decks::face::{self, Face, Place, Raster, Size, Writer};
use rigsapp_core::decks::pictures::Film;
use rigsapp_core::decks::{Info, Key, Layout, Page, Rest, Step};
use rigsapp_core::light_show::Colour;
use rigsapp_core::screen::Facts;
use rigsapp_hid::decks::{Event, Model};

use crate::actions::Grip;

use super::panel::{Done, Panel};

/// Held this long, a key does what a long press does.
const LONG: Duration = Duration::from_millis(500);
/// The second press of a double one comes before this.
const DOUBLE: Duration = Duration::from_millis(300);
/// Between two measures of the PC.
pub const MEASURE: Duration = Duration::from_secs(3);
/// While it rests, how often someone back at the PC is looked for.
const LOOK: Duration = Duration::from_secs(2);
/// A finished timer blinks this often.
const BLINK: Duration = Duration::from_millis(500);

const ALARM: Colour = Colour([0xB8, 0x2A, 0x2A]);

/// What the PC does for a press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    /// One after the other.
    Do(Vec<Step>),
    /// The same, by a key still held: a macro may last as long as it is.
    DoHeld(Vec<Step>, Grip),
    /// A key of the keyboard goes down or up, with the key of the deck.
    Hold { usage: u8, modifiers: u8, down: bool },
    /// A timer ended.
    Ring,
}

/// A key: its profile, its page, its number.
type Spot = (usize, u16, u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Timer {
    Until(Instant),
    /// It ended then, and blinks until pressed.
    Over(Instant),
}

#[derive(Debug)]
struct Held {
    since: Instant,
    spot: Spot,
    /// What a short press does, once let go; `None`: done already.
    short: Option<Vec<Step>>,
    long: Vec<Step>,
    shortcut: Option<(u8, u8)>,
    /// What it asked for may last as long as it is held.
    grip: Grip,
}

/// A single press that may be the first of two.
#[derive(Debug)]
struct Single {
    until: Instant,
    steps: Vec<Step>,
}

/// What a key shows: drawn again when it is no longer the same.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Look {
    Nothing,
    Face {
        face: Box<Face>,
        words: String,
        frame: usize,
    },
    /// Its part of the clock over the whole deck.
    Clock(String),
}

#[derive(Default)]
struct Drawn {
    brightness: Option<u8>,
    glow: Option<Colour>,
    keys: BTreeMap<u8, Look>,
    dials: BTreeMap<u8, Look>,
    info: Option<Look>,
    lights: BTreeMap<u8, Colour>,
    dial_lights: BTreeMap<u8, Colour>,
}

/// What the runner reads outside: the PC's facts, the user's pictures, the letters.
pub struct Around<'a> {
    pub facts: &'a Facts,
    pub muted: bool,
    /// The seconds and milliseconds the clock already spent of this minute.
    pub into_minute: Duration,
    /// Nobody has touched the PC for this long.
    pub alone: Duration,
    pub film: &'a mut dyn FnMut(&str) -> Option<std::rc::Rc<Film>>,
    pub writer: &'a mut dyn Writer,
}

pub struct Runner {
    model: &'static Model,
    layout: Layout,
    profile: usize,
    page: u16,
    /// Since when this page is shown: where its animations are.
    page_since: Instant,
    /// The profile last chosen for the program in front.
    for_program: usize,
    /// The keys whose next press is the second one.
    again: BTreeSet<Spot>,
    timers: BTreeMap<Spot, Timer>,
    held: BTreeMap<u8, Held>,
    singles: BTreeMap<Spot, Single>,
    /// The dials held down, and whether each was turned since.
    dials_held: BTreeMap<u8, bool>,
    /// What the next random choice is drawn from.
    dice: u64,
    resting: bool,
    /// Someone may see it: the session is open, the screen on.
    seen: bool,
    used: Instant,
    drawn: Drawn,
    alive_at: Option<Instant>,
}

impl Runner {
    pub fn new(model: &'static Model, layout: Layout, seen: bool, now: Instant) -> Self {
        let page = first_page(&layout, 0);
        Self {
            model,
            layout,
            profile: 0,
            page,
            page_since: now,
            for_program: 0,
            again: BTreeSet::new(),
            timers: BTreeMap::new(),
            held: BTreeMap::new(),
            singles: BTreeMap::new(),
            dials_held: BTreeMap::new(),
            // Seeded by the system, once for each.
            dice: RandomState::new().hash_one(model.id) | 1,
            resting: false,
            seen,
            used: now,
            drawn: Drawn::default(),
            alive_at: None,
        }
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// The profile and the page shown.
    pub fn shown(&self) -> (usize, u16) {
        (self.profile, self.page)
    }

    pub fn asleep(&self) -> bool {
        self.resting
    }

    /// Dark at once, as with a key that does it, or lit again.
    pub fn sleep(&mut self, on: bool, now: Instant) {
        self.resting = on;
        self.used = now;
    }

    /// The user changed it: what is shown stays, if it is still there.
    pub fn set_layout(&mut self, layout: Layout, now: Instant) {
        let name = self
            .layout
            .profiles
            .get(self.profile)
            .map(|profile| profile.name.clone());
        self.layout = layout;
        let kept = self
            .layout
            .profiles
            .iter()
            .position(|profile| Some(&profile.name) == name.as_ref());
        let profile = kept.unwrap_or(0);
        self.for_program = self.for_program.min(self.layout.profiles.len() - 1);
        self.again.clear();
        self.singles.clear();
        self.timers.retain(|spot, _| key_at(&self.layout, *spot).is_some());
        if self.layout.profiles[profile].page(self.page).is_none() || kept.is_none() {
            self.go(profile, first_page(&self.layout, profile), now);
        }
        self.profile = profile;
        self.used = now;
    }

    pub fn go(&mut self, profile: usize, page: u16, now: Instant) {
        self.profile = profile;
        self.page = page;
        self.page_since = now;
        self.used = now;
    }

    /// The program in front changed.
    pub fn in_front(&mut self, program: &str, now: Instant) {
        let wanted = self.layout.profile_of(program).unwrap_or(0);
        if wanted != self.for_program {
            self.for_program = wanted;
            self.go(wanted, first_page(&self.layout, wanted), now);
        }
    }

    pub fn set_seen(&mut self, seen: bool, now: Instant) -> Vec<Order> {
        self.seen = seen;
        self.used = now;
        self.let_go()
    }

    /// The keys held are let go: what they hold on the keyboard must not stay down.
    pub fn let_go(&mut self) -> Vec<Order> {
        self.singles.clear();
        self.dials_held.clear();
        let held = std::mem::take(&mut self.held);
        held.values().for_each(|held| held.grip.let_go());
        let shortcuts = held.into_values().filter_map(|held| held.shortcut);
        shortcuts
            .map(|(usage, modifiers)| Order::Hold {
                usage,
                modifiers,
                down: false,
            })
            .collect()
    }

    fn current(&self) -> Option<&Page> {
        self.layout.profiles.get(self.profile)?.page(self.page)
    }

    pub fn event(&mut self, event: Event, now: Instant) -> Vec<Order> {
        let starts = !matches!(event, Event::Key { down: false, .. } | Event::Dial { down: false, .. });
        // Behind a locked session, nobody opens anything.
        if !self.seen {
            return Vec::new();
        }
        if starts {
            self.used = now;
            // The press that wakes it does nothing else.
            if std::mem::take(&mut self.resting) {
                return Vec::new();
            }
        }
        match event {
            Event::Key { key, down: true } => self.key_down(key, now),
            Event::Key { key, down: false } => self.key_up(key, now),
            Event::Dial { dial, down: true } => {
                if self.model.releases && self.turns_held(dial) {
                    // It may be turned: a press is one let go without that.
                    self.dials_held.insert(dial, false);
                    return Vec::new();
                }
                self.dial(dial, |dial| &dial.press)
            }
            Event::Dial { dial, down: false } => match self.dials_held.remove(&dial) {
                Some(false) => self.dial(dial, |dial| &dial.press),
                _ => Vec::new(),
            },
            Event::Info => Vec::new(),
            Event::Turn { dial, by } => {
                let held = self.dials_held.get_mut(&dial).map(|turned| *turned = true).is_some();
                let steps = self.dial(dial, |dial| match (held, by > 0) {
                    (false, true) => &dial.right,
                    (false, false) => &dial.left,
                    (true, true) => &dial.held_right,
                    (true, false) => &dial.held_left,
                });
                // Turned fast, it says several steps at once.
                let times = usize::from(by.unsigned_abs().min(8));
                steps.into_iter().cycle().take(times).collect()
            }
            Event::Tap { dial, .. } => self.dial(dial, |dial| &dial.tap),
            Event::Swipe { forward } => {
                self.beside(if forward { 1 } else { -1 }, now);
                Vec::new()
            }
        }
    }

    /// Turned while held, this dial does something else.
    fn turns_held(&self, dial: u8) -> bool {
        let dial = self.current().and_then(|page| page.dials.get(&dial));
        dial.is_some_and(|dial| !(dial.held_left.is_empty() && dial.held_right.is_empty()))
    }

    fn dial(&self, dial: u8, what: impl FnOnce(&rigsapp_core::decks::Dial) -> &Vec<Step>) -> Vec<Order> {
        let steps = self.current().and_then(|page| page.dials.get(&dial)).map(what);
        steps
            .filter(|steps| !steps.is_empty())
            .map(|steps| Order::Do(steps.clone()))
            .into_iter()
            .collect()
    }

    fn key_down(&mut self, key: u8, now: Instant) -> Vec<Order> {
        let spot = (self.profile, self.page, key);
        let Some(set) = key_at(&self.layout, spot).cloned() else {
            return Vec::new();
        };
        let second = set.again.as_ref().filter(|_| self.again.contains(&spot));
        let short = second.map_or(&set.press, |again| &again.press).clone();
        let mut held = Held {
            since: now,
            spot,
            short: None,
            long: Vec::new(),
            shortcut: None,
            grip: Grip::default(),
        };
        let mut orders = Vec::new();
        if self.singles.remove(&spot).is_some() {
            held.grip = self.grip();
            orders = self.aside(spot, set.double, &held.grip, now);
        } else if !self.model.releases && !set.double.is_empty() {
            self.wait_for_second(spot, short, now);
        } else if self.model.releases && !(set.hold.is_empty() && set.double.is_empty()) {
            held.short = Some(short);
            held.long = set.hold;
        } else if let ([Step::Shortcut { usage, modifiers }], true) = (&short[..], self.model.releases) {
            let (usage, modifiers) = (*usage, *modifiers);
            held.shortcut = Some((usage, modifiers));
            self.turn_over(spot);
            orders.push(Order::Hold {
                usage,
                modifiers,
                down: true,
            });
        } else {
            held.grip = self.grip();
            orders = self.press(spot, short, &held.grip, now);
        }
        if self.model.releases {
            self.held.insert(key, held);
        }
        orders
    }

    /// Held until the key is let go; a deck that never says it is gives none.
    fn grip(&self) -> Grip {
        if self.model.releases {
            Grip::held()
        } else {
            Grip::default()
        }
    }

    fn key_up(&mut self, key: u8, now: Instant) -> Vec<Order> {
        let Some(held) = self.held.remove(&key) else {
            return Vec::new();
        };
        held.grip.let_go();
        if let Some((usage, modifiers)) = held.shortcut {
            return vec![Order::Hold {
                usage,
                modifiers,
                down: false,
            }];
        }
        match held.short {
            Some(short) if key_at(&self.layout, held.spot).is_some_and(|key| !key.double.is_empty()) => {
                self.wait_for_second(held.spot, short, now);
                Vec::new()
            }
            Some(short) => self.press(held.spot, short, &held.grip, now),
            None => Vec::new(),
        }
    }

    /// One press of a key on which two do something else.
    fn wait_for_second(&mut self, spot: Spot, steps: Vec<Step>, now: Instant) {
        self.singles.insert(
            spot,
            Single {
                until: now + DOUBLE,
                steps,
            },
        );
    }

    /// A long or a double press is its own thing: the key stays on the side it is.
    fn aside(&mut self, spot: Spot, steps: Vec<Step>, grip: &Grip, now: Instant) -> Vec<Order> {
        let turned = self.again.contains(&spot);
        let orders = self.press(spot, steps, grip, now);
        if turned {
            self.again.insert(spot);
        } else {
            self.again.remove(&spot);
        }
        orders
    }

    /// One of `count`, each as likely as the others (xorshift, by George Marsaglia).
    fn draw_lots(&mut self, count: usize) -> usize {
        self.dice ^= self.dice << 13;
        self.dice ^= self.dice >> 7;
        self.dice ^= self.dice << 17;
        (self.dice % count as u64) as usize
    }

    /// A key that goes back and forth is on its other side.
    fn turn_over(&mut self, spot: Spot) {
        if key_at(&self.layout, spot).is_some_and(|key| key.again.is_some()) && !self.again.remove(&spot) {
            self.again.insert(spot);
        }
    }

    fn press(&mut self, spot: Spot, mut steps: Vec<Step>, grip: &Grip, now: Instant) -> Vec<Order> {
        self.turn_over(spot);
        if steps.len() > 1 && key_at(&self.layout, spot).is_some_and(|key| key.random) {
            let drawn = self.draw_lots(steps.len());
            steps = vec![steps.swap_remove(drawn)];
        }
        let minutes = steps.iter().find_map(|step| match step {
            Step::Timer { minutes } => Some(*minutes),
            _ => None,
        });
        if let Some(minutes) = minutes {
            // Pressed while it runs or rings: it stops.
            if self.timers.remove(&spot).is_some() {
                return Vec::new();
            }
            let end = now + Duration::from_secs(u64::from(minutes) * 60);
            self.timers.insert(spot, Timer::Until(end));
        }
        let steps: Vec<Step> = steps
            .into_iter()
            .filter(|step| !matches!(step, Step::Timer { .. }))
            .collect();
        let lasts = |step: &Step| {
            matches!(
                step,
                Step::Pc {
                    action: Action::PlayMacro { .. }
                }
            )
        };
        if steps.is_empty() {
            Vec::new()
        } else if grip.is_held() && steps.iter().any(lasts) {
            vec![Order::DoHeld(steps, grip.clone())]
        } else {
            vec![Order::Do(steps)]
        }
    }

    /// A step that is about the deck itself. `true`: the layout changed, to be kept.
    pub fn own_step(&mut self, step: &Step, now: Instant) -> bool {
        match step {
            Step::OpenPage { page } => {
                if self.layout.profiles[self.profile].page(*page).is_some() {
                    self.go(self.profile, *page, now);
                }
            }
            Step::NextPage => self.beside(1, now),
            Step::PreviousPage => self.beside(-1, now),
            Step::Back => {
                if let Some(parent) = self.current().and_then(|page| page.parent) {
                    self.go(self.profile, parent, now);
                }
            }
            Step::Profile { name } => {
                let wanted = self.layout.profiles.iter().position(|profile| profile.name == *name);
                if let Some(wanted) = wanted {
                    self.go(wanted, first_page(&self.layout, wanted), now);
                }
            }
            Step::Brightness { by } => {
                let brightness = (i16::from(self.layout.brightness) + i16::from(*by)).clamp(5, 100) as u8;
                return std::mem::replace(&mut self.layout.brightness, brightness) != brightness;
            }
            Step::Sleep => self.resting = true,
            _ => {}
        }
        false
    }

    fn beside(&mut self, by: isize, now: Instant) {
        if let Some(page) = self.layout.profiles[self.profile].beside(self.page, by) {
            self.go(self.profile, page, now);
        }
    }

    /// What time brings: long presses, ends of timers.
    pub fn time(&mut self, now: Instant) -> Vec<Order> {
        let mut orders = Vec::new();
        let long: Vec<_> = self
            .held
            .values_mut()
            .filter(|held| {
                held.short.is_some() && !held.long.is_empty() && now.saturating_duration_since(held.since) >= LONG
            })
            .map(|held| {
                held.short = None;
                held.grip = Grip::held();
                (held.spot, std::mem::take(&mut held.long), held.grip.clone())
            })
            .collect();
        for (spot, steps, grip) in long {
            orders.extend(self.aside(spot, steps, &grip, now));
        }
        let alone: Vec<Spot> = self
            .singles
            .iter()
            .filter(|(_, single)| single.until <= now)
            .map(|(spot, _)| *spot)
            .collect();
        for spot in alone {
            if let Some(single) = self.singles.remove(&spot) {
                orders.extend(self.press(spot, single.steps, &Grip::default(), now));
            }
        }
        for timer in self.timers.values_mut() {
            if matches!(*timer, Timer::Until(end) if end <= now) {
                *timer = Timer::Over(now);
                self.resting = false;
                self.used = now;
                orders.push(Order::Ring);
            }
        }
        orders
    }

    /// Whether what it shows is measured on the PC, or is what plays.
    pub fn needs(&self) -> (bool, bool) {
        if !self.seen || self.resting {
            return (false, false);
        }
        let keys = self.current().into_iter().flat_map(|page| page.keys.values());
        let faces = keys
            .flat_map(|key| [Some(&key.face), key.again.as_ref().map(|again| &again.face)])
            .flatten();
        let dials = self
            .current()
            .into_iter()
            .flat_map(|page| page.dials.values())
            .map(|dial| &dial.face);
        let lives: Vec<_> = faces.chain(dials).filter_map(|face| face.live).collect();
        (
            lives.iter().any(|live| live.is_measured()),
            lives.contains(&face::Live::Track),
        )
    }

    /// Forgets what the deck shows: it was unplugged, or something else drew on it.
    pub fn forget_drawn(&mut self) {
        self.drawn = Drawn::default();
        self.alive_at = None;
    }

    /// Draws what changed; returns how long until something may change by itself.
    pub fn draw(
        &mut self,
        panel: &mut dyn Panel,
        around: &mut Around,
        now: Instant,
    ) -> Result<Option<Duration>, rigsapp_hid::TransportError> {
        let mut waits: Vec<Duration> = Vec::new();
        self.rest(around.alone, now, &mut waits);
        let singles = self.singles.values();
        waits.extend(singles.map(|single| single.until.saturating_duration_since(now)));
        let held = self
            .held
            .values()
            .filter(|held| held.short.is_some() && !held.long.is_empty());
        waits.extend(held.map(|held| (held.since + LONG).saturating_duration_since(now)));
        for timer in self.timers.values() {
            match *timer {
                Timer::Until(end) => waits.push(end.saturating_duration_since(now)),
                Timer::Over(_) => waits.push(BLINK),
            }
        }
        if let Some(every) = panel.keep_alive_every() {
            let due = *self.alive_at.get_or_insert(now + every);
            if due <= now {
                panel.keep_alive()?;
                self.alive_at = Some(now + every);
            }
            let next = self.alive_at.unwrap_or(due);
            waits.push(next.saturating_duration_since(now));
        }
        let clock = self.resting && self.layout.rest == Rest::Clock && self.model.keys > 0;
        let dark = !self.seen || (self.resting && !clock);
        let brightness = match (dark, clock) {
            (true, _) => 0,
            (_, true) => self.layout.brightness.min(30),
            _ => self.layout.brightness,
        };
        if dark && self.drawn.brightness == Some(0) {
            // Already dark: what is under it can wait.
            return Ok(waits.into_iter().min());
        }
        let mut changed = false;
        if clock {
            changed |= self.clock(panel, around, &mut waits)?;
        } else if !dark {
            changed |= self.page(panel, around, now, &mut waits)?;
        }
        changed |= self.lights(panel, dark || clock)?;
        if changed {
            panel.show()?;
        }
        // Last: a deck that lights up already shows the right page.
        if self.drawn.brightness != Some(brightness) {
            panel.brightness(brightness)?;
            self.drawn.brightness = Some(brightness);
        }
        Ok(waits.into_iter().min())
    }

    /// Whether it rests now, from how long nobody used it nor the PC.
    fn rest(&mut self, alone: Duration, now: Instant, waits: &mut Vec<Duration>) {
        let Some(after) = self
            .layout
            .rest_after
            .map(|minutes| Duration::from_secs(u64::from(minutes) * 60))
        else {
            return;
        };
        if !self.seen {
            return;
        }
        let idle = now.saturating_duration_since(self.used).min(alone);
        let ringing = self.timers.values().any(|timer| matches!(timer, Timer::Over(_)));
        if idle >= after && !ringing {
            self.resting = true;
            waits.push(LOOK);
        } else if self.resting && idle < LOOK * 2 && now.saturating_duration_since(self.used) >= after {
            // Someone is back at the PC. Put to sleep with a key, it stays dark until pressed.
            self.resting = false;
        } else if !self.resting {
            waits.push(after - idle);
        }
    }

    fn page(
        &mut self,
        panel: &mut dyn Panel,
        around: &mut Around,
        now: Instant,
        waits: &mut Vec<Duration>,
    ) -> Result<bool, rigsapp_hid::TransportError> {
        let mut changed = false;
        let page = self.current().cloned().unwrap_or_default();
        let shown_ms = u64::try_from(now.saturating_duration_since(self.page_since).as_millis()).unwrap_or(0);
        for key in 0..self.model.keys {
            let look = match page.keys.get(&key) {
                Some(set) => self.key_look(set, (self.profile, self.page, key), around, (now, shown_ms), waits),
                None => Look::Nothing,
            };
            if self.drawn.keys.get(&key) == Some(&look) {
                continue;
            }
            if let Some(shape) = self.model.key {
                let raster = drawn(&look, (shape.width.into(), shape.height.into()), around);
                panel.key(key, raster)?;
                self.drawn.keys.insert(key, look);
                changed = true;
            }
        }
        for dial in 0..self.model.dial_screens {
            let look = match page.dials.get(&dial) {
                Some(set) => face_look(&set.face, around, shown_ms, waits),
                None => Look::Nothing,
            };
            if self.drawn.dials.get(&dial) == Some(&look) {
                continue;
            }
            if let Some(shape) = self.model.dial_screen {
                let raster = drawn(&look, (shape.width.into(), shape.height.into()), around);
                panel.dial(dial, raster)?;
                self.drawn.dials.insert(dial, look);
                changed = true;
            }
        }
        if let Some(shape) = self.model.info {
            let look = self.info_look(&page, around, waits);
            if self.drawn.info.as_ref() != Some(&look) {
                panel.info(drawn(&look, (shape.width.into(), shape.height.into()), around))?;
                self.drawn.info = Some(look);
                changed = true;
            }
        }
        Ok(changed)
    }

    fn key_look(
        &self,
        set: &Key,
        spot: Spot,
        around: &mut Around,
        (now, shown_ms): (Instant, u64),
        waits: &mut Vec<Duration>,
    ) -> Look {
        let second = set.again.as_ref().filter(|_| self.again.contains(&spot));
        let (face, press) = second.map_or((&set.face, &set.press), |again| (&again.face, &again.press));
        let mutes = |step: &Step| {
            *step
                == Step::Pc {
                    action: Action::ToggleMicrophone,
                }
        };
        if around.muted && press.iter().any(mutes) {
            let mut muted = face.clone();
            muted.ground = ALARM;
            if muted.icon.is_some() {
                muted.icon = Some("microphone-off".to_owned());
            }
            return face_look(&muted, around, shown_ms, waits);
        }
        match self.timers.get(&spot) {
            Some(Timer::Until(end)) => {
                let left = end.saturating_duration_since(now);
                // Seconds are counted up: 5:00 is seen, 0:00 is the end.
                let seconds = left.as_millis().div_ceil(1000);
                waits.push(Duration::from_millis(
                    (left.as_millis() - (seconds.max(1) - 1) * 1000) as u64 + 1,
                ));
                Look::Face {
                    face: Box::new(counting(face)),
                    words: format!("{}:{:02}", seconds / 60, seconds % 60),
                    frame: 0,
                }
            }
            Some(Timer::Over(since)) => {
                let on = now.saturating_duration_since(*since).as_millis() / BLINK.as_millis() % 2 == 0;
                let mut face = counting(face);
                if on {
                    face.ground = ALARM;
                }
                Look::Face {
                    face: Box::new(face),
                    words: "0:00".to_owned(),
                    frame: 0,
                }
            }
            None => face_look(face, around, shown_ms, waits),
        }
    }

    fn info_look(&self, page: &Page, around: &Around, waits: &mut Vec<Duration>) -> Look {
        let words = match &self.layout.info {
            Info::Nothing => return Look::Nothing,
            Info::Clock => {
                waits.push(next_minute(around));
                format!(
                    "{}   {}",
                    face::Live::Clock.words(around.facts),
                    face::Live::Date.words(around.facts)
                )
            }
            Info::Page => match (
                &page.name,
                self.layout.profiles[self.profile]
                    .sisters(page.parent)
                    .position(|p| p.id == page.id),
            ) {
                (name, Some(at)) if name.is_empty() => format!("{}", at + 1),
                (name, _) => name.clone(),
            },
            Info::Text { text } => text.clone(),
        };
        let face = Face {
            place: Place::Middle,
            size: Size::Large,
            ground: Colour::BLACK,
            ..Face::default()
        };
        Look::Face {
            face: Box::new(face),
            words,
            frame: 0,
        }
    }

    /// The time over all the keys.
    fn clock(
        &mut self,
        panel: &mut dyn Panel,
        around: &mut Around,
        waits: &mut Vec<Duration>,
    ) -> Result<bool, rigsapp_hid::TransportError> {
        waits.push(next_minute(around));
        let words = face::Live::Clock.words(around.facts);
        let (Some(shape), look) = (self.model.key, Look::Clock(words.clone())) else {
            return Ok(false);
        };
        if self.drawn.keys.get(&0) == Some(&look) {
            return Ok(false);
        }
        let (width, height) = (usize::from(shape.width), usize::from(shape.height));
        let columns = usize::from(self.model.columns.max(1));
        let rows = usize::from(self.model.keys).div_ceil(columns);
        let mut whole = Raster::plain(width * columns, height * rows, Colour::BLACK);
        let letters = (whole.height * 3 / 4).min(whole.width * 2 / 5);
        let text = around.writer.write(&words, letters, whole.width, 1);
        let (x, y) = (
            whole.width.saturating_sub(text.width) / 2,
            whole.height.saturating_sub(text.height) / 2,
        );
        whole.stamp(&text, x as isize, y as isize, Face::default().ink);
        for key in 0..self.model.keys {
            let (column, row) = (usize::from(key) % columns, usize::from(key) / columns);
            let lines = (0..height).flat_map(|y| {
                let from = ((row * height + y) * whole.width + column * width) * 3;
                whole.rgb[from..][..width * 3].iter().copied()
            });
            panel.key(
                key,
                Raster {
                    width,
                    height,
                    rgb: lines.collect(),
                },
            )?;
            self.drawn.keys.insert(key, look.clone());
        }
        for dial in 0..self.model.dial_screens {
            if let Some(shape) = self
                .model
                .dial_screen
                .filter(|_| self.drawn.dials.get(&dial) != Some(&Look::Nothing))
            {
                panel.dial(
                    dial,
                    Raster::plain(shape.width.into(), shape.height.into(), Colour::BLACK),
                )?;
                self.drawn.dials.insert(dial, Look::Nothing);
            }
        }
        Ok(true)
    }

    /// The colours of the buttons, of the dials, and around it.
    fn lights(&mut self, panel: &mut dyn Panel, dark: bool) -> Result<bool, rigsapp_hid::TransportError> {
        let page = self.current().cloned().unwrap_or_default();
        let mut changed = false;
        let colour_of = |face: Option<&Face>| match face {
            Some(face) if !dark => face.ground,
            _ => Colour::BLACK,
        };
        if self.model.button_lights {
            for button in 0..self.model.buttons {
                let key = self.model.keys + button;
                let set = page.keys.get(&key);
                let second = set
                    .and_then(|set| set.again.as_ref())
                    .filter(|_| self.again.contains(&(self.profile, self.page, key)));
                let face = second.map(|again| &again.face).or(set.map(|set| &set.face));
                let colour = colour_of(face);
                if self.drawn.lights.get(&button) != Some(&colour) {
                    panel.button_colour(button, colour.0)?;
                    self.drawn.lights.insert(button, colour);
                    changed = true;
                }
            }
        }
        if self.model.dial_lights {
            for dial in 0..self.model.dials {
                let colour = colour_of(page.dials.get(&dial).map(|dial| &dial.face));
                if self.drawn.dial_lights.get(&dial) != Some(&colour) {
                    panel.dial_colour(dial, colour.0)?;
                    self.drawn.dial_lights.insert(dial, colour);
                }
            }
        }
        if let Some(glow) = self.layout.glow.filter(|_| self.model.glow > 0) {
            let glow = if dark { Colour::BLACK } else { glow };
            if self.drawn.glow != Some(glow) {
                panel.glow(glow.0)?;
                self.drawn.glow = Some(glow);
            }
        }
        Ok(changed)
    }

    /// The deck is given back.
    pub fn leave(&mut self, panel: &mut dyn Panel) -> Done {
        // As bright as it was for the user, for what it shows by itself.
        if self.drawn.brightness == Some(0) {
            panel.brightness(self.layout.brightness)?;
        }
        panel.leave()
    }
}

fn first_page(layout: &Layout, profile: usize) -> u16 {
    let profile = layout.profiles.get(profile);
    profile
        .and_then(|profile| profile.sisters(None).next())
        .map_or(0, |page| page.id)
}

fn key_at(layout: &Layout, (profile, page, key): Spot) -> Option<&Key> {
    layout.profiles.get(profile)?.page(page)?.keys.get(&key)
}

/// The face of a timer that runs: what is left takes the room of the text.
fn counting(face: &Face) -> Face {
    Face {
        live: None,
        icon: None,
        picture: None,
        place: Place::Middle,
        size: Size::Large,
        ..face.clone()
    }
}

/// Just after the clock turns, not just before.
fn next_minute(around: &Around) -> Duration {
    Duration::from_secs(60).saturating_sub(around.into_minute) + Duration::from_millis(15)
}

fn face_look(face: &Face, around: &mut Around, shown_ms: u64, waits: &mut Vec<Duration>) -> Look {
    match face.live {
        Some(live) if live.is_measured() => waits.push(MEASURE),
        Some(face::Live::Clock | face::Live::Date) => waits.push(next_minute(around)),
        _ => {}
    }
    let mut frame = 0;
    if let Some(film) = face.picture.as_deref().and_then(|name| (around.film)(name)) {
        let (at, wait) = film.at(shown_ms);
        frame = at;
        // Left alone for a minute, its pictures stop where they are.
        waits.extend(
            wait.filter(|_| around.alone < Duration::from_secs(60))
                .map(Duration::from_millis),
        );
    }
    Look::Face {
        face: Box::new(face.clone()),
        words: face.words(around.facts),
        frame,
    }
}

fn drawn(look: &Look, size: (usize, usize), around: &mut Around) -> Raster {
    match look {
        Look::Nothing | Look::Clock(_) => Raster::plain(size.0, size.1, Colour::BLACK),
        Look::Face { face, words, frame } => {
            let film = face.picture.as_deref().and_then(|name| (around.film)(name));
            let picture = film
                .as_ref()
                .and_then(|film| film.frames.get(*frame))
                .map(|(picture, _)| picture);
            face::draw(face, words, size, picture, around.writer)
        }
    }
}

#[cfg(test)]
#[path = "runner_tests.rs"]
mod tests;
