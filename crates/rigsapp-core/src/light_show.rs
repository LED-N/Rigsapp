//! The lighting effects of a keyboard whose colours Rigsapp shows itself: what the user chose
//! ([`Show`]), and the colour of each key at each moment ([`Stage`]).
//!
//! Four levels, from the bottom: a still colour per key; effects, each on its own keys; the
//! reaction to key presses; the lighting shown when nobody has used the PC for a while.
//!
//! An effect only knows where the keys are, in key units: it looks the same on any keyboard of
//! the device base. Everything here is arithmetic: no input or output, no clock, no thread.
//! The service plays it on the keyboard, the interface on its drawing.
//!
//! The same types go in the user's files and through the local channel.

pub mod alone;
pub mod clip;
pub mod presets;
mod scenery;
pub mod scenes;
pub mod senses;

use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::matches::{Painting, Role, Roles};

pub use clip::{Clip, Film};
pub use presets::{PRESETS, Preset, preset, usual};
pub use scenes::{Canvas, Painted, SCENES, SIMPLE, Scene, scene};

/// The most colours of one effect.
pub const MAX_STOPS: usize = 8;
/// How long one round of an effect takes, in milliseconds.
pub const PERIODS: std::ops::RangeInclusive<u32> = 500..=60_000;
/// How much of the keyboard's width holds every colour once, in percent; for stars and rain, how
/// many keys or columns shine; for the other scenery, how large what is drawn is.
pub const SIZES: std::ops::RangeInclusive<u16> = 5..=400;
/// How long the reaction to a press lasts, in milliseconds.
pub const REACTIONS: std::ops::RangeInclusive<u32> = 100..=5_000;
/// After how many seconds the PC counts as left alone: 5 s to 5 h.
pub const IDLE: std::ops::RangeInclusive<u32> = 5..=18_000;
/// The presses that animate at once; an older one gives way.
pub const MAX_PRESSES: usize = 16;

/// A colour, written "RRGGBB".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Colour(pub [u8; 3]);

impl Colour {
    pub const BLACK: Self = Self([0; 3]);

    /// 0xRRGGBB.
    pub(crate) const fn from_number(number: u32) -> Self {
        let [_, red, green, blue] = number.to_be_bytes();
        Self([red, green, blue])
    }

    /// From this colour (`share` 0) to `other` (1).
    pub fn toward(self, other: Self, share: f32) -> Self {
        let share = share.clamp(0.0, 1.0);
        Self(std::array::from_fn(|channel| {
            let (from, to) = (f32::from(self.0[channel]), f32::from(other.0[channel]));
            // A cast from `f32` to `u8` stops at 0 and 255 in Rust.
            (from + (to - from) * share).round() as u8
        }))
    }
}

impl fmt::Display for Colour {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [red, green, blue] = self.0;
        write!(f, "{red:02X}{green:02X}{blue:02X}")
    }
}

impl FromStr for Colour {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let digits = text.strip_prefix('#').unwrap_or(text);
        if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(format!("\"{text}\" is not a colour (RRGGBB)"));
        }
        let value = u32::from_str_radix(digits, 16).map_err(|error| error.to_string())?;
        Ok(Self::from_number(value))
    }
}

impl Serialize for Colour {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Colour {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// A colour at its place on an effect's scale, 0 to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stop {
    pub at: u8,
    pub colour: Colour,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Motion {
    /// Still: the colours across the keyboard (one colour: plain).
    Gradient,
    /// Every key together: up from black and down again, one colour after the other.
    Breathing,
    /// Every key together, from colour to colour.
    Fade,
    /// The colours travel across the keyboard.
    Wave,
    /// They leave the middle in circles.
    Circle,
    /// They turn around the middle.
    Spiral,
    /// Keys light up here and there, in one of the colours but the first, which is the
    /// background.
    Stars,
    /// Clouds of the colours drift slowly into one another.
    Smoke,
    /// Flames from the bottom row: the last colour is the hottest.
    Fire,
    /// Drops cross the first colour, each in one of the others, with a tail.
    Rain,
    /// Clouds of every colour but the last, which is the lightning.
    Storm,
    /// Bursts here and there on the first colour, each in one of the others.
    Fireworks,
    /// Each key is a bulb of one of the colours; they take turns shining.
    Bulbs,
    /// A bar goes to the end and back: the last colour, fading to the first behind it.
    Scanner,
    /// The sound the PC plays: a column per pitch, low ones on the left, as high as it is loud.
    Spectrum,
    /// What the PC's screen shows, each part of it on the keys below it. No colour of its own.
    Mirror,
    /// A photo, a GIF or a short video of the user's ([`Effect::film`]). No colour of its own.
    Clip,
}

impl Motion {
    /// Those chosen by their kind alone: a clip starts from a file.
    pub const ALL: [Self; 16] = [
        Self::Gradient,
        Self::Breathing,
        Self::Fade,
        Self::Wave,
        Self::Circle,
        Self::Spiral,
        Self::Stars,
        Self::Smoke,
        Self::Fire,
        Self::Rain,
        Self::Storm,
        Self::Fireworks,
        Self::Bulbs,
        Self::Scanner,
        Self::Spectrum,
        Self::Mirror,
    ];

    /// It has a direction in degrees (0: to the right, 90: down).
    pub fn has_angle(self) -> bool {
        matches!(
            self,
            Self::Gradient | Self::Wave | Self::Rain | Self::Scanner | Self::Spectrum
        )
    }

    /// It has two ways to go (`reverse`).
    pub fn has_way(self) -> bool {
        matches!(self, Self::Circle | Self::Spiral)
    }

    pub fn has_size(self) -> bool {
        !matches!(
            self,
            Self::Gradient | Self::Breathing | Self::Fade | Self::Bulbs | Self::Spectrum | Self::Mirror | Self::Clip
        )
    }

    /// It goes round at its own speed.
    pub fn has_period(self) -> bool {
        !matches!(self, Self::Gradient | Self::Spectrum | Self::Mirror)
    }

    /// Its colours are the user's.
    pub fn has_colours(self) -> bool {
        !matches!(self, Self::Mirror | Self::Clip)
    }

    pub fn moves(self) -> bool {
        self != Self::Gradient
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effect {
    pub motion: Motion,
    /// One to [`MAX_STOPS`], in the order of their places.
    pub stops: Vec<Stop>,
    pub period_ms: u32,
    pub angle: u16,
    pub size: u16,
    /// Towards the middle, or turning the other way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reverse: bool,
    /// What a clip plays; nothing for the other kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film: Option<Film>,
}

impl Effect {
    pub fn check(&self) -> Result<(), String> {
        match &self.film {
            Some(film) if self.motion == Motion::Clip => film.check()?,
            None if self.motion != Motion::Clip => {}
            _ => return Err("only a clip plays a file, and it needs one".to_owned()),
        }
        if self.stops.is_empty() || self.stops.len() > MAX_STOPS {
            return Err(format!("an effect has 1 to {MAX_STOPS} colours"));
        }
        if self.stops.iter().any(|stop| stop.at > 100) || !self.stops.is_sorted_by_key(|stop| stop.at) {
            return Err("the colours of an effect are in order, from 0 to 100".to_owned());
        }
        if !PERIODS.contains(&self.period_ms) || !SIZES.contains(&self.size) || self.angle >= 360 {
            return Err("the speed, size or direction of the effect is out of range".to_owned());
        }
        Ok(())
    }

    pub fn moves(&self) -> bool {
        self.motion.moves()
    }

    /// The moment that stands for it when it cannot move, in milliseconds: the middle of its
    /// first round (breathing starts in the dark); for a storm, its lightning.
    pub fn still_ms(&self) -> u64 {
        match self.motion {
            Motion::Storm => scenery::first_strike_ms(self.period_ms),
            _ => u64::from(self.period_ms) / 2,
        }
    }

    /// The colour at `place` of the scale: before the first colour and after the last, those.
    pub fn sample(&self, place: f32) -> Colour {
        let place = place.clamp(0.0, 1.0) * 100.0;
        let next = self.stops.iter().position(|stop| f32::from(stop.at) > place);
        match next {
            Some(0) => self.stops[0].colour,
            Some(next) => between(self.stops[next - 1], self.stops[next], place),
            None => self.stops.last().map_or(Colour::BLACK, |stop| stop.colour),
        }
    }

    /// The same on a scale whose end meets its start: the last colour goes to the first.
    fn sample_round(&self, place: f32) -> Colour {
        let (Some(&first), Some(&last)) = (self.stops.first(), self.stops.last()) else {
            return Colour::BLACK;
        };
        let place = place.rem_euclid(1.0) * 100.0;
        let gap = 100.0 - f32::from(last.at) + f32::from(first.at);
        if place >= f32::from(last.at) {
            return if gap > 0.0 {
                last.colour.toward(first.colour, (place - f32::from(last.at)) / gap)
            } else {
                last.colour
            };
        }
        if place < f32::from(first.at) {
            return last
                .colour
                .toward(first.colour, (place + 100.0 - f32::from(last.at)) / gap);
        }
        self.sample(place / 100.0)
    }
}

fn between(from: Stop, to: Stop, place: f32) -> Colour {
    let gap = f32::from(to.at) - f32::from(from.at);
    from.colour.toward(to.colour, (place - f32::from(from.at)) / gap)
}

/// An effect on some keys, by their ids in the device base.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub keys: Vec<String>,
    pub effect: Effect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Echo {
    /// The key lights up, then goes out.
    Fade,
    /// The key lights up, its neighbours a little.
    Glow,
    /// Along its row, both ways.
    Line,
    /// A ring around it.
    Ripple,
}

/// What the keyboard does when a key is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reaction {
    pub echo: Echo,
    pub colour: Colour,
    pub lasts_ms: u32,
}

impl Reaction {
    pub fn check(&self) -> Result<(), String> {
        if REACTIONS.contains(&self.lasts_ms) {
            Ok(())
        } else {
            Err("a reaction lasts 0.1 to 5 seconds".to_owned())
        }
    }
}

/// The lighting shown when nobody has used the PC for a while.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Idle {
    pub after_s: u32,
    /// Absent: every key off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<Effect>,
}

/// Everything over the still colours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Show {
    /// No key is in two of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reaction: Option<Reaction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<Idle>,
}

impl Show {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// These keys do `effect` from now on (`None`: they keep their still colour).
    pub fn set_effect(&mut self, keys: &[String], effect: Option<Effect>) {
        for layer in &mut self.layers {
            layer.keys.retain(|key| !keys.contains(key));
        }
        self.layers.retain(|layer| !layer.keys.is_empty());
        let Some(effect) = effect else { return };
        // Keys doing just that already: one group, not two.
        match self.layers.iter_mut().find(|layer| layer.effect == effect) {
            Some(layer) => layer.keys.extend_from_slice(keys),
            None if keys.is_empty() => {}
            None => self.layers.push(Layer {
                keys: keys.to_vec(),
                effect,
            }),
        }
    }

    /// Without what plays a file kept on this PC: what may leave it. An absence lit by one turns
    /// the lights off.
    pub fn without_clips(&self) -> Self {
        let mut show = self.clone();
        show.layers.retain(|layer| layer.effect.motion != Motion::Clip);
        if let Some(idle) = &mut show.idle {
            idle.effect.take_if(|effect| effect.motion == Motion::Clip);
        }
        show
    }

    /// The effect of `key`, if it has one.
    pub fn effect_of(&self, key: &str) -> Option<&Effect> {
        self.layers
            .iter()
            .find(|layer| layer.keys.iter().any(|known| known == key))
            .map(|layer| &layer.effect)
    }

    /// `exists` says whether the keyboard has a key of this id.
    pub fn check(&self, exists: impl Fn(&str) -> bool) -> Result<(), String> {
        let mut seen = std::collections::BTreeSet::new();
        for layer in &self.layers {
            layer.effect.check()?;
            if layer.keys.is_empty() {
                return Err("an effect needs keys".to_owned());
            }
            for key in &layer.keys {
                if !exists(key) {
                    return Err(format!("this keyboard has no key \"{key}\""));
                }
                if !seen.insert(key) {
                    return Err(format!("key \"{key}\" has two effects"));
                }
            }
        }
        if let Some(reaction) = &self.reaction {
            reaction.check()?;
        }
        if let Some(idle) = &self.idle {
            if !IDLE.contains(&idle.after_s) {
                return Err("the idle lighting comes after 5 seconds to 5 hours".to_owned());
            }
            if let Some(effect) = &idle.effect {
                effect.check()?;
            }
        }
        Ok(())
    }
}

/// A whole lighting: what a game's setup holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Light {
    /// 0 (off) to 3 (full).
    pub brightness: u8,
    /// The still colour of each key, by its id; a key left out is off.
    #[serde(default)]
    pub keys: BTreeMap<String, Colour>,
    #[serde(default, skip_serializing_if = "Show::is_empty")]
    pub show: Show,
}

/// Brightness goes from 0 to this.
pub const MAX_BRIGHTNESS: u8 = 3;

impl Light {
    pub fn check(&self, exists: impl Fn(&str) -> bool) -> Result<(), String> {
        if self.brightness > MAX_BRIGHTNESS {
            return Err(format!("the brightness goes from 0 to {MAX_BRIGHTNESS}"));
        }
        if let Some(key) = self.keys.keys().find(|key| !exists(key)) {
            return Err(format!("this keyboard has no key \"{key}\""));
        }
        self.show.check(exists)
    }

    /// These keys in this still colour: an effect they had is over.
    pub fn set_colour(&mut self, keys: &[String], colour: Colour) {
        self.show.set_effect(keys, None);
        for key in keys {
            self.keys.insert(key.clone(), colour);
        }
    }
}

/// The middle of a key, in key units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

/// A key pressed: its place in the list the [`Stage`] was made with, and how long ago.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Press {
    pub key: usize,
    pub age: Duration,
}

/// How loud each pitch is, low to high, 0 to 1: what [`Motion::Spectrum`] shows.
pub const BANDS: usize = 16;
pub type Sound = [f32; BANDS];

/// What the PC's screen shows, as [`Motion::Mirror`] needs it: this many colours across and
/// down, row by row from the top left.
pub const MIRROR_COLUMNS: usize = 24;
pub const MIRROR_ROWS: usize = 8;

/// What a frame is made from.
#[derive(Debug, Clone, Copy, Default)]
pub struct Moment<'a> {
    /// Since the show began.
    pub time: Duration,
    pub presses: &'a [Press],
    /// The PC is left alone.
    pub idle: bool,
    pub sound: Sound,
    /// [`MIRROR_COLUMNS`] by [`MIRROR_ROWS`] colours; absent: not looked at, or not readable.
    pub mirrored: Option<&'a [Colour]>,
    /// The match to show over all the rest.
    pub game: Option<Painting<'a>>,
}

/// A [`Show`] ready to be played on a keyboard: which effect each key does, and where it is.
#[derive(Debug, Clone)]
pub struct Stage {
    show: Show,
    points: Vec<Point>,
    still: Vec<Colour>,
    /// The layer of each key.
    layer: Vec<Option<usize>>,
    /// What each key shows of a match, by game.
    role: Vec<Roles>,
    middle: Point,
    width: f32,
    height: f32,
    clips: BTreeMap<String, Arc<Clip>>,
}

impl Stage {
    /// `keys`: the id, middle and still colour of every key, in the order of the frames.
    pub fn new<'a>(keys: impl IntoIterator<Item = (&'a str, Point, Colour)>, show: &Show) -> Self {
        let mut points = Vec::new();
        let mut still = Vec::new();
        let mut layer = Vec::new();
        let mut role = Vec::new();
        for (id, point, colour) in keys {
            points.push(point);
            still.push(colour);
            role.push(Role::all(id));
            layer.push(
                show.layers
                    .iter()
                    .position(|layer| layer.keys.iter().any(|key| key == id)),
            );
        }
        let edges = |of: fn(&Point) -> f32| {
            points
                .iter()
                .map(of)
                .fold(None, |edges: Option<(f32, f32)>, value| {
                    Some(edges.map_or((value, value), |(low, high)| (low.min(value), high.max(value))))
                })
                .unwrap_or_default()
        };
        let ((left, right), (top, bottom)) = (edges(|point| point.x), edges(|point| point.y));
        let middle = Point {
            x: (left + right) / 2.0,
            y: (top + bottom) / 2.0,
        };
        Self {
            show: show.clone(),
            width: (right - left).max(1.0),
            height: bottom - top,
            points,
            still,
            layer,
            role,
            middle,
            clips: BTreeMap::new(),
        }
    }

    /// With the clips its effects play, given by `load`. The keys of one that is missing keep
    /// their still colour.
    pub fn with_clips(mut self, mut load: impl FnMut(&str) -> Option<Arc<Clip>>) -> Self {
        let idle = self.show.idle.iter().filter_map(|idle| idle.effect.as_ref());
        for effect in self.show.layers.iter().map(|layer| &layer.effect).chain(idle) {
            if let Some(film) = &effect.film
                && !self.clips.contains_key(&film.id)
                && let Some(clip) = load(&film.id)
            {
                self.clips.insert(film.id.clone(), clip);
            }
        }
        self
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    pub fn show(&self) -> &Show {
        &self.show
    }

    /// The picture changes by itself: frames must follow one another. (Presses aside.)
    pub fn moves(&self, idle: bool) -> bool {
        match (&self.show.idle, idle) {
            (Some(rest), true) => rest.effect.as_ref().is_some_and(|effect| self.effect_moves(effect)),
            _ => self.show.layers.iter().any(|layer| self.effect_moves(&layer.effect)),
        }
    }

    /// A photo does not, nor the still colours of a clip that is gone.
    fn effect_moves(&self, effect: &Effect) -> bool {
        match &effect.film {
            Some(film) => self.clips.get(&film.id).is_some_and(|clip| !clip.is_still()),
            None => effect.moves(),
        }
    }

    /// Frames follow the sound the PC plays.
    pub fn hears(&self, idle: bool) -> bool {
        self.plays(Motion::Spectrum, idle)
    }

    /// Frames follow what the PC's screen shows.
    pub fn sees(&self, idle: bool) -> bool {
        self.plays(Motion::Mirror, idle)
    }

    /// Something moves by itself, whatever the PC plays or shows.
    pub fn flows(&self, idle: bool) -> bool {
        let flows = |effect: &Effect| effect.motion.has_period() && self.effect_moves(effect);
        match (&self.show.idle, idle) {
            (Some(rest), true) => rest.effect.as_ref().is_some_and(flows),
            _ => self.show.layers.iter().any(|layer| flows(&layer.effect)),
        }
    }

    fn plays(&self, motion: Motion, idle: bool) -> bool {
        match (&self.show.idle, idle) {
            (Some(rest), true) => rest.effect.as_ref().is_some_and(|effect| effect.motion == motion),
            _ => self.show.layers.iter().any(|layer| layer.effect.motion == motion),
        }
    }

    /// The colour of every key.
    pub fn frame(&self, moment: &Moment<'_>) -> Vec<Colour> {
        let mut colours = self.below(moment);
        if let Some(game) = moment.game {
            for (colour, roles) in colours.iter_mut().zip(&self.role) {
                *colour = game.over(*colour, roles[game.game() as usize]);
            }
        }
        colours
    }

    /// The user's own lighting.
    fn below(&self, moment: &Moment<'_>) -> Vec<Colour> {
        // Somebody watching their match, or waiting to come back, has not left.
        let idle = moment.idle && moment.game.is_none();
        if idle && let Some(rest) = &self.show.idle {
            return match &rest.effect {
                Some(effect) => (0..self.points.len())
                    .map(|key| self.effect_at(effect, key, moment))
                    .collect(),
                None => vec![Colour::BLACK; self.points.len()],
            };
        }
        (0..self.points.len())
            .map(|key| {
                let below = match self.layer[key] {
                    Some(layer) => self.effect_at(&self.show.layers[layer].effect, key, moment),
                    None => self.still[key],
                };
                match &self.show.reaction {
                    Some(reaction) => below.toward(reaction.colour, self.echo_at(*reaction, key, moment.presses)),
                    None => below,
                }
            })
            .collect()
    }

    fn effect_at(&self, effect: &Effect, key: usize, moment: &Moment<'_>) -> Colour {
        self.effect_on(effect, key, self.points[key], moment)
    }

    /// `key` also tells the lights apart that shine each at its own time.
    fn effect_on(&self, effect: &Effect, key: usize, point: Point, moment: &Moment<'_>) -> Colour {
        let (x, y) = (point.x - self.middle.x, point.y - self.middle.y);
        // Rounds since the start. In double precision: after days, a single one would stutter.
        let turns = moment.time.as_secs_f64() / (f64::from(effect.period_ms) / 1000.0);
        let turn = turns.fract() as f32;
        let size = self.width * f32::from(effect.size) / 100.0;
        let way = if effect.reverse { -1.0 } else { 1.0 };
        match effect.motion {
            Motion::Gradient => {
                let (along, half) = self.along(effect.angle, x, y);
                effect.sample(0.5 + along / (2.0 * half))
            }
            Motion::Breathing => {
                let colour = effect.stops[(turns as usize) % effect.stops.len()].colour;
                Colour::BLACK.toward(colour, 0.5 - 0.5 * (TAU * turn).cos())
            }
            Motion::Fade => effect.sample_round(turn),
            Motion::Wave => effect.sample_round(self.along(effect.angle, x, y).0 / size - turn),
            Motion::Circle => effect.sample_round(x.hypot(y) / size - way * turn),
            Motion::Spiral => effect.sample_round(way * y.atan2(x) / TAU + x.hypot(y) / size - turn),
            Motion::Stars => stars(effect, key, turns),
            Motion::Bulbs => scenery::bulbs(effect, x, y, turns),
            Motion::Smoke | Motion::Fire | Motion::Rain | Motion::Storm | Motion::Fireworks | Motion::Scanner => {
                scenery::Scenery {
                    effect,
                    turns,
                    width: self.width,
                    height: self.height,
                }
                .at(x, y)
            }
            Motion::Spectrum => {
                let (along, half) = self.along(effect.angle, x, y);
                let colour = effect.sample(0.5 + along / (2.0 * half));
                Colour::BLACK.toward(colour, self.column_at(x, y, &moment.sound).max(FAINT))
            }
            Motion::Mirror => moment.mirrored.map_or(Colour::BLACK, |mirrored| {
                let place = |at: f32, long: f32, count: usize| {
                    // A keyboard of one row looks at the middle.
                    let share = if long > 0.0 { 0.5 + at / long } else { 0.5 };
                    ((share * count as f32) as usize).min(count - 1)
                };
                let column = place(x, self.width, MIRROR_COLUMNS);
                let row = place(y, self.height, MIRROR_ROWS);
                mirrored
                    .get(row * MIRROR_COLUMNS + column)
                    .copied()
                    .unwrap_or(Colour::BLACK)
            }),
            Motion::Clip => {
                let film = effect.film.as_ref();
                match film.and_then(|film| Some((film, self.clips.get(&film.id)?))) {
                    // A key more: its edges are half a key further than the last middles.
                    Some((film, clip)) => {
                        clip.colour(film, turn, Point { x, y }, (self.width + 1.0, self.height + 1.0))
                    }
                    None => self.still.get(key).copied().unwrap_or_default(),
                }
            }
        }
    }

    /// How much the column of `sound` a key is in lights it, 0 to 1.
    fn column_at(&self, x: f32, y: f32, sound: &Sound) -> f32 {
        let place = (0.5 + x / self.width).clamp(0.0, 1.0) * (BANDS - 1) as f32;
        let band = (place as usize).min(BANDS - 2);
        let level = sound[band] + (sound[band + 1] - sound[band]) * (place - band as f32);
        // From the bottom row, as high as the keyboard and one row more: a quiet sound lights
        // the bottom row a little, a loud one every row.
        let row = (self.height / 2.0 - y).max(0.0);
        (level.clamp(0.0, 1.0) * (self.height + 1.0) - row).clamp(0.0, 1.0)
    }

    /// How far a key is from the middle in the direction of `angle`, and how far the furthest
    /// can be.
    fn along(&self, angle: u16, x: f32, y: f32) -> (f32, f32) {
        let (sin, cos) = (f32::from(angle) * PI / 180.0).sin_cos();
        let half = (self.width / 2.0 * cos.abs() + self.height / 2.0 * sin.abs()).max(0.5);
        (x * cos + y * sin, half)
    }

    /// How much the presses light `key`, 0 to 1.
    fn echo_at(&self, reaction: Reaction, key: usize, presses: &[Press]) -> f32 {
        let here = self.points[key];
        let mut most = 0.0f32;
        for press in presses {
            let Some(from) = self.points.get(press.key) else {
                continue;
            };
            let age = press.age.as_secs_f32() * 1000.0 / reaction.lasts_ms as f32;
            if age >= 1.0 {
                continue;
            }
            let left = 1.0 - age;
            let (dx, dy) = ((here.x - from.x).abs(), (here.y - from.y).abs());
            let light = match reaction.echo {
                Echo::Fade if press.key == key => left,
                Echo::Fade => 0.0,
                // Full on the key, half on those that touch it, nothing two keys away.
                Echo::Glow => (1.0 - dx.hypot(dy) / 2.0).clamp(0.0, 1.0) * left,
                // The front runs away from the key, three keys of light behind it.
                Echo::Line if dy <= 0.5 => {
                    let behind = age * self.width - dx;
                    if behind < 0.0 {
                        (1.0 + behind).max(0.0) * left
                    } else {
                        (1.0 - behind / 3.0).max(0.0) * left
                    }
                }
                Echo::Line => 0.0,
                Echo::Ripple => {
                    let ring = age * self.width * 0.6;
                    (1.0 - (dx.hypot(dy) - ring).abs() / 1.4).max(0.0) * left
                }
            };
            most = most.max(light);
        }
        most
    }
}

/// What the keys of a spectrum without sound keep of their colour: they stay readable.
const FAINT: f32 = 0.05;

/// Each key has its own rhythm; at each of its rounds, it shines or stays in the background.
fn stars(effect: &Effect, key: usize, turns: f64) -> Colour {
    let ground = effect.stops[0].colour;
    let turns = turns + f64::from(chance(key as u32, 0));
    let round = turns as u32;
    if chance(key as u32, round.wrapping_add(1)) * 100.0 >= f32::from(effect.size) {
        return ground;
    }
    let lights = &effect.stops[1..];
    let light = match lights.len() {
        0 => return Colour::BLACK.toward(ground, shine(turns)),
        count => {
            let one = chance(round, key as u32 ^ 0x5A5A) * count as f32;
            lights[(one as usize).min(count - 1)].colour
        }
    };
    ground.toward(light, shine(turns))
}

/// Up and down again over one round.
fn shine(turns: f64) -> f32 {
    (PI * turns.fract() as f32).sin().powi(2)
}

/// A number from 0 to 1 that looks drawn at random, always the same for the same two.
fn chance(a: u32, b: u32) -> f32 {
    let mut mixed = a.wrapping_mul(0x9E37_79B9) ^ b.wrapping_mul(0x85EB_CA6B);
    mixed ^= mixed >> 15;
    mixed = mixed.wrapping_mul(0x2C1B_3C6D);
    mixed ^= mixed >> 12;
    mixed = mixed.wrapping_mul(0x297A_2D39);
    mixed ^= mixed >> 15;
    (mixed >> 8) as f32 / (1u32 << 24) as f32
}

/// The presses that still animate, kept by whoever plays a [`Stage`]: only which key and when,
/// forgotten as soon as the light is out.
#[derive(Debug, Default)]
pub struct Presses {
    /// A key and when it was pressed, on the clock of the show.
    alive: Vec<(usize, Duration)>,
}

impl Presses {
    pub fn add(&mut self, key: usize, now: Duration) {
        if self.alive.len() == MAX_PRESSES {
            self.alive.remove(0);
        }
        self.alive.push((key, now));
    }

    /// Those that still light something at `now`; the others are forgotten.
    pub fn at(&mut self, now: Duration, reaction: Option<Reaction>) -> Vec<Press> {
        let lasts = reaction.map_or(Duration::ZERO, |reaction| {
            Duration::from_millis(reaction.lasts_ms.into())
        });
        self.alive.retain(|&(_, since)| now.saturating_sub(since) < lasts);
        self.alive
            .iter()
            .map(|&(key, since)| Press {
                key,
                age: now.saturating_sub(since),
            })
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.alive.is_empty()
    }

    pub fn clear(&mut self) {
        self.alive.clear();
    }
}

#[cfg(test)]
mod tests;
