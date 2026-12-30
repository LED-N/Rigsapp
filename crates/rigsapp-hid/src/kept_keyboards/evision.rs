//! Redragon's keyboards with an EVision chip: K552, K550, K556, K582, K587 and K589.
//!
//! A request is 64 bytes: `[4, sum, sum, command, size, place, place, 0, data…]`, and the answer is
//! laid out the same way. The keyboard holds three profiles, each with its effect and its
//! frequency, and the colours of the LEDs one by one.
//!
//! The chip is in keyboards of other brands, under other USB numbers, which Rigsapp leaves alone.
//! Which LED is under which key is only known for the K552: the others get one colour for all.
//!
//! Left out: what the keys do (its table is not understood) and macros.

use std::time::Duration;

use super::{BRIGHTNESS, KeptKeyboard, PROFILE, Shown, accepted, mostly, not_kept, refused};
use crate::color::Rgb;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::logitech_hidpp20::{Direction, Error, Light, LightKind, Lights};
use crate::razer::KeyDepth;
use crate::razer::keys::number_of;
use crate::small_makers::{Image, silence};
use crate::transport::Transport;

pub const MAKER: &str = "Redragon";
pub const VENDOR: u16 = 0x0C45;
pub const USAGE_PAGE: u16 = 0xFF1C;
pub const REPORT: u8 = 4;
const LEN: usize = 64;
const HEADER: usize = 8;
const TIMEOUT: Duration = Duration::from_millis(500);

const BEGIN: u8 = 0x01;
const END: u8 = 0x02;
const READ_WHOLE: u8 = 0x03;
const WRITE_WHOLE: u8 = 0x04;
const READ_PROFILE: u8 = 0x05;
const WRITE_PROFILE: u8 = 0x06;
const READ_COLOURS: u8 = 0x10;
const WRITE_COLOURS: u8 = 0x11;

/// The settings of the whole keyboard; only the profile in them is understood.
const WHOLE_LEN: u8 = 0x2C;
const CHOSEN: usize = 10;
const PROFILES: u8 = 3;
const PROFILE_LEN: u8 = 0x2A;
/// The most colour bytes of a request: whole LEDs.
const COLOURS_AT_ONCE: usize = 0x36;
const COLOURS_STEP: u16 = 0x200;
const LEDS: usize = 126;

const MODE: usize = 0;
const LEVEL: usize = 1;
const PACE: usize = 2;
const TURN: usize = 3;
const RAINBOW: usize = 4;
const COLOUR: usize = 5;
const RATE: usize = 0x0F;
const BRIGHTEST: u8 = 4;
/// The bigger, the slower.
const SLOWEST: u8 = 4;
const RATES: [i32; 4] = [125, 250, 500, 1000];

const WAVE: u8 = 0x02;
const SPECTRUM: u8 = 0x04;
const BREATHING: u8 = 0x05;
const STEADY: u8 = 0x06;
const REACTIVE: u8 = 0x07;
const RIPPLE: u8 = 0x08;
const STARS: u8 = 0x0A;
const OFF: u8 = 0x13;
const KEY_BY_KEY: u8 = 0x14;
/// Those of the documentation, but for the one that takes four colours only.
const EFFECTS: [u8; 19] = [
    OFF, STEADY, BREATHING, SPECTRUM, 0x01, WAVE, 0x03, REACTIVE, RIPPLE, 0x09, STARS, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F,
    0x10, 0x12, KEY_BY_KEY,
];

const LIGHT_EFFECT: &str = "light-effect";
const SPEED: &str = "light-speed";
const RAINBOW_LIGHT: &str = "rainbow-light";
const REPORT_RATE: &str = "report-rate";
/// The effects of [`LIGHT_EFFECT`] are numbered from here: other keyboards have other lists.
const FIRST_EFFECT: i32 = 200;

/// The places of an [`Image`]: the profile in use, then a profile's settings and its colours.
const CHOSEN_PLACE: u32 = 0;
const PROFILE_PLACE: u32 = 0x100;
const COLOURS_PLACE: u32 = 0x200;

/// `(LED, HID usage)` of the K552.
const K552: [(u8, u8); 87] = [
    (1, 0x29),
    (2, 0x3A),
    (3, 0x3B),
    (4, 0x3C),
    (5, 0x3D),
    (6, 0x3E),
    (7, 0x3F),
    (8, 0x40),
    (9, 0x41),
    (10, 0x42),
    (11, 0x43),
    (12, 0x44),
    (13, 0x45),
    (18, 0x35),
    (19, 0x1E),
    (20, 0x1F),
    (21, 0x20),
    (22, 0x21),
    (23, 0x22),
    (24, 0x23),
    (25, 0x24),
    (26, 0x25),
    (27, 0x26),
    (28, 0x27),
    (29, 0x2D),
    (30, 0x2E),
    (35, 0x2B),
    (36, 0x14),
    (37, 0x1A),
    (38, 0x08),
    (39, 0x15),
    (40, 0x17),
    (41, 0x1C),
    (42, 0x18),
    (43, 0x0C),
    (44, 0x12),
    (45, 0x13),
    (46, 0x2F),
    (47, 0x30),
    (52, 0x39),
    (53, 0x04),
    (54, 0x16),
    (55, 0x07),
    (56, 0x09),
    (57, 0x0A),
    (58, 0x0B),
    (59, 0x0D),
    (60, 0x0E),
    (61, 0x0F),
    (62, 0x33),
    (63, 0x34),
    (64, 0x31),
    (69, 0xE1),
    (70, 0x1D),
    (71, 0x1B),
    (72, 0x06),
    (73, 0x19),
    (74, 0x05),
    (75, 0x11),
    (76, 0x10),
    (77, 0x36),
    (78, 0x37),
    (79, 0x38),
    (80, 0xE5),
    (81, 0x28),
    (86, 0xE0),
    (87, 0xE3),
    (88, 0xE2),
    (89, 0x2C),
    (90, 0xE6),
    (92, 0x65),
    (93, 0xE4),
    (94, 0x50),
    (95, 0x51),
    (96, 0x52),
    (97, 0x4F),
    (98, 0x2A),
    (106, 0x46),
    (107, 0x47),
    (108, 0x48),
    (110, 0x49),
    (111, 0x4A),
    (112, 0x4B),
    (113, 0x4C),
    (114, 0x4D),
    (115, 0x4E),
    // Fn has no number of its own: it takes the colour of all.
    (91, 0),
];

/// One number may stand for several keyboards: it does not say which.
pub fn name(product: u16) -> Option<&'static str> {
    match product {
        0x5104 => Some("K552"),
        0x5204 => Some("K550"),
        0x5004 => Some("K556/K582/K587/K589"),
        _ => None,
    }
}

/// Whether Rigsapp may send this request.
fn allowed(command: u8, size: usize, place: u16) -> bool {
    let end = usize::from(place) + size;
    match command {
        BEGIN | END => end == 0,
        READ_WHOLE | WRITE_WHOLE => (size, place) == (usize::from(WHOLE_LEN), 0),
        READ_PROFILE | WRITE_PROFILE => size > 0 && end <= usize::from(PROFILES * PROFILE_LEN),
        READ_COLOURS | WRITE_COLOURS => size > 0 && end <= usize::from(COLOURS_STEP) * usize::from(PROFILES),
        _ => false,
    }
}

pub struct EVision<T> {
    transport: T,
    name: &'static str,
    /// Empty when their places are not known.
    keys: &'static [(u8, u8)],
}

impl<T: Transport + Send> EVision<T> {
    pub fn connect(transport: T, product: u16) -> Result<Self, Error> {
        let name = name(product).ok_or_else(|| refused("this keyboard is not one Rigsapp knows"))?;
        let mut keyboard = Self {
            transport,
            name,
            keys: if name == "K552" { &K552 } else { &[] },
        };
        keyboard.whole()?;
        Ok(keyboard)
    }

    fn ask(&mut self, command: u8, size: usize, place: u16, data: &[u8]) -> Result<Vec<u8>, Error> {
        if !allowed(command, size, place) || HEADER + size > LEN {
            return Err(refused(format!("request {command:02X} is not one Rigsapp may send")));
        }
        while self.transport.read(Duration::ZERO)?.is_some() {}
        let [low, high] = place.to_le_bytes();
        let size_byte = u8::try_from(size).unwrap_or_default();
        let mut report = vec![REPORT, 0, 0, command, size_byte, low, high, 0];
        report.extend(data);
        report.resize(LEN, 0);
        let sum: u16 = report[3..].iter().map(|byte| u16::from(*byte)).sum();
        report[1..3].copy_from_slice(&sum.to_le_bytes());
        self.transport.write(&report)?;
        for _ in 0..32 {
            let Some(answer) = self.transport.read(TIMEOUT)? else {
                return Err(silence());
            };
            if answer.len() >= HEADER + size && answer[0] == REPORT && answer[3] == command {
                return Ok(answer[HEADER..HEADER + size].to_vec());
            }
        }
        Err(silence())
    }

    fn whole(&mut self) -> Result<Vec<u8>, Error> {
        let whole = self.ask(READ_WHOLE, usize::from(WHOLE_LEN), 0, &[])?;
        if whole[..2] != [0x55, 0xAA] || whole[CHOSEN] >= PROFILES {
            return Err(Error::Malformed("these are not the settings of such a keyboard"));
        }
        Ok(whole)
    }

    fn profile(&mut self) -> Result<u8, Error> {
        Ok(self.whole()?[CHOSEN])
    }

    fn settings(&mut self, profile: u8) -> Result<Vec<u8>, Error> {
        self.ask(
            READ_PROFILE,
            usize::from(PROFILE_LEN),
            u16::from(profile * PROFILE_LEN),
            &[],
        )
    }

    fn colours(&mut self, profile: u8) -> Result<Vec<u8>, Error> {
        let mut colours = Vec::new();
        while colours.len() < 3 * LEDS {
            let part = (3 * LEDS - colours.len()).min(COLOURS_AT_ONCE);
            let place = colours_at(profile, colours.len());
            colours.extend(self.ask(READ_COLOURS, part, place, &[])?);
        }
        Ok(colours)
    }

    /// Writes are between a beginning and an end, even when one of them fails.
    fn written(&mut self, write: impl FnOnce(&mut Self) -> Result<(), Error>) -> Result<(), Error> {
        self.ask(BEGIN, 0, 0, &[])?;
        let written = write(self);
        self.ask(END, 0, 0, &[])?;
        written
    }

    fn write_profile(&mut self, profile: u8) -> Result<bool, Error> {
        let mut whole = self.whole()?;
        if whole[CHOSEN] == profile {
            return Ok(false);
        }
        if profile >= PROFILES {
            return Err(refused("the keyboard has no such profile"));
        }
        whole[CHOSEN] = profile;
        self.written(|keyboard| keyboard.ask(WRITE_WHOLE, whole.len(), 0, &whole).map(drop))?;
        if self.whole()? != whole {
            return Err(refused("the keyboard stayed on its profile"));
        }
        Ok(true)
    }

    fn write_settings(&mut self, profile: u8, wanted: &[u8]) -> Result<bool, Error> {
        let before = self.settings(profile)?;
        let differs = |(before, after): (&u8, &u8)| before != after;
        let Some(first) = before.iter().zip(wanted).position(differs) else {
            return Ok(false);
        };
        let last = before.iter().zip(wanted).rposition(differs).unwrap_or(first);
        let place = usize::from(profile * PROFILE_LEN) + first;
        let place = u16::try_from(place).unwrap_or_default();
        let part = &wanted[first..=last];
        self.written(|keyboard| keyboard.ask(WRITE_PROFILE, part.len(), place, part).map(drop))?;
        if self.settings(profile)? != wanted {
            return Err(not_kept("the change"));
        }
        Ok(true)
    }

    fn write_colours(&mut self, profile: u8, wanted: &[u8]) -> Result<bool, Error> {
        let before = self.colours(profile)?;
        if before == wanted {
            return Ok(false);
        }
        self.written(|keyboard| {
            let parts = before.chunks(COLOURS_AT_ONCE).zip(wanted.chunks(COLOURS_AT_ONCE));
            for (n, (before, after)) in parts.enumerate() {
                if before != after {
                    let place = colours_at(profile, n * COLOURS_AT_ONCE);
                    keyboard.ask(WRITE_COLOURS, after.len(), place, after)?;
                }
            }
            Ok(())
        })?;
        if self.colours(profile)? != wanted {
            return Err(not_kept("the colours"));
        }
        Ok(true)
    }

    fn options(profile: u8, settings: &[u8]) -> Vec<DeviceOption> {
        let mode = settings[MODE];
        let mut options = vec![DeviceOption::choice(PROFILE, [1, 2, 3], i32::from(profile) + 1)];
        let shown = FIRST_EFFECT + i32::from(mode);
        let mut effects: Vec<i32> = EFFECTS.map(|effect| FIRST_EFFECT + i32::from(effect)).to_vec();
        if !effects.contains(&shown) {
            effects.push(shown);
        }
        options.push(DeviceOption::choice(LIGHT_EFFECT, effects, shown));
        if mode != OFF {
            let level = i32::from(settings[LEVEL].min(BRIGHTEST));
            options.push(DeviceOption::range(BRIGHTNESS, (0, i32::from(BRIGHTEST), 1), level));
        }
        if ![OFF, STEADY, KEY_BY_KEY].contains(&mode) {
            let speed = 25 * i32::from(SLOWEST - settings[PACE].min(SLOWEST));
            options.push(DeviceOption::range(SPEED, (0, 100, 25), speed));
        }
        if ![OFF, SPECTRUM, KEY_BY_KEY].contains(&mode) {
            options.push(DeviceOption::switch(RAINBOW_LIGHT, settings[RAINBOW] != 0));
        }
        if let Some(rate) = RATES.get(usize::from(settings[RATE])) {
            options.push(DeviceOption::choice(REPORT_RATE, RATES, *rate));
        }
        options
    }

    fn lights(&self) -> Lights {
        let keys = self.keys.iter().filter(|(_, usage)| *usage != 0);
        Lights::of_kinds(
            &[
                LightKind::Off,
                LightKind::Colours,
                LightKind::Breathing,
                LightKind::Cycle,
                LightKind::Wave,
                LightKind::Ripple,
                LightKind::Reactive,
                LightKind::Starlight,
            ],
            keys.map(|(_, usage)| number_of(*usage)).collect(),
        )
    }

    fn light(&mut self, profile: u8, settings: &[u8]) -> Result<Option<Light>, Error> {
        let colour = Rgb::new(settings[COLOUR], settings[COLOUR + 1], settings[COLOUR + 2]);
        let rainbow = settings[RAINBOW] != 0;
        // These have no duration nor brightness of their own here.
        let (period_ms, brightness) = (4000, 100);
        Ok(match settings[MODE] {
            OFF => Some(Light::Off),
            SPECTRUM => Some(Light::Cycle { period_ms, brightness }),
            KEY_BY_KEY if !self.keys.is_empty() => {
                let colours = self.colours(profile)?;
                let of_keys = self.keys.iter().filter(|(_, usage)| *usage != 0).map(|(led, usage)| {
                    let at = 3 * usize::from(*led);
                    (
                        number_of(*usage),
                        Rgb::new(colours[at], colours[at + 1], colours[at + 2]),
                    )
                });
                let (everywhere, keys) = mostly(of_keys.collect());
                Some(Light::Colours { everywhere, keys })
            }
            WAVE if rainbow => Some(Light::Wave {
                period_ms,
                brightness,
                direction: if settings[TURN] == 0 {
                    Direction::Right
                } else {
                    Direction::Left
                },
            }),
            _ if rainbow => None,
            STEADY => Some(Light::Colours {
                everywhere: colour,
                keys: Vec::new(),
            }),
            BREATHING => Some(Light::Breathing {
                colour,
                period_ms,
                brightness,
            }),
            REACTIVE => Some(Light::Reactive { colour }),
            RIPPLE => Some(Light::Ripple { colour }),
            STARS => Some(Light::Starlight { colour }),
            _ => None,
        })
    }
}

fn colours_at(profile: u8, at: usize) -> u16 {
    COLOURS_STEP * u16::from(profile) + u16::try_from(at).unwrap_or_default()
}

impl<T: Transport + Send> KeptKeyboard for EVision<T> {
    fn maker(&self) -> &'static str {
        MAKER
    }

    fn name(&self) -> &str {
        self.name
    }

    fn serial(&self) -> Option<&str> {
        None
    }

    fn firmware(&self) -> Option<&str> {
        None
    }

    fn read(&mut self) -> Result<Shown, Error> {
        let profile = self.profile()?;
        let settings = self.settings(profile)?;
        Ok(Shown {
            options: Self::options(profile, &settings),
            lights: Some(self.lights()),
            light: self.light(profile, &settings)?,
            ..Shown::default()
        })
    }

    fn set_option(&mut self, id: &str, value: OptionValue) -> Result<(), Error> {
        let profile = self.profile()?;
        let mut settings = self.settings(profile)?;
        let number = accepted(&Self::options(profile, &settings), id, value)?;
        let small = u8::try_from(number).unwrap_or_default();
        match id {
            PROFILE => return self.write_profile(small - 1).map(drop),
            LIGHT_EFFECT => settings[MODE] = u8::try_from(number - FIRST_EFFECT).unwrap_or(STEADY),
            BRIGHTNESS => settings[LEVEL] = small,
            SPEED => settings[PACE] = SLOWEST - small / 25,
            RAINBOW_LIGHT => settings[RAINBOW] = small,
            REPORT_RATE => {
                let rate = (0u8..).zip(RATES).find(|(_, rate)| *rate == number);
                settings[RATE] = rate.map_or(settings[RATE], |(code, _)| code);
            }
            _ => return Err(refused(format!("this keyboard has no setting \"{id}\""))),
        }
        self.write_settings(profile, &settings)?;
        Ok(())
    }

    fn set_depths(&mut self, _wanted: Option<&[KeyDepth]>) -> Result<(), Error> {
        Err(refused("this keyboard's keys have no depth to set"))
    }

    fn set_light(&mut self, light: &Light) -> Result<(), Error> {
        if !self.lights().accepts(light) {
            return Err(refused("the keyboard cannot show this light"));
        }
        let profile = self.profile()?;
        let mut settings = self.settings(profile)?;
        let (mode, colour) = match light {
            Light::Off => (OFF, None),
            Light::Colours { everywhere, keys } if keys.is_empty() => (STEADY, Some(*everywhere)),
            Light::Colours { everywhere, keys } => {
                let mut colours = self.colours(profile)?;
                for &(led, usage) in self.keys {
                    let own = keys
                        .iter()
                        .rev()
                        .find(|(key, _)| usage != 0 && *key == number_of(usage));
                    let colour = own.map_or(*everywhere, |(_, colour)| *colour);
                    colours[3 * usize::from(led)..][..3].copy_from_slice(&colour.to_bytes());
                }
                self.write_colours(profile, &colours)?;
                (KEY_BY_KEY, None)
            }
            Light::Breathing { colour, .. } => (BREATHING, Some(*colour)),
            Light::Cycle { .. } => (SPECTRUM, None),
            Light::Wave { direction, .. } => {
                settings[RAINBOW] = 1;
                settings[TURN] = u8::from(*direction == Direction::Left);
                (WAVE, None)
            }
            Light::Ripple { colour } => (RIPPLE, Some(*colour)),
            Light::Reactive { colour } => (REACTIVE, Some(*colour)),
            Light::Starlight { colour } => (STARS, Some(*colour)),
            Light::Painted { .. } => return Err(refused("the keyboard cannot show this light")),
        };
        settings[MODE] = mode;
        if let Some(colour) = colour {
            settings[RAINBOW] = 0;
            settings[COLOUR..COLOUR + 3].copy_from_slice(&colour.to_bytes());
        }
        if mode != OFF && settings[LEVEL] == 0 {
            settings[LEVEL] = BRIGHTEST;
        }
        self.write_settings(profile, &settings)?;
        Ok(())
    }

    fn read_image(&mut self) -> Result<Image, Error> {
        let mut pieces = vec![(CHOSEN_PLACE, vec![self.profile()?])];
        for profile in 0..PROFILES {
            pieces.push((PROFILE_PLACE + u32::from(profile), self.settings(profile)?));
            pieces.push((COLOURS_PLACE + u32::from(profile), self.colours(profile)?));
        }
        Ok(Image { pieces })
    }

    fn put_back(&mut self, image: &Image) -> Result<usize, Error> {
        let expected = |(place, bytes): &(u32, Vec<u8>)| {
            let len = match place & 0xFF00 {
                CHOSEN_PLACE => 1,
                PROFILE_PLACE => usize::from(PROFILE_LEN),
                COLOURS_PLACE => 3 * LEDS,
                _ => return false,
            };
            bytes.len() == len && place & 0xFF < u32::from(PROFILES)
        };
        if !image.pieces.iter().all(expected) {
            return Err(refused("this backup is not from this model"));
        }
        let mut changed = 0;
        // The profile in use last: the keyboard shows it at once.
        for (place, bytes) in image.pieces.iter().rev() {
            let profile = place.to_le_bytes()[0];
            changed += usize::from(match place & 0xFF00 {
                PROFILE_PLACE => self.write_settings(profile, bytes)?,
                COLOURS_PLACE => self.write_colours(profile, bytes)?,
                _ => self.write_profile(bytes[0])?,
            });
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Answering;

    struct Fake {
        whole: Vec<u8>,
        profiles: Vec<u8>,
        colours: Vec<u8>,
        open: bool,
        writes: usize,
    }

    fn answer(state: &mut Fake, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (LEN, REPORT));
        let sum: u16 = report[3..].iter().map(|byte| u16::from(*byte)).sum();
        assert_eq!(report[1..3], sum.to_le_bytes());
        let (size, at) = (
            usize::from(report[4]),
            usize::from(u16::from_le_bytes([report[5], report[6]])),
        );
        let mut answer = report.to_vec();
        let (held, writes) = match report[3] {
            BEGIN | END => {
                state.open = report[3] == BEGIN;
                return Some(answer);
            }
            READ_WHOLE => (&mut state.whole, false),
            WRITE_WHOLE => (&mut state.whole, true),
            READ_PROFILE => (&mut state.profiles, false),
            WRITE_PROFILE => (&mut state.profiles, true),
            READ_COLOURS => (&mut state.colours, false),
            WRITE_COLOURS => (&mut state.colours, true),
            other => panic!("command {other:02X}"),
        };
        if writes {
            assert!(state.open);
            state.writes += 1;
            held[at..at + size].copy_from_slice(&report[HEADER..HEADER + size]);
        } else {
            answer[HEADER..HEADER + size].copy_from_slice(&held[at..at + size]);
        }
        Some(answer)
    }

    fn open(product: u16) -> (EVision<Answering<Fake>>, Answering<Fake>) {
        let mut whole = vec![0; usize::from(WHOLE_LEN)];
        whole[..12].copy_from_slice(&[0x55, 0xAA, 0xFF, 2, 0x45, 0x0C, 0x2F, 0x65, 3, 1, 1, 8]);
        let mut profile = vec![0; usize::from(PROFILE_LEN)];
        profile[..8].copy_from_slice(&[STEADY, 4, 2, 0, 0, 255, 0, 0]);
        profile[RATE] = 3;
        let fake = Answering::new(
            Fake {
                whole,
                profiles: profile.repeat(3),
                colours: vec![0; 0x600],
                open: false,
                writes: 0,
            },
            answer,
        );
        (EVision::connect(fake.clone(), product).unwrap(), fake)
    }

    fn value(keyboard: &mut EVision<Answering<Fake>>, id: &str) -> Option<i32> {
        let shown = keyboard.read().unwrap();
        shown.options.iter().find(|option| option.id == id)?.value.number()
    }

    #[test]
    fn only_these_requests_are_sent() {
        let sent: Vec<u8> = (0..=0xFF)
            .filter(|command| [0, 1, 0x2C].iter().any(|size| allowed(*command, *size, 0)))
            .collect();
        assert_eq!(sent, [1, 2, 3, 4, 5, 6, 0x10, 0x11]);
        // The end of the profiles, and what comes after.
        assert!(allowed(WRITE_PROFILE, 1, 125) && !allowed(WRITE_PROFILE, 2, 125));
        assert!(!allowed(WRITE_WHOLE, 1, 0));
    }

    #[test]
    fn no_led_nor_key_comes_twice() {
        for (at, key) in K552.iter().enumerate() {
            assert!(!K552[..at].iter().any(|other| other.0 == key.0 || other.1 == key.1));
        }
    }

    #[test]
    fn a_k552_keeps_its_settings_by_profile() {
        let (mut keyboard, fake) = open(0x5104);
        assert_eq!((keyboard.maker(), keyboard.name()), ("Redragon", "K552"));
        let red = Rgb::new(255, 0, 0);
        let steady = Light::Colours {
            everywhere: red,
            keys: Vec::new(),
        };
        assert_eq!(keyboard.read().unwrap().light, Some(steady));
        for (id, now, wanted) in [
            (PROFILE, 2, 3),
            (LIGHT_EFFECT, 206, 210),
            (SPEED, 50, 100),
            (BRIGHTNESS, 4, 1),
            (RAINBOW_LIGHT, 0, 1),
            (REPORT_RATE, 1000, 500),
        ] {
            assert_eq!(value(&mut keyboard, id), Some(now), "{id}");
            keyboard.set_option(id, wanted.into()).unwrap();
            assert_eq!(value(&mut keyboard, id), Some(wanted), "{id}");
        }
        let state = fake.state();
        assert_eq!((state.whole[CHOSEN], state.whole[11], state.writes), (2, 8, 6));
        assert_eq!(state.profiles[0x54..0x5C], [STARS, 1, 0, 0, 1, 255, 0, 0]);
        assert_eq!((state.profiles[0x54 + RATE], state.profiles[0x2A]), (2, STEADY));
    }

    #[test]
    fn a_k552_has_a_colour_for_each_key_and_the_others_one_for_all() {
        let (mut keyboard, fake) = open(0x5104);
        let before = keyboard.read_image().unwrap();
        let light = Light::Colours {
            everywhere: Rgb::new(0, 9, 200),
            keys: vec![(number_of(0x04), Rgb::new(255, 255, 255))],
        };
        keyboard.set_light(&light).unwrap();
        assert_eq!(keyboard.read().unwrap().light, Some(light.clone()));
        assert_eq!(fake.state().colours[0x200 + 159..][..3], [255; 3]);
        assert_eq!(keyboard.put_back(&before).unwrap(), 2);
        assert_eq!(keyboard.read_image().unwrap(), before);
        let (mut other, _) = open(0x5004);
        assert!(other.set_light(&light).is_err());
        let wave = Light::Wave {
            period_ms: 4000,
            brightness: 100,
            direction: Direction::Left,
        };
        other.set_light(&wave).unwrap();
        assert_eq!(other.read().unwrap().light, Some(wave));
    }
}
