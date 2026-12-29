//! What the test of a device makes of what it hears: a button that clicks twice on its own, a
//! key that says nothing, a stick that does not come back. No I/O, no window, no clock: every
//! moment comes with what happened (`src/check_input.rs`, or the demo).
//!
//! A healthy device must never be accused. A fast double-click leaves some 50 ms between the
//! release and the next press, a worn switch bounces back within 20: [`BOUNCE_MS`] is between.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use rigsapp_core::raw_key::{Prefix, RawKey, usage};

/// Released then pressed again within this: no finger does it.
pub const BOUNCE_MS: f64 = 25.0;
/// Presses closer than this, one after the other, are two fingers on one button.
const FRANTIC_MS: f64 = 150.0;
/// Two edges of one bounce come closer than this.
const EDGE_MS: f64 = 45.0;
/// The clicks a button is judged on; one odd click asks for more.
pub const CLICKS: usize = 20;
const CLICKS_FOR_ONE_ODD: usize = 60;
/// How long a stick must stay put to be at rest, and how long one that trembles is waited for.
const REST_MS: f64 = 300.0;
const TREMBLE_MS: f64 = 1500.0;
/// How often each stick is let go.
pub const RESTS: usize = 3;
/// How far from the middle a stick at rest may be, in %: nothing to say under the first, more
/// than most games ignore over the second (XInput's own dead zone is 24 %).
const SLIGHT_OFF: i32 = 8;
const DRIFT_OFF: i32 = 15;
/// Ignored beyond where it settles, in %: it does not come back to the same place every time.
const ZONE_MARGIN: i32 = 3;
/// One time let go this much further than usual is a finger still on it, not the stick.
const ZONE_SPREAD: i32 = 8;
/// Ignoring more than this takes too much of the stick away: it is worn out.
const ZONE_MOST: i32 = 40;
/// Further than this, it is still held.
const HELD: f32 = 0.4;
const PUSHED: f32 = 0.7;
/// Reports per second a mouse can be set to.
const RATES: [u32; 7] = [125, 250, 500, 1000, 2000, 4000, 8000];
/// The mouse's reports are counted over this long, in steps of `PACE_MS`.
const PACE_MS: f64 = 50.0;
const PACE_STEPS: usize = 8;
pub const PACE_BARS: usize = 40;

/// How a part of the device does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Waiting,
    Going,
    Good,
    Doubt,
    Bad,
}

/// What a device just did.
#[derive(Debug, Clone, PartialEq)]
pub enum What {
    /// One report of a mouse. `down` and `up`: a bit for each of the five buttons, left first.
    Mouse {
        moved: bool,
        down: u8,
        up: u8,
    },
    Key {
        key: RawKey,
        down: bool,
    },
    /// From -1 to 1, to the right and up. No second one: the controller has a single stick.
    Sticks {
        left: Point,
        right: Option<Point>,
    },
}

pub type Point = (f32, f32);

#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    /// Milliseconds, from any start: when it was read, and when Windows says it came (coarser,
    /// but right even when the reading was late).
    pub at: f64,
    pub posted: f64,
    /// It comes from the device tested.
    pub ours: bool,
    pub what: What,
}

/// The time between two events: the longer of what the two clocks say, so that events read
/// late, in a bunch, never pass for a bounce.
fn gap(from: (f64, f64), to: (f64, f64)) -> f64 {
    (to.0 - from.0).max(to.1 - from.1)
}

/// A press and the releases and presses that followed too fast for a finger.
#[derive(Debug, Clone, Default)]
struct Click {
    at: f64,
    /// Presses beyond the first, and those of them too far apart for the bounces of one switch.
    again: usize,
    far: usize,
    last: f64,
}

/// A button of the mouse, or a key: anything pressed and released.
#[derive(Debug, Clone, Default)]
struct Switch {
    pressed: bool,
    released: Option<(f64, f64)>,
    clicks: Vec<Click>,
}

impl Switch {
    fn change(&mut self, down: bool, when: (f64, f64)) {
        // Windows repeats a key held down.
        if down == self.pressed {
            return;
        }
        self.pressed = down;
        if !down {
            self.released = Some(when);
            return;
        }
        let bounced = self.released.is_some_and(|released| gap(released, when) < BOUNCE_MS);
        match self.clicks.last_mut() {
            Some(click) if bounced => {
                click.again += 1;
                click.far += usize::from(when.0 - click.last > EDGE_MS);
                click.last = when.0;
            }
            _ => self.clicks.push(Click {
                at: when.0,
                last: when.0,
                ..Click::default()
            }),
        }
    }

    /// What was held may have been released unheard.
    fn forget_held(&mut self) {
        self.pressed = false;
        self.released = None;
    }

    /// Whether this click counted twice. Not in the middle of frantic clicking, where two
    /// fingers on one button look the same.
    fn twice(&self, place: usize) -> bool {
        let click = &self.clicks[place];
        let after = |other: Option<&Click>| other.is_none_or(|next| next.at - click.last >= FRANTIC_MS);
        let before = place.checked_sub(1).map(|before| &self.clicks[before]);
        click.again > 0
            && click.far < 2
            && before.is_none_or(|before| click.at - before.last >= FRANTIC_MS)
            && after(self.clicks.get(place + 1))
    }

    fn doubles(&self) -> usize {
        (0..self.clicks.len()).filter(|&place| self.twice(place)).count()
    }

    /// The last clicks came faster than one finger's.
    fn frantic(&self) -> bool {
        let last = &self.clicks[self.clicks.len().saturating_sub(5)..];
        let fast = last.len() == 5 && last.windows(2).all(|two| two[1].at - two[0].at < FRANTIC_MS);
        fast || self.clicks.last().is_some_and(|click| click.far >= 2)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ButtonSaid {
    pub tone: Tone,
    pub pressed: bool,
    pub clicks: usize,
    pub doubles: usize,
    pub frantic: bool,
    /// The last clicks, `true`: counted twice.
    pub trail: Vec<bool>,
}

/// The test of a mouse.
#[derive(Debug, Default)]
pub struct MouseCheck {
    buttons: [Switch; 5],
    last: Option<usize>,
    /// Reports counted in the step of [`PACE_MS`] going on, which starts at the second number.
    step: (u32, f64),
    moved_at: Option<f64>,
    /// Steps in a row the mouse never stopped in.
    steady: VecDeque<u32>,
    bars: VecDeque<u32>,
    best: f64,
    /// Whole stretches of steady movement heard.
    stretches: usize,
    /// The reports per second it is set to, when known.
    pub set: Option<u32>,
}

impl MouseCheck {
    /// `set`: the reports per second it is set to, when known.
    pub fn new(set: Option<u32>) -> Self {
        Self { set, ..Self::default() }
    }

    fn hear(&mut self, moved: bool, down: u8, up: u8, when: (f64, f64)) {
        for (place, button) in self.buttons.iter_mut().enumerate() {
            let bit = 1 << place;
            if up & bit != 0 {
                button.change(false, when);
            }
            if down & bit != 0 {
                button.change(true, when);
                self.last = Some(place);
            }
        }
        if moved {
            self.count(when.0);
        }
    }

    fn count(&mut self, at: f64) {
        // A pause: what comes is another movement.
        if self.moved_at.is_none_or(|last| at - last > 25.0) {
            self.step = (0, at);
            self.steady.clear();
        }
        self.moved_at = Some(at);
        while at - self.step.1 >= PACE_MS {
            self.steady.push_back(self.step.0);
            self.bars.push_back(self.step.0);
            self.step = (0, self.step.1 + PACE_MS);
            if self.bars.len() > PACE_BARS {
                self.bars.pop_front();
            }
            if self.steady.len() == PACE_STEPS {
                let reports: u32 = self.steady.iter().sum();
                self.best = self
                    .best
                    .max(f64::from(reports) * 1000.0 / (PACE_MS * PACE_STEPS as f64));
                self.stretches += 1;
                self.steady.pop_front();
            }
        }
        self.step.0 += 1;
    }

    /// `role`: from 0, left, right, middle, back, forward.
    pub fn button(&self, role: usize) -> ButtonSaid {
        let button = &self.buttons[role];
        let (clicks, doubles, frantic) = (button.clicks.len(), button.doubles(), button.frantic());
        let enough = clicks >= CLICKS;
        ButtonSaid {
            tone: match doubles {
                _ if clicks == 0 => Tone::Waiting,
                2.. => Tone::Bad,
                1 if clicks < CLICKS_FOR_ONE_ODD => Tone::Doubt,
                _ if enough && !frantic => Tone::Good,
                _ => Tone::Going,
            },
            pressed: button.pressed,
            clicks,
            doubles,
            frantic,
            trail: (clicks.saturating_sub(CLICKS)..clicks)
                .map(|place| button.twice(place))
                .collect(),
        }
    }

    /// The button clicked last.
    pub fn last(&self) -> Option<usize> {
        self.last
    }

    /// Reports per second, as mice are sold: 0 before a steady movement.
    pub fn rate(&self) -> u32 {
        let near = RATES.iter().rev().find(|&&rate| self.best >= f64::from(rate) * 0.85);
        near.copied().unwrap_or(self.best as u32)
    }

    pub fn rate_tone(&self) -> Tone {
        let rate = self.rate();
        // A slow hand gives fewer reports than the mouse can: time to go faster first.
        let tried = self.stretches >= 60;
        match self.set {
            _ if rate == 0 => Tone::Waiting,
            Some(set) if rate >= set => Tone::Good,
            Some(_) if tried => Tone::Doubt,
            None if tried && rate >= RATES[0] => Tone::Good,
            _ => Tone::Going,
        }
    }

    /// The last movements, from 0 to 1.
    pub fn pace(&self) -> Vec<f32> {
        let most = self.set.map_or(self.best * 1.15, f64::from).max(self.best).max(1.0);
        self.bars
            .iter()
            .map(|&reports| (f64::from(reports) * 1000.0 / PACE_MS / most) as f32)
            .collect()
    }
}

/// The key that types a usage, whatever number its layout gives it: the one over Enter has two.
pub fn one_number(usage: u8) -> u8 {
    if usage == 0x32 { 0x31 } else { usage }
}

/// The test of a keyboard, by HID usage.
#[derive(Debug, Default)]
pub struct KeyboardCheck {
    keys: BTreeMap<u8, Switch>,
    /// Pause sends the code of Num Lock right after its own.
    pause_at: Option<f64>,
    escape_since: Option<f64>,
}

impl KeyboardCheck {
    fn hear(&mut self, key: RawKey, down: bool, when: (f64, f64)) {
        if key.prefix == Prefix::E1 {
            self.pause_at = Some(when.0);
        } else if key.scan == 0x45
            && key.prefix == Prefix::None
            && self.pause_at.is_some_and(|pause| when.0 - pause < BOUNCE_MS)
        {
            return;
        }
        let Some(usage) = usage(key).map(one_number) else {
            return;
        };
        if usage == 0x29 {
            self.escape_since = down.then(|| self.escape_since.unwrap_or(when.0));
        }
        self.keys.entry(usage).or_default().change(down, when);
    }

    pub fn seen(&self, usage: u8) -> bool {
        self.keys.contains_key(&usage)
    }

    pub fn pressed(&self, usage: u8) -> bool {
        self.keys.get(&usage).is_some_and(|key| key.pressed)
    }

    /// Wrote twice for one press: once may be chance, until it is pressed a few times more.
    pub fn doubled(&self, usage: u8) -> Tone {
        let Some(key) = self.keys.get(&usage) else {
            return Tone::Waiting;
        };
        match key.doubles() {
            0 => Tone::Good,
            1 if key.clicks.len() >= 5 => Tone::Good,
            1 => Tone::Going,
            _ => Tone::Doubt,
        }
    }

    /// How long Esc has been held at `now`.
    pub fn escape_held(&self, now: f64) -> f64 {
        self.escape_since.map_or(0.0, |since| now - since)
    }
}

/// A stick, let go again and again.
#[derive(Debug, Clone, Default)]
pub struct StickCheck {
    pub at: Point,
    pub present: bool,
    pub pushed: bool,
    /// Since when it has not moved, and where it was then.
    still: (f64, Point),
    /// Back near the middle since then.
    let_go: Option<f64>,
    pub rests: Vec<Point>,
}

fn away(from: Point, to: Point) -> f32 {
    (from.0 - to.0).hypot(from.1 - to.1)
}

impl StickCheck {
    fn hear(&mut self, at: Point, now: f64) {
        self.present = true;
        self.at = at;
        if away(self.still.1, at) > 0.03 {
            self.still = (now, at);
        }
        let far = away((0.0, 0.0), at);
        if far >= PUSHED {
            self.pushed = true;
        }
        if far >= HELD {
            self.let_go = None;
        } else if self.pushed && self.let_go.is_none() {
            self.let_go = Some(now);
        }
        self.look(now);
    }

    /// A controller says nothing while nothing moves: time passes all the same.
    fn look(&mut self, now: f64) {
        let Some(let_go) = self.let_go else { return };
        let settled = now - self.still.0 >= REST_MS && now - let_go >= REST_MS;
        if settled || now - let_go >= TREMBLE_MS {
            self.rests.push(self.at);
            if self.rests.len() > 6 {
                self.rests.remove(0);
            }
            self.pushed = false;
            self.let_go = None;
        }
    }

    /// How far from the middle it settles, in %: the middle one of the times it was let go.
    pub fn off(&self) -> i32 {
        let mut far: Vec<f32> = self.rests.iter().map(|&rest| away((0.0, 0.0), rest)).collect();
        far.sort_by(f32::total_cmp);
        far.get(far.len() / 2).map_or(0, |far| (far * 100.0).round() as i32)
    }

    /// How much to ignore around the middle so that games no longer see it move, in %, for a
    /// stick that does. `hidden`: what the controller already ignores by itself; it spreads the
    /// rest over the whole range, so what is heard is less than how far the stick really is.
    pub fn zone(&self, hidden: i32) -> Option<Zone> {
        if self.tone() != Tone::Bad {
            return None;
        }
        let far = self.rests.iter().map(|&rest| away((0.0, 0.0), rest) * 100.0);
        let far = (far.fold(0.0, f32::max).ceil() as i32).min(self.off() + ZONE_SPREAD);
        let hidden = hidden.clamp(0, 100);
        let real = hidden + (far * (100 - hidden) + 99) / 100;
        Some(match real + ZONE_MARGIN {
            zone if zone > ZONE_MOST => Zone::WornOut,
            zone => Zone::Ignore(zone),
        })
    }

    pub fn tone(&self) -> Tone {
        match (self.rests.len(), self.off()) {
            (0, _) => Tone::Waiting,
            (rests, _) if rests < RESTS => Tone::Going,
            (_, off) if off > DRIFT_OFF => Tone::Bad,
            (_, off) if off > SLIGHT_OFF => Tone::Doubt,
            _ => Tone::Good,
        }
    }
}

/// What can be done for a stick that moves on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// Ignore this much around the middle, in %.
    Ignore(i32),
    WornOut,
}

#[derive(Debug, Default)]
pub struct ControllerCheck {
    pub left: StickCheck,
    pub right: StickCheck,
}

/// One test, of the device a page is about.
#[derive(Debug)]
pub enum Test {
    Mouse(Box<MouseCheck>),
    Keyboard(KeyboardCheck),
    Controller(ControllerCheck),
}

/// A test going on, and whether anything is heard at all.
#[derive(Debug)]
pub struct Session {
    pub test: Test,
    heard: bool,
    other: bool,
    /// Since when it waits for a first sign.
    waiting: Option<f64>,
    now: f64,
}

impl Session {
    pub fn new(test: Test) -> Self {
        Self {
            test,
            heard: false,
            other: false,
            waiting: None,
            now: 0.0,
        }
    }

    pub fn hear(&mut self, heard: &Heard) {
        self.now = self.now.max(heard.at);
        if !heard.ours {
            self.other = true;
            return;
        }
        let when = (heard.at, heard.posted);
        match (&mut self.test, &heard.what) {
            (Test::Mouse(mouse), What::Mouse { moved, down, up }) => mouse.hear(*moved, *down, *up, when),
            (Test::Keyboard(keyboard), What::Key { key, down }) => keyboard.hear(*key, *down, when),
            (Test::Controller(controller), What::Sticks { left, right }) => {
                controller.left.hear(*left, heard.at);
                if let Some(right) = right {
                    controller.right.hear(*right, heard.at);
                }
            }
            _ => return,
        }
        self.heard = true;
    }

    /// Time passes.
    pub fn at(&mut self, now: f64) {
        self.now = self.now.max(now);
        self.waiting.get_or_insert(self.now);
        if let Test::Controller(controller) = &mut self.test {
            controller.left.look(self.now);
            controller.right.look(self.now);
        }
    }

    /// The window went behind another one: what is held will be released unheard.
    pub fn pause(&mut self) {
        self.waiting = None;
        match &mut self.test {
            Test::Mouse(mouse) => mouse.buttons.iter_mut().for_each(Switch::forget_held),
            Test::Keyboard(keyboard) => {
                keyboard.keys.values_mut().for_each(Switch::forget_held);
                keyboard.escape_since = None;
            }
            Test::Controller(controller) => {
                for stick in [&mut controller.left, &mut controller.right] {
                    (stick.pushed, stick.let_go) = (false, None);
                }
            }
        }
    }

    /// Nothing came from this device for a few seconds, from the start.
    pub fn silent(&self) -> bool {
        !self.heard && self.waiting.is_some_and(|since| self.now - since > 5000.0)
    }

    /// Another device of this kind answers in its place.
    pub fn other(&self) -> bool {
        self.other && !self.heard
    }

    /// Esc is held to leave.
    pub fn leaves(&self) -> bool {
        matches!(&self.test, Test::Keyboard(keyboard) if keyboard.escape_held(self.now) >= 1500.0)
    }
}

/// The keys of a drawing that count, and what became of them.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub seen: usize,
    pub total: usize,
    pub missing: Vec<u8>,
    /// Those that write twice, and those that did once, to press again.
    pub doubled: Vec<u8>,
    pub odd: Vec<u8>,
}

pub fn tally(keyboard: &KeyboardCheck, keys: impl IntoIterator<Item = u8>) -> Tally {
    let keys: BTreeSet<u8> = keys.into_iter().map(one_number).collect();
    let of = |tone| {
        keys.iter()
            .copied()
            .filter(move |&key| keyboard.doubled(key) == tone)
            .collect::<Vec<u8>>()
    };
    let missing: Vec<u8> = keys.iter().copied().filter(|&key| !keyboard.seen(key)).collect();
    Tally {
        seen: keys.len() - missing.len(),
        total: keys.len(),
        missing,
        doubled: of(Tone::Doubt),
        odd: of(Tone::Going),
    }
}

/// Where the sticks of a Sony controller are in the long reports of its Bluetooth link, which
/// its own description does not explain to Windows.
pub fn sony_sticks(product: u16, report: &[u8]) -> Option<(Point, Point)> {
    let first = match (product, report.first()?) {
        (0x0CE6 | 0x0DF2, 0x31) => 2,
        (0x05C4 | 0x09CC, 0x11..=0x19) => 3,
        _ => return None,
    };
    let sticks = report.get(first..first + 4)?;
    let part = |byte: u8| (f32::from(byte) - 127.5) / 127.5;
    let at = |x, y| (part(x), -part(y));
    Some((at(sticks[0], sticks[1]), at(sticks[2], sticks[3])))
}

/// Where a value is between the least and the most its device gives, from -1 to 1.
pub fn centred(value: i64, least: i64, most: i64) -> f32 {
    if most <= least {
        return 0.0;
    }
    let part = (value - least) as f64 / (most - least) as f64;
    ((part * 2.0 - 1.0) as f32).clamp(-1.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mouse() -> Session {
        Session::new(Test::Mouse(Box::default()))
    }

    fn report(session: &mut Session, at: f64, down: u8, up: u8) {
        session.hear(&Heard {
            at,
            posted: at,
            ours: true,
            what: What::Mouse {
                moved: down == 0 && up == 0,
                down,
                up,
            },
        });
    }

    /// Presses of the left button: `(press, release)` in milliseconds.
    fn clicks(session: &mut Session, presses: impl IntoIterator<Item = (f64, f64)>) {
        for (down, up) in presses {
            report(session, down, 1, 0);
            report(session, up, 0, 1);
        }
    }

    fn left(session: &Session) -> ButtonSaid {
        let Test::Mouse(mouse) = &session.test else { panic!() };
        mouse.button(0)
    }

    #[test]
    fn fast_double_clicks_are_no_fault() {
        let mut session = mouse();
        // Double-clicks as fast as a finger can: 45 ms between a release and the next press.
        let pairs = (0..15).flat_map(|n| {
            let start = f64::from(n) * 600.0;
            [(start, start + 40.0), (start + 85.0, start + 125.0)]
        });
        clicks(&mut session, pairs);
        let said = left(&session);
        assert_eq!((said.tone, said.clicks, said.doubles), (Tone::Good, 30, 0));
    }

    #[test]
    fn a_worn_switch_clicks_twice() {
        let mut session = mouse();
        for n in 0..10 {
            let start = f64::from(n) * 400.0;
            clicks(&mut session, [(start, start + 90.0)]);
            if n == 3 {
                assert_eq!(left(&session).tone, Tone::Going);
            }
            // One click in five bounces, as it is released.
            if n % 5 == 4 {
                clicks(&mut session, [(start + 98.0, start + 104.0)]);
            }
            if n == 5 {
                assert_eq!(left(&session).tone, Tone::Doubt);
            }
        }
        let said = left(&session);
        assert_eq!((said.tone, said.clicks, said.doubles), (Tone::Bad, 10, 2));
        assert_eq!(said.trail.iter().filter(|twice| **twice).count(), 2);
    }

    #[test]
    fn two_fingers_on_a_button_are_no_fault() {
        let mut session = mouse();
        // Each finger presses as the other one leaves.
        clicks(
            &mut session,
            (0..40).map(|n| (f64::from(n) * 60.0, f64::from(n) * 60.0 + 48.0)),
        );
        let said = left(&session);
        assert!(said.frantic);
        assert_eq!((said.tone, said.doubles), (Tone::Going, 0));
    }

    #[test]
    fn clicks_read_late_are_no_fault() {
        let mut session = mouse();
        for n in 0..30 {
            let (read, posted) = (f64::from(n) * 500.0, f64::from(n) * 500.0);
            for (late, came, down) in [
                (0.0, 0.0, true),
                (1.0, 60.0, false),
                (2.0, 130.0, true),
                (3.0, 190.0, false),
            ] {
                session.hear(&Heard {
                    at: read + late,
                    posted: posted + came,
                    ours: true,
                    what: What::Mouse {
                        moved: false,
                        down: u8::from(down),
                        up: u8::from(!down),
                    },
                });
            }
        }
        assert_eq!(left(&session).doubles, 0);
    }

    #[test]
    fn the_pace_of_a_mouse_is_the_one_it_is_sold_with() {
        let mut session = mouse();
        let Test::Mouse(mouse) = &mut session.test else {
            panic!()
        };
        mouse.set = Some(1000);
        // A slow hand, then a fast one.
        for n in 0..800 {
            report(&mut session, f64::from(n) * 2.2, 0, 0);
        }
        let said = |session: &Session| {
            let Test::Mouse(mouse) = &session.test else { panic!() };
            (mouse.rate(), mouse.rate_tone())
        };
        assert_eq!(said(&session), (500, Tone::Going));
        for n in 0..1500 {
            report(&mut session, 5000.0 + f64::from(n) * 1.02, 0, 0);
        }
        assert_eq!(said(&session), (1000, Tone::Good));
        let Test::Mouse(mouse) = &session.test else { panic!() };
        assert!(mouse.pace().iter().all(|level| (0.0..=1.05).contains(level)));
        assert!(mouse.pace().len() <= PACE_BARS);
    }

    fn key(session: &mut Session, at: f64, scan: u16, prefix: Prefix, down: bool) {
        session.hear(&Heard {
            at,
            posted: at,
            ours: true,
            what: What::Key {
                key: RawKey {
                    keyboard: 1,
                    scan,
                    prefix,
                },
                down,
            },
        });
    }

    #[test]
    fn keys_answer_one_by_one() {
        let mut session = Session::new(Test::Keyboard(KeyboardCheck::default()));
        // Q (A in French), and the arrow up; Windows repeats the first.
        for at in [0.0, 30.0, 60.0] {
            key(&mut session, at, 0x10, Prefix::None, true);
        }
        key(&mut session, 90.0, 0x10, Prefix::None, false);
        key(&mut session, 200.0, 0x48, Prefix::E0, true);
        // Pause is not Num Lock.
        key(&mut session, 300.0, 0x1D, Prefix::E1, true);
        key(&mut session, 300.5, 0x45, Prefix::None, true);
        let Test::Keyboard(keyboard) = &session.test else {
            panic!()
        };
        assert!(keyboard.pressed(0x52) && !keyboard.pressed(0x14));
        let keys = [0x14, 0x52, 0x48, 0x53, 0x32, 0x31];
        let said = tally(keyboard, keys);
        assert_eq!((said.seen, said.total), (3, 5));
        assert_eq!(said.missing, [0x31, 0x53]);
        assert!(said.doubled.is_empty() && said.odd.is_empty());
        assert!(!session.leaves());
    }

    #[test]
    fn a_key_that_writes_twice_is_pressed_again_first() {
        let mut session = Session::new(Test::Keyboard(KeyboardCheck::default()));
        let mut press = |at: f64, bounces: bool| {
            key(&mut session, at, 0x10, Prefix::None, true);
            key(&mut session, at + 70.0, 0x10, Prefix::None, false);
            if bounces {
                key(&mut session, at + 78.0, 0x10, Prefix::None, true);
                key(&mut session, at + 84.0, 0x10, Prefix::None, false);
            }
            let Test::Keyboard(keyboard) = &session.test else {
                panic!()
            };
            keyboard.doubled(0x14)
        };
        assert_eq!(press(0.0, true), Tone::Going);
        assert_eq!(press(500.0, false), Tone::Going);
        assert_eq!(press(1000.0, true), Tone::Doubt);
    }

    #[test]
    fn escape_held_leaves() {
        let mut session = Session::new(Test::Keyboard(KeyboardCheck::default()));
        key(&mut session, 0.0, 0x01, Prefix::None, true);
        session.at(1000.0);
        assert!(!session.leaves());
        session.at(1600.0);
        assert!(session.leaves());
        key(&mut session, 1700.0, 0x01, Prefix::None, false);
        assert!(!session.leaves());
    }

    /// Pushes to the right, then lets go: the stick settles there.
    fn let_go(session: &mut Session, start: f64, rest: Point) {
        for (at, left) in [
            (0.0, (0.5, 0.0)),
            (30.0, (1.0, 0.0)),
            (200.0, (0.6, 0.0)),
            (220.0, rest),
        ] {
            session.hear(&Heard {
                at: start + at,
                posted: start + at,
                ours: true,
                what: What::Sticks {
                    left,
                    right: Some((0.0, 0.0)),
                },
            });
        }
        // Silent while nothing moves.
        session.at(start + 400.0);
        session.at(start + 560.0);
    }

    #[test]
    fn a_stick_is_judged_on_where_it_settles() {
        for (rest, tone, off) in [
            ((0.02, 0.01), Tone::Good, 2),
            ((0.1, 0.0), Tone::Doubt, 10),
            ((0.2, -0.1), Tone::Bad, 22),
        ] {
            let mut session = Session::new(Test::Controller(ControllerCheck::default()));
            for n in 0..3 {
                let Test::Controller(controller) = &session.test else {
                    panic!()
                };
                assert_ne!(controller.left.tone(), tone, "after {n}");
                let_go(&mut session, f64::from(n) * 1000.0, rest);
            }
            let Test::Controller(controller) = &session.test else {
                panic!()
            };
            assert_eq!((controller.left.tone(), controller.left.off()), (tone, off));
            assert!(controller.right.rests.is_empty() && controller.right.present);
        }
    }

    #[test]
    fn a_stick_still_held_is_not_at_rest() {
        let mut session = Session::new(Test::Controller(ControllerCheck::default()));
        let_go(&mut session, 0.0, (0.5, 0.0));
        session.at(9000.0);
        let Test::Controller(controller) = &session.test else {
            panic!()
        };
        assert!(controller.left.rests.is_empty() && controller.left.pushed);
    }

    #[test]
    fn a_silent_device_is_told_from_another_one() {
        let mut session = mouse();
        session.at(100.0);
        session.at(4000.0);
        assert!(!session.silent());
        session.hear(&Heard {
            at: 4500.0,
            posted: 4500.0,
            ours: false,
            what: What::Mouse {
                moved: false,
                down: 1,
                up: 0,
            },
        });
        session.at(5200.0);
        assert!(session.silent() && session.other());
        report(&mut session, 5300.0, 1, 0);
        assert!(!session.silent() && !session.other());
        // Behind another window, nothing is waited for.
        let mut session = mouse();
        session.at(0.0);
        session.pause();
        session.at(9000.0);
        assert!(!session.silent());
    }

    #[test]
    fn sticks_are_read_from_their_numbers() {
        let mut report = [0_u8; 78];
        report[0] = 0x31;
        report[2..6].copy_from_slice(&[255, 0, 0, 255]);
        assert_eq!(sony_sticks(0x0CE6, &report), Some(((1.0, 1.0), (-1.0, -1.0))));
        assert_eq!(sony_sticks(0x09CC, &report), None);
        assert_eq!(centred(0, 0, 65535), -1.0);
        assert_eq!(centred(65535, 0, 65535), 1.0);
        assert!(centred(32768, 0, 65535).abs() < 0.001);
        assert_eq!(centred(5, 3, 3), 0.0);
    }

    fn resting(rests: &[(f32, f32)]) -> StickCheck {
        StickCheck {
            present: true,
            rests: rests.to_vec(),
            ..StickCheck::default()
        }
    }

    #[test]
    fn a_stick_that_drifts_is_given_the_zone_it_needs() {
        let drifts = resting(&[(-0.17, 0.12), (-0.18, 0.12), (-0.17, 0.12)]);
        assert_eq!(drifts.zone(0), Some(Zone::Ignore(25)));
        // The controller hides 10 % already: the stick is really further.
        assert_eq!(drifts.zone(10), Some(Zone::Ignore(33)));
        // Once with a finger still on it.
        let touched = resting(&[(0.2, 0.0), (0.2, 0.0), (0.45, 0.0)]);
        assert_eq!(touched.zone(0), Some(Zone::Ignore(31)));
        assert_eq!(resting(&[(0.5, 0.0); 3]).zone(0), Some(Zone::WornOut));
        assert_eq!(resting(&[(0.05, 0.0); 3]).zone(0), None);
        assert_eq!(resting(&[(0.1, 0.0); 3]).zone(0), None);
        assert_eq!(resting(&[(0.3, 0.0); 2]).zone(0), None);
    }
}
