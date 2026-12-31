//! The lights of a recent device while Rigsapp runs: effects by zone (0x8071), and the colour of
//! each key (0x8081). The program takes the lights, shows what it wants, and gives them back;
//! what the device keeps in its memory is not touched, and a device turned off forgets it all.
//!
//! The byte that ends an effect is 1 here, as in the three projects this was written from
//! (Solaar, OpenMouse, OpenRGB; documentation only): all of them send it for changes that do not
//! last. Solaar and OpenMouse also take the device out of its onboard mode first, which would
//! leave its keys without their work: OpenRGB lights a G915 without that, and so does Rigsapp.
//! An older keyboard goes through 0x8070 and `older_key_lights` instead. Never tried on a real device.

use std::thread;
use std::time::Duration;

use super::color_led_effects::SET_ZONE_EFFECT;
use super::error::{Error, Hidpp20ErrorCode};
use super::report::Message;
use super::{DEVICE_INDEX_CORDED, Hidpp20Device, feature};
use rigsapp_core::light_show::Painted;

use crate::color::Rgb;
use crate::drawn_lights::{is_a_keyboard, still_on_keys};
use crate::transport::Transport;

// 0x8071
pub(crate) const SET_EFFECT: u8 = 0x1;
pub(crate) const SET_CONTROL: u8 = 0x5;
pub(crate) const SET_POWER: u8 = 0x8;
// 0x8081
pub(crate) const GET_KEYS: u8 = 0x0;
pub(crate) const SET_ONE_COLOUR: u8 = 0x6;
pub(crate) const SHOW_KEYS: u8 = 0x7;
// 0x4540
pub(crate) const GET_LAYOUT: u8 = 0x0;

/// Who drives the lights, and what the device tells meanwhile.
const OWN: [u8; 3] = [1, 0, 0];
const TAKEN: [u8; 3] = [1, 3, 4];
const TAKEN_ASLEEP: [u8; 3] = [1, 3, 2];
const POWER_ON: [u8; 3] = [1, 1, 0];
const POWER_OFF: [u8; 3] = [1, 3, 0];

/// See the module's documentation.
const FOR_NOW: u8 = 1;
/// What ends an effect of 0x8070 that is not to be kept.
const NOT_KEPT: u8 = 0;
const KEY_PAGES: u8 = 3;
/// How many keys take one colour in one request.
const KEYS_A_REQUEST: usize = 13;
/// Between two shades of a drawn picture.
const STEP: u8 = 17;
const MAX_ZONES: u8 = 8;
/// A device that is busy is asked again after these.
const PATIENCE: [Duration; 3] = [
    Duration::from_millis(30),
    Duration::from_millis(60),
    Duration::from_millis(90),
];

const STATIC: u16 = 0x01;
const BREATHING: u16 = 0x0A;
/// Each came again later, laid out in another way.
const CYCLES: [u16; 2] = [0x03, 0x15];
const WAVES: [u16; 2] = [0x04, 0x16];
const RIPPLES: [u16; 2] = [0x0B, 0x17];

const RIPPLE_STEP_MS: u16 = 20;

/// The lights a device has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lights {
    /// The effects of each zone, in the device's order.
    zones: Vec<Vec<u16>>,
    /// The zones are those of 0x8070, and the keys those of 0x8080 (`older_key_lights`).
    older: bool,
    /// What at least one zone can show.
    kinds: Vec<LightKind>,
    /// The keys that have a colour each, by Logitech's number (not a HID usage).
    pub keys: Vec<u8>,
    /// The country of its layout (1: United States), when it says it.
    pub country: Option<u8>,
    /// Rigsapp draws the effects itself: each has a duration and a brightness.
    drawn: bool,
    /// An effect has a duration and a brightness although it has no zones.
    paced: bool,
    /// Rigsapp draws what it wants on them, a scene too.
    painted: bool,
}

/// Which way a wave goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Right,
    Down,
    /// From the middle to the sides.
    Outwards,
    Left,
    Up,
}

/// What the lights show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Light {
    Off,
    /// One colour everywhere, but for some keys.
    Colours {
        everywhere: Rgb,
        keys: Vec<(u8, Rgb)>,
    },
    /// Brightness in percent, here and below.
    Breathing {
        colour: Rgb,
        period_ms: u16,
        brightness: u8,
    },
    /// Every colour, one after the other.
    Cycle {
        period_ms: u16,
        brightness: u8,
    },
    Wave {
        period_ms: u16,
        brightness: u8,
        direction: Direction,
    },
    /// Circles that start from each key pressed: the keyboard does it alone.
    Ripple {
        colour: Rgb,
    },
    /// Each key pressed lights up, then fades (Razer).
    Reactive {
        colour: Rgb,
    },
    /// Keys that light up here and there (Razer).
    Starlight {
        colour: Rgb,
    },
    /// A scene that every device shows together. Never proposed for one device alone.
    Painted {
        scene: Painted,
        period_ms: u16,
        brightness: u8,
    },
}

/// The kinds of [`Light`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightKind {
    Off,
    Colours,
    Breathing,
    Cycle,
    Wave,
    Ripple,
    Reactive,
    Starlight,
    Painted,
}

impl LightKind {
    const ALL: [Self; 8] = [
        Self::Off,
        Self::Colours,
        Self::Breathing,
        Self::Cycle,
        Self::Wave,
        Self::Ripple,
        Self::Reactive,
        Self::Starlight,
    ];

    fn ids(self) -> &'static [u16] {
        match self {
            // Black, where a zone cannot be turned off.
            Self::Off => &[0x00, STATIC],
            Self::Colours => &[STATIC],
            Self::Breathing => &[BREATHING],
            Self::Cycle => &CYCLES,
            Self::Wave => &WAVES,
            Self::Ripple => &RIPPLES,
            // Not on a Logitech device.
            Self::Reactive | Self::Starlight | Self::Painted => &[],
        }
    }
}

impl Light {
    pub fn kind(&self) -> LightKind {
        match self {
            Self::Off => LightKind::Off,
            Self::Colours { .. } => LightKind::Colours,
            Self::Breathing { .. } => LightKind::Breathing,
            Self::Cycle { .. } => LightKind::Cycle,
            Self::Wave { .. } => LightKind::Wave,
            Self::Ripple { .. } => LightKind::Ripple,
            Self::Reactive { .. } => LightKind::Reactive,
            Self::Starlight { .. } => LightKind::Starlight,
            Self::Painted { .. } => LightKind::Painted,
        }
    }

    /// The same for a zone that lacks this effect, such as a logo.
    fn plainer(&self) -> Self {
        let plain = |everywhere| Self::Colours {
            everywhere,
            keys: Vec::new(),
        };
        match *self {
            Self::Wave {
                period_ms, brightness, ..
            } => Self::Cycle { period_ms, brightness },
            Self::Breathing { colour, .. }
            | Self::Ripple { colour }
            | Self::Reactive { colour }
            | Self::Starlight { colour } => plain(colour),
            _ => plain(Rgb::new(0xFF, 0xFF, 0xFF)),
        }
    }

    /// The ten bytes that tell `effect`, one of [`LightKind::ids`], what to do.
    fn params(&self, effect: u16) -> [u8; 10] {
        let mut params = [0; 10];
        let mut put = |at: usize, bytes: &[u8]| params[at..at + bytes.len()].copy_from_slice(bytes);
        let newer = [CYCLES[1], WAVES[1], RIPPLES[1]].contains(&effect);
        match self {
            Self::Off | Self::Reactive { .. } | Self::Starlight { .. } | Self::Painted { .. } => {}
            Self::Colours { everywhere, .. } => {
                put(0, &everywhere.to_bytes());
                put(3, &[2]);
            }
            Self::Breathing {
                colour,
                period_ms,
                brightness,
            } => {
                put(0, &colour.to_bytes());
                put(3, &period_ms.to_be_bytes());
                put(6, &[*brightness]);
            }
            Self::Cycle { period_ms, brightness } if newer => {
                put(1, &[0xFF]);
                put(6, &period_ms.to_be_bytes());
                put(8, &[*brightness]);
            }
            Self::Cycle { period_ms, brightness } => {
                put(5, &period_ms.to_be_bytes());
                put(7, &[*brightness]);
            }
            Self::Wave {
                period_ms,
                brightness,
                direction,
            } => {
                let direction = match direction {
                    Direction::Right => 1,
                    Direction::Down => 2,
                    Direction::Outwards => 3,
                    Direction::Left => 6,
                    Direction::Up => 7,
                };
                let [high, low] = period_ms.to_be_bytes();
                if newer {
                    put(1, &[0xFF]);
                    put(6, &[high, low, *brightness, direction]);
                } else {
                    put(6, &[low, direction, *brightness, high]);
                }
            }
            Self::Ripple { colour } => {
                put(0, &colour.to_bytes());
                if newer {
                    put(3, &[0xFF]);
                }
                put(if newer { 6 } else { 4 }, &RIPPLE_STEP_MS.to_be_bytes());
            }
        }
        params
    }
}

impl Lights {
    fn of_zones(zones: Vec<Vec<u16>>, keys: Vec<u8>, country: Option<u8>) -> Self {
        let kinds = LightKind::ALL
            .into_iter()
            .filter(|kind| zones.iter().any(|zone| place_of(zone, *kind).is_some()))
            .collect();
        Self {
            zones,
            older: false,
            kinds,
            keys,
            country,
            drawn: false,
            paced: false,
            painted: false,
        }
    }

    /// The lights of a device of another maker.
    pub fn of_kinds(kinds: &[LightKind], keys: Vec<u8>) -> Self {
        Self {
            zones: Vec::new(),
            older: false,
            kinds: kinds.to_vec(),
            keys,
            country: None,
            drawn: false,
            paced: false,
            painted: false,
        }
    }

    /// As [`Lights::of_kinds`], when the device takes a duration for its effects.
    pub fn paced(kinds: &[LightKind], keys: Vec<u8>) -> Self {
        Self {
            paced: true,
            ..Self::of_kinds(kinds, keys)
        }
    }

    /// As [`Lights::of_kinds`], when Rigsapp draws the effects.
    pub fn drawn(kinds: &[LightKind], keys: Vec<u8>) -> Self {
        Self {
            drawn: true,
            ..Self::of_kinds(kinds, keys)
        }
    }

    /// The same, when Rigsapp can draw a scene on them too.
    pub fn painted(self) -> Self {
        Self { painted: true, ..self }
    }

    /// What at least one zone can show.
    pub fn kinds(&self) -> &[LightKind] {
        &self.kinds
    }

    /// Whether an effect has a duration and a brightness of its own.
    pub fn is_paced(&self) -> bool {
        self.drawn || self.paced || !self.zones.is_empty()
    }

    /// Whether the device can show `light`, whose numbers are what it takes.
    pub fn accepts(&self, light: &Light) -> bool {
        let slow = |period: u16| (1000..=20000).contains(&period);
        let bright = |brightness: u8| (1..=100).contains(&brightness);
        (self.kinds().contains(&light.kind()) || (self.painted && light.kind() == LightKind::Painted))
            && match light {
                Light::Off | Light::Ripple { .. } | Light::Reactive { .. } | Light::Starlight { .. } => true,
                Light::Colours { keys, .. } => keys.iter().all(|(key, _)| self.keys.contains(key)),
                Light::Breathing {
                    period_ms, brightness, ..
                }
                | Light::Cycle { period_ms, brightness }
                | Light::Wave {
                    period_ms, brightness, ..
                }
                | Light::Painted {
                    period_ms, brightness, ..
                } => slow(*period_ms) && bright(*brightness),
            }
    }
}

/// Where the first effect of `kind` that `zone` has is in its list, and which it is.
fn place_of(zone: &[u16], kind: LightKind) -> Option<(u8, u16)> {
    kind.ids().iter().find_map(|&id| {
        let place = zone.iter().position(|&known| known == id)?;
        Some((u8::try_from(place).ok()?, id))
    })
}

/// Whether the device says that somebody is there again (`Some(true)`) or that nobody touched it
/// for a while; it says each several times over.
pub fn user_activity(message: &Message, feature_index: u8) -> Option<bool> {
    (message.is_notification() && message.feature_index() == feature_index && message.function() == 1)
        .then(|| message.params()[0] != 0)
}

impl<T: Transport> Hidpp20Device<T> {
    /// The lights Rigsapp can show something on; `None`: the device has none of this kind.
    pub fn lights(&mut self) -> Result<Option<Lights>, Error> {
        if self.feature_index(feature::RGB_EFFECTS)?.is_none() {
            return self.older_lights();
        }
        let count = self.rgb_effects_info()?.zone_count.min(MAX_ZONES);
        let zones: Vec<Vec<u16>> = (0..count)
            .map(|zone| self.rgb_zone_effect_ids(zone))
            .collect::<Result<_, _>>()?;
        if zones.is_empty() {
            return Ok(None);
        }
        let mut keys = Vec::new();
        if self.feature_index(feature::PER_KEY_LIGHTING)?.is_some() {
            for page in 0..KEY_PAGES {
                let reply = self.call(feature::PER_KEY_LIGHTING, GET_KEYS, &[0, 0, page])?;
                let first = 14 * 8 * usize::from(page);
                let bits = (0..14 * 8).filter(|bit| reply.params()[2 + bit / 8] & (1 << (bit % 8)) != 0);
                keys.extend(
                    bits.filter_map(|bit| u8::try_from(first + bit).ok())
                        .filter(|key| (1..=254).contains(key)),
                );
            }
        }
        let country = self.layout_country()?;
        let draws = self.draws_on(&keys);
        let lights = Lights::of_zones(zones, keys, country);
        Ok(Some(if draws { lights.painted() } else { lights }))
    }

    /// The lights of a keyboard that has a colour for each key and the older effects.
    fn older_lights(&mut self) -> Result<Option<Lights>, Error> {
        if !self.has_older_key_lights()? {
            return Ok(None);
        }
        let mut zones = Vec::new();
        if self.feature_index(feature::COLOR_LED_EFFECTS)?.is_some() {
            for zone in 0..self.led_effects_info()?.zone_count.min(MAX_ZONES) {
                zones.push(self.led_zone_effect_ids(zone)?);
            }
        }
        let keys = self.older_keys()?;
        if keys.is_empty() {
            return Ok(None);
        }
        let country = self.layout_country()?;
        let draws = self.draws_on(&keys);
        let mut lights = Lights::of_zones(zones, keys, country);
        lights.older = true;
        lights.painted = draws;
        // The keys can do these whatever the zones say.
        for kind in [LightKind::Colours, LightKind::Off] {
            if !lights.kinds.contains(&kind) {
                lights.kinds.insert(0, kind);
            }
        }
        Ok(Some(lights))
    }

    /// Rigsapp draws a scene on a keyboard with a cable only: by radio, a picture takes too long and wears
    /// the battery down.
    fn draws_on(&self, keys: &[u8]) -> bool {
        self.device_index == DEVICE_INDEX_CORDED && is_a_keyboard(keys)
    }

    fn layout_country(&mut self) -> Result<Option<u8>, Error> {
        Ok(match self.feature_index(feature::KEYBOARD_LAYOUT)? {
            Some(_) => Some(self.call(feature::KEYBOARD_LAYOUT, GET_LAYOUT, &[])?.params()[0]),
            None => None,
        })
    }

    /// Takes the lights and shows `light`, until the device is turned off or given them back.
    pub fn show_light(&mut self, lights: &Lights, light: &Light) -> Result<(), Error> {
        if !lights.accepts(light) {
            return Err(Error::Refused("the device cannot show this light".to_owned()));
        }
        if light.kind() == LightKind::Painted {
            return self.show_light(lights, &still_on_keys(&lights.keys, light));
        }
        let (zones, set_effect, lasting) = if lights.older {
            (feature::COLOR_LED_EFFECTS, SET_ZONE_EFFECT, NOT_KEPT)
        } else {
            // An older keyboard shows its colours without being taken over: OpenRGB found that
            // taking its zones stops them.
            self.ask(feature::RGB_EFFECTS, SET_CONTROL, &TAKEN)?;
            (feature::RGB_EFFECTS, SET_EFFECT, FOR_NOW)
        };
        for (zone, effects) in (0u8..).zip(&lights.zones) {
            let choices = [light.clone(), light.plainer(), light.plainer().plainer()];
            let found = choices
                .iter()
                .find_map(|light| Some((light, place_of(effects, light.kind())?)));
            // A zone that knows none of these stays as it is.
            let Some((light, (place, effect))) = found else {
                continue;
            };
            let mut request = vec![zone, place];
            request.extend(light.params(effect));
            request.push(lasting);
            self.ask(zones, set_effect, &request)?;
        }
        if lights.older {
            let (everywhere, keys) = match light {
                Light::Colours { everywhere, keys } => (*everywhere, keys.as_slice()),
                Light::Off => (Rgb::BLACK, &[][..]),
                _ => return Ok(()),
            };
            let colour_of = |key: u8| {
                let own = keys.iter().find(|(known, _)| *known == key);
                (key, own.map_or(everywhere, |&(_, colour)| colour))
            };
            let colours: Vec<_> = lights.keys.iter().map(|&key| colour_of(key)).collect();
            return self.paint_older_keys(&colours);
        }
        if let Light::Colours { everywhere, keys } = light
            && !lights.keys.is_empty()
        {
            // Just taken, a keyboard may miss the first picture.
            for _ in 0..2 {
                self.paint_keys(&lights.keys, *everywhere, keys)?;
            }
        }
        Ok(())
    }

    /// Shows a picture that Rigsapp drew ([`crate::drawn_lights::on_keys`]), over what
    /// [`Self::show_light`] showed. `before`: the last one, whose keys are not sent again.
    pub fn draw_keys(&mut self, lights: &Lights, picture: &[(u8, Rgb)], before: &[(u8, Rgb)]) -> Result<(), Error> {
        // A request has one colour: with fewer of them, a picture takes less time.
        let rough = |colour: Rgb| {
            let [r, g, b] = colour
                .to_bytes()
                .map(|part| (part.saturating_add(STEP / 2) / STEP).saturating_mul(STEP));
            Rgb::new(r, g, b)
        };
        let rough = |all: &[(u8, Rgb)]| -> Vec<(u8, Rgb)> { all.iter().map(|&(key, one)| (key, rough(one))).collect() };
        let (mut picture, before) = (rough(picture), rough(before));
        picture.retain(|one| !before.contains(one));
        if picture.is_empty() {
            return Ok(());
        }
        if lights.older {
            return self.paint_older_keys(&picture);
        }
        let keys: Vec<u8> = picture.iter().map(|&(key, _)| key).collect();
        self.paint_keys(&keys, Rgb::new(0, 0, 0), &picture)
    }

    fn paint_keys(&mut self, all: &[u8], everywhere: Rgb, some: &[(u8, Rgb)]) -> Result<(), Error> {
        let mut colours: Vec<(Rgb, Vec<u8>)> = Vec::new();
        for &key in all {
            let own = some.iter().find(|(known, _)| *known == key);
            let colour = own.map_or(everywhere, |&(_, colour)| colour);
            match colours.iter_mut().find(|(known, _)| *known == colour) {
                Some((_, keys)) => keys.push(key),
                None => colours.push((colour, vec![key])),
            }
        }
        for (colour, keys) in colours {
            for keys in keys.chunks(KEYS_A_REQUEST) {
                let mut request = colour.to_bytes().to_vec();
                request.extend(keys);
                self.ask(feature::PER_KEY_LIGHTING, SET_ONE_COLOUR, &request)?;
            }
        }
        // Not reached when a part was refused: half a picture is not shown.
        self.ask(feature::PER_KEY_LIGHTING, SHOW_KEYS, &[])?;
        Ok(())
    }

    /// The device drives its lights by itself again.
    ///
    /// An older keyboard does not say what it showed before: its colours change by themselves, as
    /// on a new one, until it is unplugged and shows what it keeps.
    pub fn give_lights_back(&mut self) -> Result<(), Error> {
        if self.feature_index(feature::RGB_EFFECTS)?.is_none() {
            let Some(lights) = self.older_lights()? else {
                return Ok(());
            };
            let cycle = Light::Cycle {
                period_ms: 10000,
                brightness: 100,
            };
            return if lights.accepts(&cycle) {
                self.show_light(&lights, &cycle)
            } else {
                Ok(())
            };
        }
        self.ask(feature::RGB_EFFECTS, SET_CONTROL, &OWN)
    }

    /// Turns the lights off while nobody is there: the device still tells when somebody is.
    pub fn rest_lights(&mut self) -> Result<(), Error> {
        if self.feature_index(feature::RGB_EFFECTS)?.is_none() {
            return Ok(());
        }
        self.ask(feature::RGB_EFFECTS, SET_POWER, &POWER_OFF)?;
        self.ask(feature::RGB_EFFECTS, SET_CONTROL, &TAKEN_ASLEEP)
    }

    /// Turns them on again; [`Self::show_light`] comes next.
    pub fn wake_lights(&mut self) -> Result<(), Error> {
        if self.feature_index(feature::RGB_EFFECTS)?.is_none() {
            return Ok(());
        }
        self.ask(feature::RGB_EFFECTS, SET_POWER, &POWER_ON)
    }

    /// Calls a function of the lights, again when the device is busy.
    fn ask(&mut self, feature_id: u16, function: u8, params: &[u8]) -> Result<(), Error> {
        for pause in PATIENCE {
            match self.call(feature_id, function, params) {
                Err(Error::Hidpp20 {
                    code: Hidpp20ErrorCode::Busy,
                    ..
                }) => thread::sleep(pause),
                other => return other.map(|_| ()),
            }
        }
        self.call(feature_id, function, params).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport, fsw, long};

    const RED: Rgb = Rgb::new(0xFF, 0, 0);
    const BLUE: Rgb = Rgb::new(0, 0, 0xFF);

    fn keyboard() -> Lights {
        Lights::of_zones(
            vec![vec![0x00, 0x01, 0x04, 0x0A], vec![0x01, 0x03]],
            (1..=20).collect(),
            None,
        )
    }

    #[test]
    fn reads_the_effects_and_the_keys() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8071, 7)
            .expect_call(7, 0, &[0xFF, 0xFF, 0], &[0xFF, 0xFF, 1])
            .expect_call(7, 0, &[0, 0xFF, 0], &[0, 0xFF, 0, 1, 2])
            .expect_call(7, 0, &[0, 0, 0], &[0, 0, 0, 0x01])
            .expect_call(7, 0, &[0, 1, 0], &[0, 1, 0, 0x16])
            .expect_feature_lookup(0x8081, 8)
            // Bit 0 of the first page is no key; 112 and 113 are on the second.
            .expect_call(8, 0, &[0, 0, 0], &[0, 0, 0x13, 0, 0x01])
            .expect_call(8, 0, &[0, 0, 1], &[0, 1, 0x03])
            .expect_call(8, 0, &[0, 0, 2], &[0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xC0])
            .expect_feature_lookup(0x4540, 9)
            .expect_call(9, 0, &[], &[4]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let lights = device.lights().unwrap().unwrap();
        device.transport.assert_script_done();
        // The third page goes past the last number there is.
        assert_eq!(lights.keys, [1, 4, 16, 112, 113]);
        assert_eq!(lights.country, Some(4));
        assert_eq!(lights.kinds(), [LightKind::Off, LightKind::Colours, LightKind::Wave]);
    }

    #[test]
    fn paints_the_keys_by_colour_and_shows_them_once_ready() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8071, 7)
            .expect_call(7, 5, &[1, 3, 4], &[])
            .expect_call(7, 1, &[0, 1, 0xFF, 0, 0, 2, 0, 0, 0, 0, 0, 0, 1], &[])
            .expect_call(7, 1, &[1, 0, 0xFF, 0, 0, 2, 0, 0, 0, 0, 0, 0, 1], &[])
            .expect_feature_lookup(0x8081, 8);
        for _ in 0..2 {
            fake.expect_call(8, 6, &[0xFF, 0, 0, 1, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14], &[])
                .expect_call(8, 6, &[0xFF, 0, 0, 15, 16, 17, 18, 19, 20], &[])
                .expect_call(8, 6, &[0, 0, 0xFF, 2], &[])
                .expect_call(8, 7, &[], &[]);
        }
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let light = Light::Colours {
            everywhere: RED,
            keys: vec![(2, BLUE)],
        };
        device.show_light(&keyboard(), &light).unwrap();
        device.transport.assert_script_done();
    }

    #[test]
    fn a_zone_without_the_effect_shows_the_nearest() {
        let wave = Light::Wave {
            period_ms: 0x1234,
            brightness: 80,
            direction: Direction::Left,
        };
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8071, 7)
            .expect_call(7, 5, &[1, 3, 4], &[])
            .expect_call(7, 1, &[0, 2, 0, 0, 0, 0, 0, 0, 0x34, 6, 80, 0x12, 1], &[])
            .expect_call(7, 1, &[1, 1, 0, 0, 0, 0, 0, 0x12, 0x34, 80, 0, 0, 1], &[]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        device.show_light(&keyboard(), &wave).unwrap();
        device.transport.assert_script_done();
        assert_eq!(wave.params(0x16), [0, 0xFF, 0, 0, 0, 0, 0x12, 0x34, 80, 6]);
    }

    #[test]
    fn refuses_what_the_device_does_not_have() {
        let mut device = Hidpp20Device::new(FakeTransport::new(), DEVICE);
        let refused = [
            Light::Ripple { colour: RED },
            Light::Colours {
                everywhere: RED,
                keys: vec![(200, BLUE)],
            },
            Light::Breathing {
                colour: RED,
                period_ms: 10,
                brightness: 50,
            },
        ];
        for light in refused {
            assert!(matches!(device.show_light(&keyboard(), &light), Err(Error::Refused(_))));
        }
        assert!(device.transport.written.is_empty());
    }

    #[test]
    fn a_busy_device_is_asked_again() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8071, 7)
            .expect(long(7, fsw(5), &OWN), vec![long(0xFF, 7, &[fsw(5), 0x08])])
            .expect_call(7, 5, &OWN, &[]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        device.give_lights_back().unwrap();
        device.transport.assert_script_done();
    }

    #[test]
    fn hears_that_nobody_is_there() {
        let read = |bytes: Vec<u8>| user_activity(&Message::decode(&bytes).unwrap(), 7);
        assert_eq!(read(long(7, 0x10, &[0])), Some(false));
        assert_eq!(read(long(7, 0x10, &[2])), Some(true));
        assert_eq!(read(long(7, 0x00, &[2])), None);
    }
}
