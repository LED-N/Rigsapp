//! The same light on every device at once: what the user chose ([`Sync`]), and how each kind of
//! device is asked for it. No input or output.
//!
//! Rigsapp keeps the choice, never the devices: it is shown over what each of them was set to,
//! and that comes back when the user turns it off or leaves a device out.
//!
//! The devices whose pictures Rigsapp draws all follow one clock ([`beat`]), so they breathe and
//! change colour together. The others play an effect of their own, asked for with the same
//! speed: they start together and may drift apart.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::sync::OnceLock;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::light_show::{Colour, Effect, Layer, MAX_BRIGHTNESS, Motion, Painted, SCENES, Scene, Show, Stop, alone};
use crate::onboard_profile::{OnboardEffect, OnboardLight, OnboardStyle};

/// How long one round takes, in milliseconds: what every device takes.
pub const PERIODS: RangeInclusive<u16> = 1000..=20_000;
/// In percent.
pub const BRIGHTNESS: RangeInclusive<u8> = 1..=100;
/// A light that breathes faster than this on a mouse or a fan is a nuisance.
const CALM_MS: u16 = 4_000;

/// The wheel of colours, where [`Motion::Fade`] and [`Motion::Wave`] go round it.
const WHEEL: [(u8, [u8; 3]); 6] = [
    (0, [255, 0, 0]),
    (17, [255, 255, 0]),
    (33, [0, 255, 0]),
    (50, [0, 255, 255]),
    (67, [0, 0, 255]),
    (83, [255, 0, 255]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pattern {
    /// The user's colour, still.
    Fixed,
    /// The same, up from black and down again.
    Breathing,
    /// Every colour, one after the other.
    Cycle,
    /// The rainbow goes across each device.
    #[default]
    Wave,
}

impl Pattern {
    pub const ALL: [Self; 4] = [Self::Fixed, Self::Breathing, Self::Cycle, Self::Wave];

    /// What a device shows when it cannot show the pattern before.
    pub fn plainer(self) -> Option<Self> {
        match self {
            Self::Wave => Some(Self::Cycle),
            Self::Cycle | Self::Breathing => Some(Self::Fixed),
            Self::Fixed => None,
        }
    }

    pub fn moves(self) -> bool {
        self != Self::Fixed
    }

    /// It shows the user's colour.
    pub fn has_colour(self) -> bool {
        matches!(self, Self::Fixed | Self::Breathing)
    }
}

/// What the devices show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Look {
    pub pattern: Pattern,
    /// Also what a device shows that cannot show several.
    pub colour: Colour,
    pub period_ms: u16,
    pub brightness: u8,
    /// Goes before the pattern and the colour, which are then the nearest to it, for the devices
    /// that cannot paint it. One that this version does not know is as if there were none.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "known")]
    pub scene: Option<Painted>,
}

fn known<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Painted>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Read {
        Known(Painted),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Option::<Read>::deserialize(deserializer)? {
        Some(Read::Known(painted)) => Some(painted),
        Some(Read::Other(_)) | None => None,
    })
}

impl Default for Look {
    fn default() -> Self {
        Self {
            pattern: Pattern::default(),
            colour: Colour([0x73, 0x53, 0xF0]),
            period_ms: 6000,
            brightness: 100,
            scene: None,
        }
    }
}

impl Look {
    /// A ready-made scene, as it comes.
    pub fn of_scene(scene: &'static Scene, brightness: u8) -> Self {
        let period = scene.ground().period_ms;
        let period = period.clamp((*PERIODS.start()).into(), (*PERIODS.end()).into());
        Self {
            period_ms: u16::try_from(period).unwrap_or(*PERIODS.end()),
            brightness,
            ..Self::default()
        }
        .painted(Painted::new(scene))
    }

    /// The same with this scene, or these colours of it.
    pub fn painted(self, scene: Painted) -> Self {
        Self {
            pattern: if scene.scene().ground().moves() && self.period_ms >= CALM_MS {
                Pattern::Breathing
            } else {
                Pattern::Fixed
            },
            colour: scene.main(),
            scene: Some(scene),
            ..self
        }
    }

    /// What a keyboard that plays its effects by itself shows of a scene; `None`: a still picture.
    pub fn alone(&self) -> Option<OnboardLight> {
        let show = self
            .scene?
            .show([("", None)], self.period_ms.into(), |colour| self.dimmed(colour));
        // Its effects are on every key at once.
        if self.scene?.scene().accents().next().is_some() {
            return None;
        }
        alone::nearest(&show.layers.first()?.effect, MAX_BRIGHTNESS, |colour| colour)
    }

    /// The colour of the keys that light up here and there, when that is close to the scene: many
    /// keyboards have such an effect.
    pub fn stars(&self) -> Option<Colour> {
        let light = self.alone().filter(|light| light.effect == OnboardEffect::Rain)?;
        match light.style {
            OnboardStyle::Random => Some(self.still()),
            _ => light.stops.first().map(|stop| stop.colour),
        }
    }

    pub fn check(&self) -> Result<(), String> {
        if !PERIODS.contains(&self.period_ms) {
            return Err(format!("one round takes {} to {} ms", PERIODS.start(), PERIODS.end()));
        }
        if !BRIGHTNESS.contains(&self.brightness) {
            return Err("the brightness goes from 1 to 100".to_owned());
        }
        Ok(())
    }

    /// As bright as the user wants.
    pub fn dimmed(&self, colour: Colour) -> Colour {
        Colour::BLACK.toward(colour, f32::from(self.brightness) / 100.0)
    }

    /// The user's colour, as bright as they want.
    pub fn still(&self) -> Colour {
        self.dimmed(self.colour)
    }

    /// The same on a keyboard whose pictures Rigsapp draws, with these keys, each with its group
    /// in the device base. A still colour has no effect: every key is [`Look::still`].
    pub fn show<'a>(&self, keys: impl IntoIterator<Item = (&'a str, Option<&'a str>)>) -> Show {
        if let Some(scene) = &self.scene {
            return scene.show(keys, self.period_ms.into(), |colour| self.dimmed(colour));
        }
        let (motion, stops) = match self.pattern {
            Pattern::Fixed => return Show::default(),
            Pattern::Breathing => (
                Motion::Breathing,
                vec![Stop {
                    at: 0,
                    colour: self.still(),
                }],
            ),
            Pattern::Cycle => (Motion::Fade, self.wheel()),
            // Where the other devices' rainbows add the time, this one takes it away.
            Pattern::Wave => (Motion::Wave, reversed(&self.wheel())),
        };
        Show {
            layers: vec![Layer {
                keys: keys.into_iter().map(|(key, _)| key.to_owned()).collect(),
                effect: Effect {
                    motion,
                    stops,
                    period_ms: self.period_ms.into(),
                    angle: 0,
                    size: 100,
                    reverse: false,
                    film: None,
                },
            }],
            ..Show::default()
        }
    }

    fn wheel(&self) -> Vec<Stop> {
        WHEEL
            .iter()
            .map(|&(at, colour)| Stop {
                at,
                colour: self.dimmed(Colour(colour)),
            })
            .collect()
    }
}

/// The same colours round the other way, from the same start.
fn reversed(stops: &[Stop]) -> Vec<Stop> {
    let mut back: Vec<Stop> = stops
        .iter()
        .map(|stop| Stop {
            at: (100 - stop.at) % 100,
            colour: stop.colour,
        })
        .collect();
    back.sort_by_key(|stop| stop.at);
    back
}

/// What the user chose, as Rigsapp keeps it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sync {
    #[serde(default)]
    pub on: bool,
    #[serde(default)]
    pub look: Look,
    /// The devices that keep their own light, by their names in the program.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub left_out: BTreeSet<String>,
}

impl Sync {
    /// What `device` shows instead of its own light, if it does.
    pub fn look_of(&self, device: &str) -> Option<Look> {
        (self.on && !self.left_out.contains(device)).then_some(self.look)
    }
}

/// What the user chose for one light of the PC itself (a fan, a cooler, the motherboard): those
/// have no page and no memory of their own that Rigsapp could rely on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OwnLight {
    Dark,
    Look(Look),
}

/// By the device's name in the program. Those that are not there keep the light they came with.
pub type OwnLights = BTreeMap<String, OwnLight>;

/// Everything chosen for the lights of the PC itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chosen {
    pub sync: Sync,
    pub own: OwnLights,
}

impl Chosen {
    /// What `device` shows; `None`: what it did before Rigsapp. The light of all the devices
    /// goes first.
    pub fn of(&self, device: &str) -> Option<OwnLight> {
        let shared = self.sync.look_of(device).map(OwnLight::Look);
        shared.or_else(|| self.own.get(device).copied())
    }
}

/// What is missing for Rigsapp to set the light of a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PartNeeds {
    /// It only takes a light from the program that turns its fans, and Rigsapp turns none.
    Fans,
    /// Rigsapp's helper, or a newer one.
    Helper,
    /// A way that works: it has lights, and what drives them does not answer.
    NoWay,
}

/// Why a part does not take the light chosen for it, though it could.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LightProblem {
    /// It does not answer, or answers with an error: it is tried again now and then.
    Refused,
    /// This program sets its lights, and is left to.
    Held(String),
}

/// A motherboard that only lights what is plugged into it, by its maker and its name. Gigabyte's
/// A620 have sockets for lights and none of their own.
pub fn has_no_light_of_its_own(motherboard: &str) -> bool {
    const SOCKETS_ONLY: [&str; 2] = ["GIGABYTE A620", "GIGABYTE B850 GAMING WIFI6"];
    let name = motherboard.to_uppercase();
    SOCKETS_ONLY.iter().any(|one| name.starts_with(one))
}

/// Something with lights inside the PC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LitPart {
    /// Also its name in [`Sync::left_out`] and [`OwnLights`].
    pub id: String,
    pub name: String,
    /// "motherboard" or "cooler".
    pub kind: String,
    /// What it can show.
    pub shows: Vec<Pattern>,
    #[serde(default)]
    pub needs: Option<PartNeeds>,
    #[serde(default)]
    pub problem: Option<LightProblem>,
    /// Its own light may only come back once it lost its power.
    #[serde(default)]
    pub keeps_last: bool,
}

impl LitPart {
    /// What it shows when `wanted` is chosen: the nearest it can.
    pub fn nearest(&self, wanted: Pattern) -> Pattern {
        std::iter::successors(Some(wanted), |pattern| pattern.plainer())
            .find(|pattern| self.shows.contains(pattern))
            .unwrap_or(Pattern::Fixed)
    }
}

/// How well a device follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Follows {
    /// It shows the light chosen.
    Exactly,
    /// It cannot: it shows another pattern, the nearest.
    Nearly(Pattern),
    /// A hub that only takes a light from the program that turns its fans: Rigsapp turns none.
    NeedsFans,
    /// The motherboard's lights, through Rigsapp's helper: the user did not turn it on, or it is of
    /// an older Rigsapp.
    NeedsHelper,
    /// It would write each change in its own memory, for good.
    #[default]
    #[serde(other)]
    Not,
}

/// What a device does of the ready-made looks, whichever is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Plays {
    /// Rigsapp draws them, the keys set apart too.
    Drawn,
    /// Rigsapp draws what moves behind.
    Ground,
    /// It plays the nearest of its own effects ([`alone::nearest`]).
    Alone,
    /// Its keys light up here and there ([`Look::stars`]), or breathe.
    Twinkles,
    /// A colour for each key, still.
    Pictured,
    /// One colour for all of it, that can breathe.
    Breathes,
    /// One colour for all of it.
    #[default]
    #[serde(other)]
    Colour,
}

impl Plays {
    /// Something moves on the device when `look`, a scene, is chosen.
    pub fn moves(self, look: &Look) -> bool {
        let Some(scene) = look.scene.map(|scene| scene.scene()) else {
            return look.pattern.moves() && self != Self::Colour;
        };
        match self {
            Self::Drawn => scene.ground().moves() || scene.accents().any(|effect| effect.moves()),
            Self::Ground => scene.ground().moves(),
            Self::Alone => look.alone().is_some(),
            Self::Twinkles => look.stars().is_some() || look.pattern.moves(),
            Self::Pictured | Self::Colour => false,
            Self::Breathes => look.pattern.moves(),
        }
    }
}

/// A device with lights.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Follower {
    pub id: String,
    pub name: String,
    /// "keyboard", "mouse"…, if it is known.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub follows: Follows,
    #[serde(default)]
    pub plays: Plays,
    /// Its own light may only come back once it lost its power.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keeps_last: bool,
}

impl Follows {
    /// Whether it can show anything of it now.
    pub fn can(self) -> bool {
        !matches!(self, Self::Not | Self::NeedsFans | Self::NeedsHelper)
    }
}

/// The looks, each by its place in [`SCENES`]: those that move on the devices lit, then those that are nice
/// without moving. The others are not worth a place. On a keyboard that is lit, when there is one: it
/// shows them best. One that moves is enough.
pub fn sorted_looks(followers: &[Follower], sync: &Sync) -> (Vec<usize>, Vec<usize>) {
    let able: Vec<&Follower> = followers.iter().filter(|one| one.follows.can()).collect();
    let lit = able.iter().filter(|one| !sync.left_out.contains(&one.id));
    let mut judges: Vec<&Follower> = lit.copied().collect();
    if judges.is_empty() {
        judges = able;
    }
    let is_keyboard = |one: &&Follower| one.kind.as_deref() == Some("keyboard");
    if judges.iter().any(is_keyboard) {
        judges.retain(is_keyboard);
    }
    let moves = |scene| judges.iter().any(|one| one.plays.moves(&Look::of_scene(scene, 100)));
    let (moving, still): (Vec<_>, Vec<_>) = (0..SCENES.len()).partition(|&at| moves(&SCENES[at]));
    let still = still.into_iter().filter(|&at| SCENES[at].is_a_picture());
    (moving, still.collect())
}

/// Whether it is worth proposing: a device could follow.
pub fn is_offered(followers: &[Follower]) -> bool {
    followers.iter().any(|one| one.follows.can())
}

/// When the clock of the moving lights started: the same moment for every device.
pub fn beat() -> Instant {
    static BEAT: OnceLock<Instant> = OnceLock::new();
    *BEAT.get_or_init(Instant::now)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::light_show::{Moment, Point, SCENES, Stage, scene};

    fn look(pattern: Pattern) -> Look {
        Look {
            pattern,
            colour: Colour([200, 100, 0]),
            period_ms: 4000,
            brightness: 50,
            scene: None,
        }
    }

    fn at(look: &Look, ms: u64) -> Vec<Colour> {
        let keys = [("a", 0.0), ("b", 5.0), ("c", 10.0)];
        let show = look.show(keys.iter().map(|&(key, _)| (key, None)));
        show.check(|_| true).unwrap();
        let points = keys.iter().map(|&(key, x)| (key, Point { x, y: 0.0 }, look.still()));
        Stage::new(points, &show).frame(&Moment {
            time: Duration::from_millis(ms),
            ..Moment::default()
        })
    }

    #[test]
    fn a_keyboard_shows_each_pattern_as_bright_as_wanted() {
        assert_eq!(at(&look(Pattern::Fixed), 500), [Colour([100, 50, 0]); 3]);
        assert_eq!(at(&look(Pattern::Breathing), 0), [Colour::BLACK; 3]);
        assert_eq!(at(&look(Pattern::Breathing), 2000), [Colour([100, 50, 0]); 3]);
        assert_eq!(at(&look(Pattern::Cycle), 0), [Colour([128, 0, 0]); 3]);
        let wave = at(&look(Pattern::Wave), 0);
        assert!(wave[0] != wave[1] && wave[1] != wave[2]);
        assert_eq!(wave[1], Colour([128, 0, 0]), "the middle is where the wheel starts");
        // The colours of the wheel in the same order as everywhere else, at each place.
        let later = at(&look(Pattern::Wave), 4000 / 3)[1].0;
        assert!(later[1] > 100 && later[2] < 5, "red, then green: {later:?}");
    }

    #[test]
    fn a_scene_is_painted_in_the_users_colours() {
        for scene in SCENES {
            let look = Look::of_scene(scene, 100);
            look.check().unwrap();
            assert_ne!(look.colour, Colour::BLACK, "{}", scene.id);
            assert!(at(&look, 700).iter().any(|&colour| colour != Colour::BLACK) || scene.id == "fireworks");
        }
        let mut painted = Painted::new(scene("red-night").unwrap());
        for place in 0..painted.colours().len() + 3 {
            painted.set_colour(place, Colour([0, 0, 200]));
        }
        let look = Look {
            brightness: 50,
            ..Look::of_scene(scene("red-night").unwrap(), 100)
        }
        .painted(painted);
        assert_eq!((look.colour, look.pattern), (Colour([0, 0, 200]), Pattern::Fixed));
        assert_eq!(at(&look, 700), [Colour([0, 0, 100]); 3]);
        let slow = Look {
            period_ms: 9000,
            ..look
        };
        assert_eq!(slow.painted(painted).pattern, Pattern::Breathing);
    }

    #[test]
    fn a_scene_travels_and_one_of_a_later_version_is_left_out() {
        let mut look = Look::of_scene(scene("arcade").unwrap(), 80);
        look.scene.as_mut().unwrap().press = None;
        let text = serde_json::to_string(&look).unwrap();
        assert_eq!(serde_json::from_str::<Look>(&text).unwrap(), look, "{text}");
        let later = text.replace("arcade", "of-a-later-version");
        assert_eq!(
            serde_json::from_str::<Look>(&later).unwrap(),
            Look { scene: None, ..look }
        );
        let plain = serde_json::to_string(&Look::default()).unwrap();
        assert!(!plain.contains("scene"));
        assert_eq!(serde_json::from_str::<Look>(&plain).unwrap(), Look::default());
    }

    #[test]
    fn only_devices_left_in_follow_while_it_is_on() {
        let mut sync = Sync::default();
        assert_eq!(sync.look_of("apex"), None);
        sync.on = true;
        sync.left_out.insert("k70".to_owned());
        assert_eq!(sync.look_of("apex"), Some(sync.look));
        assert_eq!(sync.look_of("k70"), None);
    }

    #[test]
    fn one_device_is_enough_if_it_can_follow() {
        let one = |follows| Follower {
            id: "a".to_owned(),
            name: "A".to_owned(),
            kind: None,
            follows,
            plays: Plays::Drawn,
            keeps_last: false,
        };
        assert!(!is_offered(&[one(Follows::Not), one(Follows::NeedsFans)]));
        assert!(is_offered(&[one(Follows::Not), one(Follows::Nearly(Pattern::Fixed))]));
    }

    #[test]
    fn the_looks_are_sorted_for_the_keyboard_that_is_lit() {
        let one = |id: &str, plays| Follower {
            id: id.to_owned(),
            name: id.to_owned(),
            kind: Some(id[..id.len() - 1].to_owned()),
            follows: Follows::Exactly,
            plays,
            keeps_last: false,
        };
        let names = |followers: &[Follower], sync: &Sync| {
            let (moving, still) = sorted_looks(followers, sync);
            let named = |places: Vec<usize>| places.iter().map(|&at| SCENES[at].id).collect::<Vec<_>>();
            (named(moving), named(still))
        };
        let mut sync = Sync::default();
        let drawn = names(&[one("keyboard1", Plays::Drawn)], &sync);
        assert_eq!((drawn.0.len(), drawn.1), (SCENES.len() - 2, vec!["sunset", "arcade"]));
        let alone = names(&[one("keyboard1", Plays::Alone), one("board1", Plays::Pictured)], &sync);
        assert_eq!(
            (alone.0.len(), alone.1),
            (SCENES.len() - 3, vec!["sunset", "ready", "arcade"])
        );
        // The mouse draws them, the keyboard goes first; what is nothing without moving is gone.
        let both = [one("mouse1", Plays::Ground), one("keyboard1", Plays::Pictured)];
        let (moving, still) = names(&both, &sync);
        assert!(moving.is_empty() && still.contains(&"aurora") && !still.contains(&"code"));
        let more = [&both[..], &[one("keyboard2", Plays::Drawn)]].concat();
        assert_eq!(names(&more, &sync).0.len(), SCENES.len() - 2, "one is enough");
        // Left out, it no longer counts.
        sync.left_out.insert("keyboard1".to_owned());
        assert_eq!(names(&both, &sync).0.len(), SCENES.len() - 3);
        sync.left_out.insert("mouse1".to_owned());
        assert!(names(&both, &sync).0.is_empty());
    }

    #[test]
    fn what_no_device_takes_is_refused() {
        let mut look = Look::default();
        look.check().unwrap();
        look.period_ms = 500;
        assert!(look.check().is_err());
        look = Look {
            brightness: 0,
            ..Look::default()
        };
        assert!(look.check().is_err());
    }

    #[test]
    fn what_a_device_does_travels_and_an_unknown_answer_is_a_no() {
        for follows in [
            Follows::Exactly,
            Follows::Nearly(Pattern::Cycle),
            Follows::NeedsFans,
            Follows::Not,
        ] {
            let text = serde_json::to_string(&follows).unwrap();
            assert_eq!(serde_json::from_str::<Follows>(&text).unwrap(), follows, "{text}");
        }
        assert_eq!(serde_json::from_str::<Follows>("\"later\"").unwrap(), Follows::Not);
    }

    #[test]
    fn the_light_of_all_goes_before_a_light_of_its_own() {
        let mut chosen = Chosen::default();
        assert_eq!(chosen.of("board"), None);
        chosen.own.insert("board".to_owned(), OwnLight::Dark);
        assert_eq!(chosen.of("board"), Some(OwnLight::Dark));
        chosen.sync.on = true;
        assert_eq!(chosen.of("board"), Some(OwnLight::Look(Look::default())));
        chosen.sync.left_out.insert("board".to_owned());
        assert_eq!(chosen.of("board"), Some(OwnLight::Dark));
        let text = serde_json::to_string(&chosen.own).unwrap();
        assert_eq!(serde_json::from_str::<OwnLights>(&text).unwrap(), chosen.own);
        assert!(!Follows::NeedsHelper.can());
    }
}
