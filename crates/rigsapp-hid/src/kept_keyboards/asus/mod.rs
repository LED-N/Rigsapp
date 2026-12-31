//! ASUS' ROG and TUF keyboards, by their cable, their receiver or the ROG Omni one.
//!
//! They tell the profile in use, the effect shown, the delay before they sleep and the animation
//! of their screen; never what their keys do nor their colours, which are those Rigsapp gave, or
//! those of a new keyboard ([`KeptKeyboard::given`]).
//!
//! A colour for each key is not kept by the keyboard: it is given again when Rigsapp reads one
//! that no longer shows it.
//!
//! Written from the documentation of G-Helper (GPL) and OpenMouse (AGPL): facts only, no code.
//!
//! Left out: macros of several keys, the clock of the Azoth's screen, which must be set every
//! minute, its pictures, and the depth of the keys of the HE models, which nobody documents.

use std::collections::BTreeMap;

use super::glorious::{from_kept, kept};
use super::{BRIGHTNESS, Job, KeptKeyboard, KeyJob, Layer, Live, PROFILE, Shown, accepted, colour_in, refused};
use crate::asus::{ASUS, Channel, OMNI, OMNI_KEYBOARD, OMNI_PAGE};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::color::Rgb;
use crate::logitech_hidpp20::onboard::LedEffect;
use crate::logitech_hidpp20::options::{DeviceOption, OptionKind, OptionValue};
use crate::logitech_hidpp20::{Direction, Error, Light, LightKind, Lights};
use crate::razer::keys::{ibm_number, number_of};
use crate::razer::{KeyDepth, Remap};
use crate::small_makers::{Image, silence};
use crate::transport::Transport;

mod models;

use models::{Model, Screen, Size, model};

pub const MAKER: &str = "ASUS";
const USAGE_PAGE: u16 = 0xFF00;

const READ: u8 = 0x12;
const WRITE: u8 = 0x51;
const KEEP: [u8; 2] = [0x50, 0x55];
/// What a collection that takes no setting answers.
const NOT_HERE: u8 = 0xFA;

const LIGHT_EFFECT: &str = "light-effect";
const SPEED: &str = "light-speed";
const RAINBOW_LIGHT: &str = "rainbow-light";
const COLOURS: [&str; 3] = ["effect-colour", "effect-colour-2", "effect-background"];
const AUTO_SLEEP: &str = "auto-sleep";
const LOW_BATTERY: &str = "low-battery";
const SCREEN: &str = "screen";
const SCREEN_BRIGHTNESS: &str = "screen-brightness";
const SCREEN_ANIMATION: &str = "screen-animation";

const PROFILES: u8 = 6;
const ANIMATIONS: u8 = 6;
/// The keyboard's codes for the delay before it sleeps, in seconds.
const SLEEPS: [(u8, i32); 6] = [(0, 60), (1, 120), (2, 180), (3, 300), (4, 600), (0xFF, 0)];

/// The effects of [`LIGHT_EFFECT`] are numbered from here: other keyboards have other lists.
pub const FIRST_EFFECT: i32 = 320;
const STEADY: u8 = 0;
const BREATHING: u8 = 1;
const CYCLE: u8 = 2;
const REACTIVE: u8 = 3;
const WAVE: u8 = 4;
const RIPPLE: u8 = 5;
const STARS: u8 = 6;
const QUICKSAND: u8 = 7;
const CURRENT: u8 = 8;
const RAIN: u8 = 9;
const KEY_BY_KEY: u8 = 15;
/// What it says it shows while a program gives the colours.
const BY_A_PROGRAM: u8 = 0xF1;
/// The TUF K1 has no effect at each key, and its wave has that number.
const ZONES_WAVE: u8 = 3;

/// What was given, by profile (from 1; 0: the whole keyboard) and by one of these.
type Place = (u8, u8);
const LOOK: u8 = 1;
/// A key's number, then its colour; 0: every other key.
const PAINT: u8 = 2;
/// The usage of a key, then its [`Remap`] in four bytes.
const KEYS: u8 = 3;
const LOW: Place = (0, 4);
const SCREEN_ON: Place = (0, 5);
const SCREEN_LEVEL: Place = (0, 6);

/// The keys of a keyboard's own colours in one request.
const PAINTED: usize = 14;
/// The steps of a macro in one request.
const STEPS: usize = 4;

/// The commands Rigsapp may send: never the firmware, a reset or the pairing.
fn is_allowed(request: &[u8]) -> bool {
    matches!(
        *request,
        [READ, 0x00 | 0x01 | 0x12, ..]
            | [0x21, 0x00, ..]
            | [0x50, 0x55]
            | [WRITE, 0x00 | 0x18 | 0x20 | 0x2C | 0x37 | 0x38, ..]
            | [0x53, _, 1..=4, ..]
            | [0xC0, 0x81, 1..=14, ..]
            | [0x61 | 0x68 | 0x69, 0, 0, 0, _]
            | [0x6A, 0x01, 0, 0, _]
    )
}

pub fn is_known(vendor: u16, product: u16, (page, _): (u16, u16), interface: i32) -> bool {
    if vendor != ASUS {
        return false;
    }
    if product == OMNI {
        // The mouse has another page of its own.
        return page > 0xFEFF && ![OMNI_PAGE, 0xFF01].contains(&page);
    }
    model(product).is_some_and(|model| page == USAGE_PAGE && model.interface.is_none_or(|own| own == interface))
}

pub fn may_have_battery(product: u16) -> bool {
    product == OMNI || model(product).is_some_and(|model| model.battery.is_some())
}

/// The report that takes the settings.
pub fn reports(product: u16) -> &'static [u8] {
    if product == OMNI { &[OMNI_KEYBOARD] } else { &[0] }
}

/// What the lights show in a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Look {
    effect: u8,
    /// Slow, middling, fast.
    pace: u8,
    /// Percent; 0: off.
    brightness: u8,
    any_colour: bool,
    /// The first, the one it alternates with, the one behind; black: none.
    colours: [Rgb; 3],
}

const BLACK: Rgb = Rgb::new(0, 0, 0);

impl Look {
    const NEW: Self = Self {
        effect: STEADY,
        pace: 1,
        brightness: 100,
        any_colour: false,
        colours: [Rgb::new(255, 0, 0), BLACK, BLACK],
    };

    fn to_bytes(self) -> Vec<u8> {
        let mut bytes = vec![self.effect, self.pace, self.brightness, self.any_colour.into()];
        bytes.extend(self.colours.iter().flat_map(|colour| colour.to_bytes()));
        bytes
    }

    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (&[effect, pace @ 0..=2, brightness @ 0..=100, any_colour], colours) = bytes.split_first_chunk()? else {
            return None;
        };
        let colour = |n: usize| {
            Some(Rgb::new(
                *colours.get(3 * n)?,
                *colours.get(3 * n + 1)?,
                *colours.get(3 * n + 2)?,
            ))
        };
        Some(Self {
            effect,
            pace,
            brightness,
            any_colour: any_colour == 1,
            colours: [colour(0)?, colour(1)?, colour(2)?],
        })
    }
}

/// How many colours an effect takes.
fn colours_of(effect: u8) -> usize {
    match effect {
        STEADY => 1,
        BREATHING | REACTIVE => 2,
        STARS | CURRENT | RAIN => 3,
        _ => 0,
    }
}

/// ASUS' number of a key.
fn code_of(usage: u8) -> Option<u8> {
    match usage {
        0xE3 => Some(0x3B),
        0xE7 => Some(0x80),
        0x65 => Some(0x41),
        usage => ibm_number(usage),
    }
}

/// ASUS' numbers of what a key can do, but for keys held together.
fn code_of_job(job: Remap) -> Option<u16> {
    Some(match job {
        Remap::Key { usage: 0, modifiers } if modifiers.is_power_of_two() => {
            code_of(0xE0 + modifiers.trailing_zeros() as u8)?.into()
        }
        Remap::Key { usage, modifiers } if modifiers == own_modifier(usage) || modifiers == 0 => code_of(usage)?.into(),
        Remap::Media(usage) => match usage {
            0xB6 => 0xB4,
            0xB5 => 0xB5,
            0xB7 => 0xB6,
            0xCD => 0xB7,
            0xE2 => 0xB8,
            0xE9 => 0xBB,
            0xEA => 0xBC,
            _ => return None,
        },
        Remap::Mouse(button @ 1..=3) => 0x01EF + u16::from(button),
        _ => return None,
    })
}

fn own_modifier(usage: u8) -> u8 {
    if (0xE0..=0xE7).contains(&usage) {
        1 << (usage - 0xE0)
    } else {
        0
    }
}

/// ASUS' numbers of keys held together, the modifiers first.
fn codes_together(job: Remap) -> Option<Vec<u8>> {
    let Remap::Key { usage, modifiers } = job else {
        return None;
    };
    let held = (0..8u8).filter(|bit| modifiers & 1 << bit != 0).map(|bit| 0xE0 + bit);
    let keys = held.chain(Some(usage).filter(|usage| *usage != 0));
    keys.map(code_of).collect()
}

pub struct Asus<T: Transport> {
    channel: Channel<T>,
    model: &'static Model,
    by_radio: bool,
    /// `(light, usage)`; 0: a light under a key that has none.
    keys: Vec<(u8, u8)>,
    given: BTreeMap<Place, Vec<u8>>,
}

/// What the keyboard says of itself.
struct Told {
    /// From 1.
    profile: Option<u8>,
    effect: u8,
    sleep: Option<u8>,
    animation: Option<u8>,
}

impl<T: Transport> Asus<T> {
    pub fn connect(transport: T, product: u16) -> Result<Self, Error> {
        Self::open(Channel::new(transport, reports(product)[0], is_allowed), product)
    }

    fn open(mut channel: Channel<T>, product: u16) -> Result<Self, Error> {
        let keyboard = match product {
            OMNI => {
                let paired = channel.paired()?;
                let keyboard = paired.into_iter().find(|(_, report)| *report == OMNI_KEYBOARD);
                // Only a mouse is paired with it.
                keyboard.ok_or_else(silence)?.0
            }
            _ => product,
        };
        let model =
            model(keyboard).ok_or_else(|| refused(format!("a ROG keyboard Rigsapp does not know ({keyboard:04X})")))?;
        let state = channel.ask(&[READ, 0], 2).map_err(asleep)?;
        if state.get(4) == Some(&NOT_HERE) || state.len() < 11 {
            return Err(Error::Malformed("this is not where the keyboard takes its settings"));
        }
        let layout = match channel.ask(&[READ, 0x12], 2) {
            Ok(answer) => answer.get(5).copied(),
            Err(Error::Refused(_)) => None,
            Err(error) => return Err(error),
        };
        // Germany, United Kingdom, France, and the others with a key beside the left Shift.
        let is_iso = matches!(layout, Some(3 | 4 | 5 | 7 | 8 | 11 | 12 | 15 | 18 | 19 | 20 | 23 | 25));
        Ok(Self {
            channel,
            model,
            by_radio: product == OMNI || (model.battery.is_some() && model.products.first() != Some(&product)),
            keys: models::keys(model.size, is_iso),
            given: BTreeMap::new(),
        })
    }

    fn send(&mut self, request: &[u8]) -> Result<(), Error> {
        self.channel.ask(request, 2).map(drop).map_err(|error| match error {
            Error::Refused(_) => refused("the keyboard does not take this"),
            error => error,
        })
    }

    fn told(&mut self) -> Result<Told, Error> {
        let state = self.channel.ask(&[READ, 0], 2).map_err(asleep)?;
        // The first is the last it counts.
        let profile = state[10];
        let sleep = match self.model.battery {
            Some(_) => self.channel.ask(&[READ, 1], 2)?.get(6).copied(),
            None => None,
        };
        let animation = match self.model.screen {
            Screen::None => None,
            _ => match self.channel.ask(&[0x21, 0], 1) {
                Ok(answer) => answer.get(4).copied(),
                Err(Error::Refused(_)) => None,
                Err(error) => return Err(error),
            },
        };
        Ok(Told {
            profile: (1..=PROFILES).contains(&profile).then_some(profile % PROFILES + 1),
            effect: state[9],
            sleep: sleep.filter(|sleep| SLEEPS.iter().any(|(code, _)| code == sleep)),
            animation: animation.filter(|animation| *animation < ANIMATIONS),
        })
    }

    fn is_by_zones(&self) -> bool {
        self.model.size == Size::Zones
    }

    fn effects(&self) -> &'static [u8] {
        if self.is_by_zones() {
            &[STEADY, BREATHING, CYCLE, WAVE]
        } else {
            &[
                STEADY, KEY_BY_KEY, BREATHING, CYCLE, WAVE, REACTIVE, RIPPLE, STARS, QUICKSAND, CURRENT, RAIN,
            ]
        }
    }

    /// What was given in this profile, with the effect the keyboard says it shows: it can be
    /// changed with its keys.
    fn look(&self, profile: u8, told: u8) -> Look {
        let given = self.given.get(&(profile, LOOK));
        let mut look = given.and_then(|bytes| Look::from_bytes(bytes)).unwrap_or(Look::NEW);
        let effect = match told {
            BY_A_PROGRAM => KEY_BY_KEY,
            ZONES_WAVE if self.is_by_zones() => WAVE,
            effect => effect,
        };
        // Its own colours are given again rather than forgotten.
        if self.effects().contains(&effect) && look.effect != KEY_BY_KEY {
            look.effect = effect;
        }
        look
    }

    /// The colours of the keys: the one of all, then the others.
    fn paint(&self, profile: u8) -> (Rgb, Vec<(u8, Rgb)>) {
        let given = self.given.get(&(profile, PAINT)).map_or(&[][..], Vec::as_slice);
        let mut everywhere = BLACK;
        let mut keys = Vec::new();
        for painted in given.chunks_exact(4) {
            let colour = Rgb::new(painted[1], painted[2], painted[3]);
            match painted[0] {
                0 => everywhere = colour,
                key => keys.push((key, colour)),
            }
        }
        (everywhere, keys)
    }

    fn show(&mut self, profile: u8, look: Look) -> Result<(), Error> {
        self.given.insert((profile, LOOK), look.to_bytes());
        self.show_once(profile, look)?;
        // The keyboard has no memory for the colours of its keys.
        if look.effect == KEY_BY_KEY {
            Ok(())
        } else {
            self.send(&KEEP)
        }
    }

    /// Without keeping it.
    fn show_once(&mut self, profile: u8, look: Look) -> Result<(), Error> {
        if look.effect == KEY_BY_KEY {
            return self.show_keys(profile, look.brightness);
        }
        let pace = self.model.paces[usize::from(look.pace.min(2))];
        let [first, second, behind] = look.colours.map(|colour| colour.to_bytes());
        let count = colours_of(look.effect);
        let is_any = count == 0 || look.any_colour || look.colours[0] == BLACK;
        if self.is_by_zones() {
            self.show_zones(look, pace, is_any)?;
        } else if self.model.in_parts && matches!(look.effect, WAVE | RIPPLE | QUICKSAND) {
            let last = if look.effect == QUICKSAND { 1 } else { 2 };
            for part in (0..=last).rev() {
                let mut request = vec![WRITE, 0x2C, look.effect, part];
                if part == last {
                    request.extend([pace, look.brightness, 1, 0, 2]);
                }
                self.send(&request)?;
            }
        } else {
            let mode = match look.colours[1] {
                _ if is_any => 1,
                BLACK => 0,
                _ if count > 1 => 16,
                _ => 0,
            };
            let mut request = vec![WRITE, 0x2C, look.effect, 0, pace, look.brightness, mode, 0, 2];
            if count > 0 {
                request.extend([first, second].concat());
            }
            if count > 2 {
                request.extend(behind);
            }
            self.send(&request)?;
        }
        Ok(())
    }

    fn show_zones(&mut self, look: Look, pace: u8, is_any: bool) -> Result<(), Error> {
        let head = |effect: u8| vec![WRITE, 0x2C, effect, 0, pace, look.brightness];
        if look.effect != WAVE {
            let mut request = head(look.effect);
            request.extend([is_any.into(), 0]);
            request.extend(look.colours[0].to_bytes());
            return self.send(&request);
        }
        // Its five colours: the last alone, then the four others.
        let mut last = head(ZONES_WAVE);
        last.extend([0, 0, 0, 5, 255, 0, 255]);
        self.send(&last)?;
        let mut others = head(ZONES_WAVE);
        others.extend([0, 0, 0]);
        others.extend([1, 255, 0, 0, 2, 255, 255, 0, 3, 0, 255, 0, 4, 0, 0, 255]);
        self.send(&others)
    }

    fn show_keys(&mut self, profile: u8, brightness: u8) -> Result<(), Error> {
        let (everywhere, painted) = self.paint(profile);
        let dim = |channel: u8| (u16::from(channel) * u16::from(brightness) / 100) as u8;
        let lights: Vec<[u8; 4]> = self
            .keys
            .iter()
            .map(|(light, usage)| {
                let own = painted.iter().find(|(key, _)| *usage != 0 && *key == number_of(*usage));
                let [red, green, blue] = own.map_or(everywhere, |(_, colour)| *colour).to_bytes();
                [*light, dim(red), dim(green), dim(blue)]
            })
            .collect();
        self.give_colours(&lights)
    }

    /// `(light, red, green, blue)` for some of the lights: never kept.
    fn give_colours(&mut self, lights: &[[u8; 4]]) -> Result<(), Error> {
        for part in lights.chunks(PAINTED) {
            let mut request = vec![0xC0, 0x81, part.len() as u8, 0];
            request.extend(part.as_flattened());
            self.send(&request)?;
        }
        Ok(())
    }

    fn options(&self, told: &Told) -> Vec<DeviceOption> {
        let mut options = Vec::new();
        if let Some(profile) = told.profile {
            let profiles: Vec<i32> = (1..=i32::from(PROFILES)).collect();
            options.push(DeviceOption::choice(PROFILE, profiles, profile.into()));
        }
        let look = self.look(told.profile.unwrap_or(1), told.effect);
        let effects: Vec<i32> = self
            .effects()
            .iter()
            .map(|effect| FIRST_EFFECT + i32::from(*effect))
            .collect();
        options.push(DeviceOption::choice(
            LIGHT_EFFECT,
            effects,
            FIRST_EFFECT + i32::from(look.effect),
        ));
        options.push(DeviceOption::range(BRIGHTNESS, (0, 100, 5), look.brightness.into()));
        if ![STEADY, KEY_BY_KEY].contains(&look.effect) {
            options.push(DeviceOption::range(SPEED, (0, 100, 50), 50 * i32::from(look.pace)));
        }
        let count = if self.is_by_zones() {
            colours_of(look.effect).min(1)
        } else {
            colours_of(look.effect)
        };
        if count > 0 {
            options.push(DeviceOption::switch(RAINBOW_LIGHT, look.any_colour));
            if !look.any_colour {
                options.extend((0..count).map(|n| colour_option(n, look.colours[n])));
            }
        }
        if let Some(sleep) = told.sleep {
            let seconds = |code: u8| SLEEPS.iter().find(|(known, _)| *known == code).map_or(0, |(_, s)| *s);
            options.push(DeviceOption::choice(
                AUTO_SLEEP,
                SLEEPS.map(|(_, seconds)| seconds),
                seconds(sleep),
            ));
        }
        if self.model.battery.is_some() {
            options.push(DeviceOption::range(LOW_BATTERY, (0, 50, 10), self.byte(LOW, 0).into()));
        }
        if self.model.screen != Screen::None {
            options.push(DeviceOption::switch(SCREEN, self.byte(SCREEN_ON, 1) == 1));
            options.push(DeviceOption::range(
                SCREEN_BRIGHTNESS,
                (0, 100, 25),
                self.byte(SCREEN_LEVEL, 100).into(),
            ));
            if let Some(animation) = told.animation {
                let animations: Vec<i32> = (1..=i32::from(ANIMATIONS)).collect();
                options.push(DeviceOption::choice(
                    SCREEN_ANIMATION,
                    animations,
                    i32::from(animation) + 1,
                ));
            }
        }
        options
    }

    fn byte(&self, place: Place, new: u8) -> u8 {
        self.given
            .get(&place)
            .and_then(|bytes| bytes.first())
            .copied()
            .unwrap_or(new)
    }

    fn lights(&self) -> Lights {
        let mut kinds = vec![
            LightKind::Off,
            LightKind::Colours,
            LightKind::Breathing,
            LightKind::Cycle,
            LightKind::Wave,
        ];
        let mut keys = Vec::new();
        if !self.is_by_zones() {
            kinds.extend([LightKind::Reactive, LightKind::Starlight]);
            keys.extend(self.usages().into_iter().map(number_of));
        }
        Lights::of_kinds(&kinds, keys)
    }

    /// The keys that have a number, once each.
    fn usages(&self) -> Vec<u8> {
        let mut usages: Vec<u8> = Vec::new();
        for (_, usage) in &self.keys {
            if *usage != 0 && !usages.contains(usage) {
                usages.push(*usage);
            }
        }
        usages
    }

    fn light(&self, profile: u8, look: Look) -> Option<Light> {
        let (period_ms, brightness) = (4000, 100);
        let colour = look.colours[0];
        let is_plain = !look.any_colour;
        Some(match look.effect {
            _ if look.brightness == 0 => Light::Off,
            KEY_BY_KEY => {
                let (everywhere, keys) = self.paint(profile);
                Light::Colours { everywhere, keys }
            }
            CYCLE => Light::Cycle { period_ms, brightness },
            WAVE => Light::Wave {
                period_ms,
                brightness,
                direction: Direction::Right,
            },
            STEADY if is_plain => Light::Colours {
                everywhere: colour,
                keys: Vec::new(),
            },
            BREATHING if is_plain => Light::Breathing {
                colour,
                period_ms,
                brightness,
            },
            REACTIVE if is_plain => Light::Reactive { colour },
            STARS if is_plain => Light::Starlight { colour },
            _ => return None,
        })
    }

    fn jobs(&self, profile: u8) -> Vec<(u8, Remap)> {
        let given = self.given.get(&(profile, KEYS)).map_or(&[][..], Vec::as_slice);
        let jobs = given.chunks_exact(5);
        jobs.filter_map(|job| Some((job[0], from_kept(job[1..].try_into().ok()?)?)))
            .collect()
    }

    fn send_job(&mut self, usage: u8, job: Remap) -> Result<(), Error> {
        let cannot = || refused("this keyboard cannot do that with a key");
        let key = code_of(usage).ok_or_else(cannot)?;
        if let Some(code) = code_of_job(job) {
            let [low, high] = code.to_le_bytes();
            self.send(&[WRITE, 0x20, key, 0, low, high])?;
            return self.send(&KEEP);
        }
        let together = codes_together(job).filter(|codes| codes.len() > 1).ok_or_else(cannot)?;
        // Pressed in order, let go the other way round, then the end.
        let mut steps: Vec<[u8; 4]> = together.iter().map(|code| [*code, 2, 0, 0]).collect();
        steps.extend(together.iter().rev().map(|code| [*code, 1, 0, 0]));
        steps.push([0xFF, 0, 0, 0]);
        self.send(&[WRITE, 0x18, 2, 0, key])?;
        for (n, part) in steps.chunks(STEPS).enumerate() {
            let mut request = vec![0x53, key, part.len() as u8, u8::from(n > 0)];
            request.extend(part.as_flattened());
            self.send(&request)?;
        }
        self.send(&KEEP)
    }

    /// Does this change, and forgets it when the keyboard did not take it.
    fn given_once(&mut self, change: impl FnOnce(&mut Self) -> Result<(), Error>) -> Result<(), Error> {
        let before = self.given.clone();
        let done = change(self);
        if done.is_err() {
            self.given = before;
        }
        done
    }
}

/// Behind its receiver, a keyboard that sleeps refuses everything.
fn asleep(error: Error) -> Error {
    match error {
        Error::Refused(_) => silence(),
        error => error,
    }
}

fn colour_option(n: usize, colour: Rgb) -> DeviceOption {
    let [off, fixed] = [LedEffect::Off, LedEffect::Fixed { color: colour }];
    let id = |effect: LedEffect| u16::from(effect.encode()[0]);
    // The first is always there.
    let (ids, value) = match (n, colour) {
        (0, _) => (vec![id(fixed)], fixed),
        (_, BLACK) => (vec![id(off), id(fixed)], off),
        _ => (vec![id(off), id(fixed)], fixed),
    };
    DeviceOption::new(COLOURS[n], OptionKind::Light(ids), OptionValue::Light(value))
}

/// `look` once it shows this light; with the colours of its keys, if they have their own.
fn as_light(mut look: Look, light: &Light) -> Result<(Look, Option<Vec<u8>>), Error> {
    let mut paint = None;
    let (effect, colour) = match light {
        Light::Off => {
            look.brightness = 0;
            return Ok((look, None));
        }
        Light::Colours { everywhere, keys } if keys.is_empty() => (STEADY, Some(*everywhere)),
        Light::Colours { everywhere, keys } => {
            let bytes = |(key, colour): (u8, Rgb)| {
                let [red, green, blue] = colour.to_bytes();
                [key, red, green, blue]
            };
            let every = keys.iter().filter(|(_, colour)| colour != everywhere).copied();
            paint = Some(std::iter::once((0, *everywhere)).chain(every).flat_map(bytes).collect());
            (KEY_BY_KEY, None)
        }
        Light::Breathing { colour, .. } => (BREATHING, Some(*colour)),
        Light::Cycle { .. } => (CYCLE, None),
        Light::Wave { .. } => (WAVE, None),
        Light::Reactive { colour } => (REACTIVE, Some(*colour)),
        Light::Starlight { colour } => (STARS, Some(*colour)),
        Light::Ripple { .. } | Light::Painted { .. } => return Err(refused("the keyboard cannot show this light")),
    };
    look.effect = effect;
    if look.brightness == 0 {
        look.brightness = 100;
    }
    if let Some(colour) = colour {
        look.colours[0] = colour;
        look.any_colour = false;
        // Black means any colour to the keyboard: off is what looks the same.
        if colour == BLACK {
            look.brightness = 0;
        }
    }
    Ok((look, paint))
}

impl<T: Transport + Send> KeptKeyboard for Asus<T> {
    fn maker(&self) -> &'static str {
        MAKER
    }

    fn name(&self) -> &str {
        self.model.name
    }

    fn serial(&self) -> Option<&str> {
        None
    }

    fn firmware(&self) -> Option<&str> {
        None
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let Some(place) = self.model.battery else {
            return Ok(None);
        };
        let answer = self.channel.ask(&[READ, 1], 2).map_err(asleep)?;
        let (Some(&percent), Some(&charging)) = (answer.get(place), answer.get(8)) else {
            return Err(Error::Malformed("a battery without its charge"));
        };
        Ok(Some(BatteryStatus {
            feature: 0,
            level: match percent {
                0..=100 => BatteryLevel::Percent(percent),
                _ => BatteryLevel::Unknown,
            },
            charging: match charging {
                1 if percent == 100 => Charging::Full,
                1 => Charging::Charging,
                _ => Charging::Discharging,
            },
            raw: [percent, charging, 0, 0],
        }))
    }

    fn given(&self) -> Option<Image> {
        let pieces = self.given.iter();
        let pieces = pieces.map(|(&(profile, what), bytes)| (u32::from(profile) << 8 | u32::from(what), bytes.clone()));
        Some(Image {
            pieces: pieces.collect(),
        })
    }

    fn recall(&mut self, given: Image) {
        for (place, bytes) in given.pieces {
            let [_, _, profile, what] = place.to_be_bytes();
            let is_right = match (profile, what) {
                (1..=PROFILES, LOOK) => {
                    Look::from_bytes(&bytes).is_some_and(|look| self.effects().contains(&look.effect))
                }
                (1..=PROFILES, PAINT) => bytes.len() % 4 == 0,
                (1..=PROFILES, KEYS) => bytes.len() % 5 == 0,
                LOW | SCREEN_ON | SCREEN_LEVEL => bytes.len() == 1 && bytes[0] <= 100,
                _ => false,
            };
            if is_right {
                self.given.insert((profile, what), bytes);
            }
        }
    }

    fn guesses(&self) -> Vec<String> {
        let mut guesses = Vec::new();
        let mut unknown = |place: Place, ids: &[&str]| {
            if !self.given.contains_key(&place) {
                guesses.extend(ids.iter().map(|id| (*id).to_owned()));
            }
        };
        if !(1..=PROFILES).any(|profile| self.given.contains_key(&(profile, LOOK))) {
            unknown((1, LOOK), &[BRIGHTNESS, SPEED, RAINBOW_LIGHT]);
            unknown((1, LOOK), &COLOURS);
        }
        if self.model.battery.is_some() {
            unknown(LOW, &[LOW_BATTERY]);
        }
        if self.model.screen != Screen::None {
            unknown(SCREEN_ON, &[SCREEN]);
            unknown(SCREEN_LEVEL, &[SCREEN_BRIGHTNESS]);
        }
        guesses
    }

    fn read(&mut self) -> Result<Shown, Error> {
        let told = self.told()?;
        let profile = told.profile.unwrap_or(1);
        let look = self.look(profile, told.effect);
        if look.effect == KEY_BY_KEY && told.effect != BY_A_PROGRAM {
            self.show_keys(profile, look.brightness)?;
        }
        let jobs = self.jobs(profile);
        let job = |usage: u8| jobs.iter().find(|(key, _)| *key == usage).map(|(_, job)| *job);
        Ok(Shown {
            options: self.options(&told),
            lights: Some(self.lights()),
            light: self.light(profile, look),
            jobs: self
                .usages()
                .into_iter()
                .map(|usage| KeyJob {
                    layer: Layer::Alone,
                    key: number_of(usage),
                    job: job(usage).map_or(Job::Own, Job::Other),
                })
                .collect(),
            ..Shown::default()
        })
    }

    fn set_option(&mut self, id: &str, value: OptionValue) -> Result<(), Error> {
        let told = self.told()?;
        let options = self.options(&told);
        let profile = told.profile.unwrap_or(1);
        let mut look = self.look(profile, told.effect);
        if let Some(n) = COLOURS.iter().position(|known| *known == id) {
            let option = options.iter().find(|option| option.id == id);
            if !option.is_some_and(|option| option.accepts(value)) {
                return Err(refused("the keyboard does not take this colour now"));
            }
            look.colours[n] = match value {
                OptionValue::Light(LedEffect::Fixed { color }) => color,
                _ => BLACK,
            };
            return self.given_once(|keyboard| keyboard.show(profile, look));
        }
        let number = accepted(&options, id, value)?;
        let small = u8::try_from(number).unwrap_or_default();
        self.given_once(|keyboard| {
            match id {
                PROFILE => return keyboard.send(&[WRITE, 0, 0, 0, small - 1]),
                LIGHT_EFFECT => {
                    look.effect = u8::try_from(number - FIRST_EFFECT).unwrap_or(STEADY);
                    if look.effect == KEY_BY_KEY && !keyboard.given.contains_key(&(profile, PAINT)) {
                        let [red, green, blue] = look.colours[0].to_bytes();
                        keyboard.given.insert((profile, PAINT), vec![0, red, green, blue]);
                    }
                }
                BRIGHTNESS => look.brightness = small,
                SPEED => look.pace = small / 50,
                RAINBOW_LIGHT => look.any_colour = number == 1,
                AUTO_SLEEP => {
                    let code = SLEEPS.iter().find(|(_, seconds)| *seconds == number);
                    let (code, _) = code.ok_or_else(|| refused("no such delay"))?;
                    return keyboard.send(&[WRITE, 0x38, 0, 0, *code]);
                }
                LOW_BATTERY => {
                    keyboard.given.insert(LOW, vec![small]);
                    return keyboard.send(&[WRITE, 0x37, 0, 0, small]);
                }
                SCREEN => {
                    keyboard.given.insert(SCREEN_ON, vec![small]);
                    return keyboard.send(&[0x69, 0, 0, 0, small]);
                }
                SCREEN_BRIGHTNESS => {
                    keyboard.given.insert(SCREEN_LEVEL, vec![small]);
                    return keyboard.send(&[0x68, 0, 0, 0, small]);
                }
                SCREEN_ANIMATION => {
                    keyboard.send(&[0x61, 0, 0, 0, small - 1])?;
                    return match keyboard.model.screen {
                        Screen::Colour => keyboard.send(&[0x6A, 1, 0, 0, 0]),
                        _ => Ok(()),
                    };
                }
                _ => return Err(refused("this keyboard has no such setting")),
            }
            keyboard.show(profile, look)
        })
    }

    fn set_depths(&mut self, _wanted: Option<&[KeyDepth]>) -> Result<(), Error> {
        Err(refused(
            "the depth of this keyboard's keys cannot be changed from Rigsapp",
        ))
    }

    fn set_light(&mut self, light: &Light) -> Result<(), Error> {
        if !self.lights().accepts(light) {
            return Err(refused("the keyboard cannot show this light"));
        }
        let told = self.told()?;
        let profile = told.profile.unwrap_or(1);
        let (look, paint) = as_light(self.look(profile, told.effect), light)?;
        self.given_once(|keyboard| {
            if let Some(paint) = paint {
                keyboard.given.insert((profile, PAINT), paint);
            }
            keyboard.show(profile, look)
        })
    }

    fn live(&self) -> Option<Live> {
        // By radio, pictures would cost it its battery.
        let live = if self.is_by_zones() || self.by_radio {
            Live::by_itself(self.lights())
        } else {
            Live::drawn(self.usages().into_iter().map(number_of).collect(), 100)
        };
        Some(Live {
            hides_own: true,
            // What it never told cannot be given back.
            may_stay: true,
            ..live
        })
    }

    fn own_light(&mut self) -> Result<Image, Error> {
        let told = self.told()?;
        Ok(Image {
            pieces: vec![(0, vec![told.profile.unwrap_or(1), told.effect])],
        })
    }

    fn show_live(&mut self, light: &Light, picture: &[(u8, Rgb)], before: &[(u8, Rgb)]) -> Result<(), Error> {
        if self.is_by_zones() || self.by_radio {
            if !self.lights().accepts(light) {
                return Err(refused("the keyboard cannot show this light"));
            }
            let (look, _) = as_light(Look::NEW, light)?;
            return self.show_once(1, look);
        }
        let mut lights = Vec::new();
        let mut last = 0;
        for (light, usage) in &self.keys {
            // A light under no key goes with the one before.
            if *usage != 0 {
                last = number_of(*usage);
            }
            let colour = colour_in(picture, last);
            if let Some(colour) = colour.filter(|_| colour != colour_in(before, last)) {
                let [red, green, blue] = colour.to_bytes();
                lights.push([*light, red, green, blue]);
            }
        }
        self.give_colours(&lights)
    }

    fn take_back(&mut self, own: &Image) -> Result<(), Error> {
        let Some(&[profile, effect]) = own.pieces.first().map(|(_, bytes)| bytes.as_slice()) else {
            return Ok(());
        };
        let look = self.look(profile, effect);
        self.show_once(profile, look)
    }

    fn remap(&mut self, layer: Layer, number: u8, to: Option<Remap>) -> Result<(), Error> {
        let usage = self.usages().into_iter().find(|usage| number_of(*usage) == number);
        let usage = usage
            .filter(|_| layer == Layer::Alone)
            .ok_or_else(|| refused("this key cannot be changed from Rigsapp"))?;
        let profile = self.told()?.profile.unwrap_or(1);
        self.send_job(usage, to.unwrap_or(Remap::Key { usage, modifiers: 0 }))?;
        let mut jobs = self.jobs(profile);
        jobs.retain(|(key, _)| *key != usage);
        jobs.extend(to.map(|to| (usage, to)));
        let bytes = jobs.into_iter().filter_map(|(key, job)| {
            let [a, b, c, d] = kept(job)?;
            Some([key, a, b, c, d])
        });
        self.given.insert((profile, KEYS), bytes.flatten().collect());
        Ok(())
    }

    fn read_image(&mut self) -> Result<Image, Error> {
        Err(refused("this keyboard never tells how it is set"))
    }

    fn put_back(&mut self, _image: &Image) -> Result<usize, Error> {
        Err(refused("there is no copy of what this keyboard holds"))
    }
}

#[cfg(test)]
mod tests;
