//! How fast fans and pumps turn for a temperature: what the user chooses, and the speed that
//! comes out of it. No I/O.
//!
//! Safety comes first: a speed never goes below what the fan needs to keep turning, a missing
//! temperature gives [`UNKNOWN`], and past a limit everything turns at full speed.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The speed, in percent, when the temperature to follow is not known.
pub const UNKNOWN: u8 = 60;
/// What a fan the user calls a pump is never asked to go below.
pub const PUMP_LEAST: u8 = 60;
/// A liquid this warm, in °C: full speed.
pub const LIQUID_LIMIT: f32 = 57.0;
/// The same for a processor, and a graphics card.
pub const PROCESSOR_LIMIT: f32 = 95.0;
pub const GRAPHICS_LIMIT: f32 = 88.0;
/// Points a curve may have.
pub const POINTS: usize = 8;

/// The temperature a fan follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "kebab-case")]
pub enum Source {
    Processor,
    Graphics,
    /// The hotter of the two.
    Hottest,
    /// The liquid of the fan's own cooler.
    Liquid,
    /// A probe plugged in the fan's own hub.
    Probe {
        number: u8,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case")]
pub enum Mode {
    /// What it does without Rigsapp.
    #[default]
    Own,
    Quiet,
    Balanced,
    Fast,
    Fixed {
        speed: u8,
    },
    /// `(°C, percent)`, warmest last.
    Curve {
        points: Vec<(u8, u8)>,
    },
}

/// What the user chose for a fan or a pump.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    #[serde(flatten)]
    pub mode: Mode,
    /// `None`: the best one there is ([`Heat::usual`]).
    pub source: Option<Source>,
    /// The user's name for it.
    pub name: Option<String>,
    /// A pump is plugged there: the motherboard cannot tell.
    pub pump: bool,
}

/// The user's choices, by [`Unit::key`] then [`Channel::id`].
pub type Choices = BTreeMap<String, BTreeMap<String, Choice>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Place {
    /// A cooler or a hub on USB.
    Usb,
    Motherboard,
    Graphics,
}

/// What cools once Rigsapp no longer runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Left {
    /// The cooler follows its liquid by itself, whatever happens.
    FollowsLiquid,
    /// Its own behaviour comes back, even when Rigsapp is killed.
    ItsOwn,
    /// The same when Rigsapp quits; killed, it leaves the last speed.
    ItsOwnUnlessKilled,
    /// 60 %; killed, the last speed.
    Steady,
}

/// A fan or a pump.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: String,
    pub pump: bool,
    /// What its device calls it.
    pub name: Option<String>,
    /// From 1, among those of its kind on its device.
    pub number: u8,
    pub rpm: Option<u16>,
    /// In percent.
    pub speed: Option<u8>,
    pub least: u8,
    pub settable: bool,
    /// It stopped turning at the speed it was asked for, and does what it did before.
    pub stalled: bool,
    /// Its speed in rpm stays the same whatever it is asked ([`Reaction`]).
    #[serde(default)]
    pub unmoved: bool,
}

/// Something fans are plugged in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Unit {
    /// The same as long as it stays on the same socket.
    pub key: String,
    pub name: String,
    pub place: Place,
    pub left: Left,
    /// It can follow the temperature of its own liquid without Rigsapp.
    pub follows_liquid: bool,
    /// Its own lights stop while its fans are driven.
    pub loses_lights: bool,
    pub liquid_c: Option<f32>,
    /// Number and °C.
    pub probes: Vec<(u8, f32)>,
    pub channels: Vec<Channel>,
    /// The maker's program that drives it now: Rigsapp stays away.
    pub vendor_app: Option<String>,
    /// Why it could not be read or set, in English.
    pub problem: Option<String>,
}

/// The temperatures a fan can follow.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Heat<'a> {
    pub processor: Option<f32>,
    pub graphics: Option<f32>,
    /// Of the fan's own device.
    pub liquid: Option<f32>,
    pub probes: &'a [(u8, f32)],
}

impl Heat<'_> {
    pub fn of(&self, source: Source) -> Option<f32> {
        match source {
            Source::Processor => self.processor,
            Source::Graphics => self.graphics,
            // The one that is missing may be the hotter.
            Source::Hottest => Some(self.processor?.max(self.graphics.unwrap_or(0.0))),
            Source::Liquid => self.liquid,
            Source::Probe { number } => self.probes.iter().find(|(n, _)| *n == number).map(|(_, c)| *c),
        }
    }

    /// What a fan of `place` follows when the user did not say.
    pub fn usual(&self, place: Place) -> Source {
        match place {
            Place::Graphics => Source::Graphics,
            Place::Usb if self.liquid.is_some() => Source::Liquid,
            Place::Usb | Place::Motherboard => Source::Hottest,
        }
    }

    /// Whatever the fan follows, something is too hot.
    fn too_hot(&self) -> bool {
        self.liquid.is_some_and(|c| c >= LIQUID_LIMIT)
            || self.processor.is_some_and(|c| c >= PROCESSOR_LIMIT)
            || self.graphics.is_some_and(|c| c >= GRAPHICS_LIMIT)
    }
}

const LIQUID_QUIET: &[(u8, u8)] = &[(28, 25), (36, 40), (45, 70), (55, 100)];
const LIQUID_BALANCED: &[(u8, u8)] = &[(28, 30), (34, 50), (42, 75), (52, 100)];
const LIQUID_FAST: &[(u8, u8)] = &[(26, 45), (32, 65), (38, 85), (46, 100)];
const QUIET: &[(u8, u8)] = &[(45, 25), (60, 35), (75, 60), (88, 100)];
const BALANCED: &[(u8, u8)] = &[(40, 30), (55, 45), (70, 70), (85, 100)];
const FAST: &[(u8, u8)] = &[(35, 45), (50, 60), (65, 85), (78, 100)];
const PUMP_LIQUID_QUIET: &[(u8, u8)] = &[(30, 60), (40, 75), (50, 100)];
const PUMP_LIQUID_BALANCED: &[(u8, u8)] = &[(30, 75), (40, 85), (48, 100)];
const PUMP_QUIET: &[(u8, u8)] = &[(45, 60), (70, 75), (85, 100)];
const PUMP_BALANCED: &[(u8, u8)] = &[(45, 75), (65, 85), (80, 100)];
const FULL: &[(u8, u8)] = &[(0, 100)];

/// The curve behind a mode; `None` for [`Mode::Own`] and [`Mode::Fixed`].
pub fn curve(mode: &Mode, source: Source, pump: bool) -> Option<Vec<(u8, u8)>> {
    let liquid = matches!(source, Source::Liquid | Source::Probe { .. });
    let points = match (mode, pump, liquid) {
        (Mode::Curve { points }, ..) => return Some(points.clone()),
        (Mode::Quiet, false, true) => LIQUID_QUIET,
        (Mode::Quiet, false, false) => QUIET,
        (Mode::Quiet, true, true) => PUMP_LIQUID_QUIET,
        (Mode::Quiet, true, false) => PUMP_QUIET,
        (Mode::Balanced, false, true) => LIQUID_BALANCED,
        (Mode::Balanced, false, false) => BALANCED,
        (Mode::Balanced, true, true) => PUMP_LIQUID_BALANCED,
        (Mode::Balanced, true, false) => PUMP_BALANCED,
        (Mode::Fast, false, true) => LIQUID_FAST,
        (Mode::Fast, false, false) => FAST,
        (Mode::Fast, true, _) => FULL,
        (Mode::Own | Mode::Fixed { .. }, ..) => return None,
    };
    Some(points.to_vec())
}

/// Between two points, a straight line.
pub fn at(points: &[(u8, u8)], celsius: f32) -> u8 {
    let Some(next) = points.iter().position(|&(t, _)| f32::from(t) > celsius) else {
        return points.last().map_or(UNKNOWN, |last| last.1);
    };
    if next == 0 {
        return points[0].1;
    }
    let ((t0, s0), (t1, s1)) = (points[next - 1], points[next]);
    let part = (celsius - f32::from(t0)) / (f32::from(t1) - f32::from(t0));
    (f32::from(s0) + part * (f32::from(s1) - f32::from(s0))).round() as u8
}

/// Whether a curve the user drew can be used: warmer never means slower.
pub fn valid_curve(points: &[(u8, u8)]) -> bool {
    (2..=POINTS).contains(&points.len())
        && points.windows(2).all(|two| two[0].0 < two[1].0 && two[0].1 <= two[1].1)
        && points
            .iter()
            .all(|&(celsius, speed)| (10..=100).contains(&celsius) && speed <= 100)
}

impl Channel {
    pub fn least_for(&self, choice: &Choice) -> u8 {
        self.least.max(if choice.pump { PUMP_LEAST } else { 0 }).min(100)
    }
}

/// What to ask a fan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    Own,
    /// In percent.
    Speed(u8),
    /// For a cooler that follows its liquid by itself.
    Liquid(Vec<(u8, u8)>),
}

/// The temperature a fan reacts to: up at once when it matters, down slowly, so that a short
/// peak neither roars nor makes the fan go up and down.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Follower {
    held: Option<f32>,
    speed: Option<u8>,
}

impl Follower {
    /// Per look, every 2 s or so.
    const DOWN: f32 = 0.5;
    const UP: f32 = 5.0;
    /// From there, up at once.
    const WARM: f32 = 80.0;

    pub fn order(&mut self, unit: &Unit, channel: &Channel, choice: &Choice, heat: &Heat) -> Order {
        let source = choice.source.unwrap_or_else(|| heat.usual(unit.place));
        let least = channel.least_for(choice);
        if choice.mode == Mode::Own {
            *self = Self::default();
            return Order::Own;
        }
        let points = curve(&choice.mode, source, channel.pump || choice.pump);
        // The cooler does it itself, and would go on without Rigsapp.
        if unit.follows_liquid
            && source == Source::Liquid
            && let Some(points) = points
        {
            return Order::Liquid(points.into_iter().map(|(c, speed)| (c, speed.max(least))).collect());
        }
        let wanted = match (&choice.mode, points) {
            (Mode::Fixed { speed }, _) => *speed,
            (_, Some(points)) => match heat.of(source) {
                Some(celsius) => {
                    let held = self.held.map_or(celsius, |held| match celsius - held {
                        more if more > 0.0 && celsius < Self::WARM => held + more.min(Self::UP),
                        more if more >= 0.0 => celsius,
                        less => held + less.max(-Self::DOWN),
                    });
                    self.held = Some(held);
                    at(&points, held)
                }
                None => {
                    self.held = None;
                    UNKNOWN
                }
            },
            _ => UNKNOWN,
        };
        let wanted = if heat.too_hot() { 100 } else { wanted.clamp(least, 100) };
        // One percent more or less is not worth a message.
        let speed = match self.speed {
            Some(speed) if speed.abs_diff(wanted) < 2 && !matches!(choice.mode, Mode::Fixed { .. }) && wanted < 100 => {
                speed.max(least)
            }
            _ => wanted,
        };
        self.speed = Some(speed);
        Order::Speed(speed)
    }
}

/// Whether a fan's rpm follows the speed it is asked: a pump, or a fan its socket does not
/// control, turns the same at any speed.
#[derive(Debug, Clone, Copy, Default)]
pub struct Reaction {
    speed: u8,
    /// Looks since the speed last changed.
    settled: u8,
    /// Speed and rpm, at the slowest and the fastest it was seen settled.
    ends: Option<[(u8, u16); 2]>,
}

impl Reaction {
    /// Looks, every 2 s or so, for a fan to reach its new speed.
    const SETTLED: u8 = 4;
    /// Percents apart before anything can be said.
    const APART: u8 = 20;

    pub fn see(&mut self, speed: u8, rpm: u16) {
        if speed.abs_diff(self.speed) > 1 {
            *self = Self {
                speed,
                settled: 0,
                ..*self
            };
        }
        self.settled = self.settled.saturating_add(1);
        if self.settled <= Self::SETTLED || rpm == 0 {
            return;
        }
        let now = (speed, rpm);
        let [slow, fast] = self.ends.unwrap_or([now, now]);
        self.ends = Some([
            if speed <= slow.0 { now } else { slow },
            if speed >= fast.0 { now } else { fast },
        ]);
    }

    /// Less than 4 % of its rpm between two speeds far apart.
    pub fn unmoved(&self) -> bool {
        self.ends.is_some_and(|[slow, fast]| {
            fast.0 - slow.0 >= Self::APART && u32::from(fast.1.abs_diff(slow.1)) * 25 < u32::from(fast.1)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fan_that_ignores_its_speed_is_told_from_the_others() {
        // As read on a Z370 motherboard.
        let after = |looks: &[(u8, u16)]| {
            let mut reaction = Reaction::default();
            for &(speed, rpm) in looks {
                for _ in 0..=Reaction::SETTLED {
                    reaction.see(speed, rpm);
                }
            }
            reaction.unmoved()
        };
        assert!(after(&[(62, 2300), (85, 2311)]));
        assert!(!after(&[(78, 2288), (85, 2311)]), "too close to tell");
        assert!(!after(&[(58, 895), (80, 1190)]));
        assert!(!after(&[(62, 2300), (85, 2311), (85, 2600)]), "it was only late");
        let mut hurried = Reaction::default();
        for speed in [40, 90] {
            hurried.see(speed, 1000);
        }
        assert!(!hurried.unmoved(), "it had no time to change");
    }

    fn channel(least: u8) -> Channel {
        Channel {
            id: "1".to_owned(),
            pump: false,
            name: None,
            number: 1,
            rpm: Some(900),
            speed: Some(40),
            least,
            settable: true,
            stalled: false,
            unmoved: false,
        }
    }

    fn unit(place: Place, follows_liquid: bool) -> Unit {
        Unit {
            key: "u".to_owned(),
            name: "Hub".to_owned(),
            place,
            left: Left::Steady,
            follows_liquid,
            loses_lights: false,
            liquid_c: None,
            probes: Vec::new(),
            channels: vec![channel(20)],
            vendor_app: None,
            problem: None,
        }
    }

    fn mode(mode: Mode) -> Choice {
        Choice {
            mode,
            ..Default::default()
        }
    }

    #[test]
    fn every_ready_made_curve_is_valid_and_ends_at_full_speed() {
        for of in [Mode::Quiet, Mode::Balanced, Mode::Fast] {
            for source in [Source::Liquid, Source::Processor] {
                for pump in [false, true] {
                    let points = curve(&of, source, pump).unwrap();
                    assert!(points == FULL || valid_curve(&points), "{points:?}");
                    assert_eq!(points.last().unwrap().1, 100);
                    assert!(!pump || points[0].1 >= PUMP_LEAST);
                }
            }
        }
        assert_eq!(at(&[(40, 30), (60, 50)], 50.0), 40);
        assert_eq!(
            (at(&[(40, 30), (60, 50)], 10.0), at(&[(40, 30), (60, 50)], 90.0)),
            (30, 50)
        );
        assert!(!valid_curve(&[(40, 60), (50, 50)]), "slower when warmer");
        assert!(!valid_curve(&[(40, 60)]));
    }

    #[test]
    fn a_fan_goes_up_fast_and_down_slowly() {
        let (unit, channel, choice) = (unit(Place::Motherboard, false), channel(20), mode(Mode::Balanced));
        let mut follower = Follower::default();
        let mut speed = |processor: f32| {
            let heat = Heat {
                processor: Some(processor),
                ..Default::default()
            };
            match follower.order(&unit, &channel, &choice, &heat) {
                Order::Speed(speed) => speed,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(speed(40.0), 30);
        assert!(speed(60.0) < 40, "5 degrees at a time");
        assert!(speed(84.0) > 95, "at once when it is hot");
        assert!(speed(45.0) > 95, "down slowly");
        assert_eq!(speed(96.0), 100);
    }

    #[test]
    fn nothing_is_left_without_cooling() {
        let (hub, fan) = (unit(Place::Usb, false), channel(20));
        let order = |choice: &Choice, heat: &Heat| Follower::default().order(&hub, &fan, choice, heat);
        assert_eq!(order(&mode(Mode::Quiet), &Heat::default()), Order::Speed(UNKNOWN));
        let graphics_only = Heat {
            graphics: Some(40.0),
            ..Default::default()
        };
        assert_eq!(order(&mode(Mode::Quiet), &graphics_only), Order::Speed(UNKNOWN));
        assert_eq!(order(&mode(Mode::Fixed { speed: 0 }), &graphics_only), Order::Speed(20));
        let pump = Choice {
            pump: true,
            ..mode(Mode::Fixed { speed: 0 })
        };
        assert_eq!(order(&pump, &graphics_only), Order::Speed(PUMP_LEAST));
        let boiling = Heat {
            liquid: Some(58.0),
            ..Default::default()
        };
        assert_eq!(order(&mode(Mode::Fixed { speed: 30 }), &boiling), Order::Speed(100));
        assert_eq!(order(&Choice::default(), &boiling), Order::Own);
    }

    #[test]
    fn a_cooler_follows_its_liquid_by_itself() {
        let cooler = unit(Place::Usb, true);
        let heat = Heat {
            liquid: Some(30.0),
            ..Default::default()
        };
        let choice = mode(Mode::Quiet);
        let order = Follower::default().order(&cooler, &channel(20), &choice, &heat);
        assert_eq!(order, Order::Liquid(LIQUID_QUIET.to_vec()));
    }

    #[test]
    fn choices_are_read_back() {
        let choice = Choice {
            source: Some(Source::Probe { number: 2 }),
            name: Some("Avant".to_owned()),
            ..mode(Mode::Curve {
                points: vec![(30, 40), (60, 100)],
            })
        };
        let text = serde_json::to_string(&choice).unwrap();
        assert_eq!(serde_json::from_str::<Choice>(&text).unwrap(), choice, "{text}");
        assert_eq!(
            serde_json::from_str::<Choice>("{\"mode\":\"own\"}").unwrap(),
            Choice::default()
        );
    }
}
