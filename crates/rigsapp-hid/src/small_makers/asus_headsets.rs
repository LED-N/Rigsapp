//! ASUS' ROG headsets and earbuds, by their cable or their receiver. Most speak as its mice do
//! ([`crate::asus`]); the oldest, the Strix Go 2.4, has a protocol of its own.
//!
//! What some never tell (the lights of the Delta S, the noise cancelling of the Cetra) is what
//! Rigsapp gave them ([`Link::given`]).
//!
//! Written from the documentation of G-Helper (GPL): facts only, no code. Tried on simulated
//! headsets only.
//!
//! Left out: the equalizers, lights that follow the music, and the reset.

use std::collections::BTreeMap;
use std::thread::sleep;
use std::time::Duration;

use super::field::Field;
use super::{Image, Layout, Link, SmallMouse, silence};
use crate::asus::{ASUS, Channel};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::LedEffect;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

/// The number of the reports.
const REPORT: u8 = 0xCC;
const GO_REPORT: u8 = 0xFF;

/// The effects are numbered from here on the page: other devices have other lists.
pub const FIRST_EFFECT: i32 = 310;
const STEADY: u8 = 1;
const BREATHING: u8 = 2;
const STROBE: u8 = 3;
const CYCLE: u8 = 4;
const RAINBOW: u8 = 5;
/// The Clavis shows the quality of the music.
const QUALITY: u8 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Voice {
    None,
    Switch,
    Levels,
    /// By the registers of its sound chip, which it never tells.
    Chip,
}

/// How the lights are given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lamp {
    None,
    /// With a brightness and a switch.
    Usual,
    /// The mode one byte further, no brightness.
    Earbuds,
    /// It answers nothing at all.
    Silent,
    Clavis,
    /// A light chip in each cup, by its registers.
    Chips,
}

struct Model {
    products: &'static [u16],
    name: &'static str,
    usage_page: u16,
    lamp: Lamp,
    effects: &'static [u8],
    has_battery: bool,
    /// Its most, when one can hear one's own voice.
    sidetone: i32,
    noise: Voice,
    has_prompts: bool,
    /// When it goes off by itself, and when it warns of its battery.
    has_power: bool,
    /// It cancels the noise around, and Dirac corrects its sound.
    cancels_noise: bool,
}

const DELTA_II: Model = Model {
    products: &[0x1AFA],
    name: "ROG Delta II",
    usage_page: 0xFF00,
    lamp: Lamp::Usual,
    effects: &[STEADY, BREATHING, STROBE, CYCLE, RAINBOW],
    has_battery: true,
    sidetone: 20,
    noise: Voice::Levels,
    has_prompts: true,
    has_power: true,
    cancels_noise: false,
};
const WIRED: Model = Model {
    has_battery: false,
    sidetone: 0,
    noise: Voice::None,
    has_prompts: false,
    has_power: false,
    ..DELTA_II
};

const STRIX_GO: u16 = 0x18D6;

static MODELS: &[Model] = &[
    DELTA_II,
    Model {
        products: &[0x1D41],
        name: "ROG Delta II KJP",
        ..DELTA_II
    },
    Model {
        products: &[0x1B84],
        name: "ROG Pelta",
        effects: &[STEADY, BREATHING, STROBE, CYCLE],
        sidetone: 100,
        noise: Voice::Switch,
        ..DELTA_II
    },
    Model {
        products: &[0x1AD3],
        name: "ROG Cetra True Wireless SpeedNova",
        lamp: Lamp::Earbuds,
        effects: &[STEADY, BREATHING, STROBE, CYCLE],
        has_battery: true,
        has_prompts: true,
        cancels_noise: true,
        ..WIRED
    },
    Model {
        products: &[0x1965],
        name: "ROG Cetra RGB",
        usage_page: 0xFF53,
        lamp: Lamp::Silent,
        effects: &[STEADY, BREATHING, CYCLE],
        ..WIRED
    },
    Model {
        products: &[0x1943],
        name: "ROG Delta S",
        lamp: Lamp::Chips,
        noise: Voice::Chip,
        ..WIRED
    },
    Model {
        products: &[0x195B],
        name: "ROG Clavis",
        lamp: Lamp::Clavis,
        effects: &[STEADY, BREATHING, STROBE, CYCLE, QUALITY],
        noise: Voice::Chip,
        ..WIRED
    },
    Model {
        products: &[STRIX_GO],
        name: "ROG Strix Go 2.4",
        lamp: Lamp::None,
        effects: &[],
        has_battery: true,
        noise: Voice::Switch,
        has_power: true,
        ..WIRED
    },
];

fn model(product: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.products.contains(&product))
}

pub fn is_known(vendor: u16, product: u16, usage_page: u16) -> bool {
    // Which collection of the Strix Go listens is not documented.
    vendor == ASUS
        && model(product)
            .is_some_and(|model| model.usage_page == usage_page || (product == STRIX_GO && usage_page >= 0xFF00))
}

pub fn reports(product: u16) -> &'static [u8] {
    if product == STRIX_GO { &[GO_REPORT] } else { &[REPORT] }
}

/// On, the effect, its brightness, then its colour.
const LIGHTS: (u32, usize) = (1, 6);
/// On, how loud.
const SIDETONE: (u32, usize) = (2, 2);
/// On, how much from 0, then which microphone (Clavis).
const NOISE: (u32, usize) = (3, 3);
const PROMPTS: (u32, usize) = (4, 1);
/// Minutes before it goes off, the battery it warns at, whether it says so.
const POWER: (u32, usize) = (5, 3);
/// Off, on or letting the outside in; whether it adapts; how much.
const CANCELLING: (u32, usize) = (6, 3);
const DIRAC: (u32, usize) = (7, 1);

const NEW: [((u32, usize), &[u8]); 4] = [
    (LIGHTS, &[1, STEADY, 100, 255, 0, 0]),
    (NOISE, &[0, 1, 0]),
    (CANCELLING, &[0, 0, 0]),
    (DIRAC, &[0]),
];

/// What this model never tells.
fn is_untold(model: &Model, place: u32) -> bool {
    match place {
        1 => matches!(model.lamp, Lamp::Silent | Lamp::Chips),
        3 => model.noise == Voice::Chip || model.products == [STRIX_GO],
        6 | 7 => true,
        _ => false,
    }
}

const KEEP: [u8; 2] = [0x50, 0x55];
/// The chips behind the bridge: one of lights in each cup, and the one of sound.
const CUPS: [u8; 2] = [0xCC, 0xCE];
const SOUND_CHIP: u8 = 0xBA;
/// The registers of the sound chip that take a value.
const SOUND_REGISTERS: [u8; 7] = [SOUND_CHIP, 0, 4, 0x2A, 0x0C, 0x20, 0x10];

/// Never the equalizer, the firmware or the reset (`50 40`).
fn is_allowed(request: &[u8]) -> bool {
    match *request {
        [0x12, 0x03 | 0x07 | 0x08 | 0x13 | 0x19 | 0x24 | 0x28] | [0x41, 0x20] | [0x50, 0x55] => true,
        [0x51, 0x10 | 0x28 | 0x37, 0, 0, ..] | [0x61, 0x11, 0, 0, _] => true,
        [0x41, 0x02 | 0x05 | 0x08 | 0x0A | 0x0C | 0x0D | 0x10 | 0x11, 0, 0, _] => true,
        [0x60, 0x10, 0, 0, 0 | 1] => true,
        [0x80, 0, chip, 0, 1, 0x00 | 0x01 | 0x03, ..] => CUPS.contains(&chip),
        [
            0x80,
            0 | 1,
            SOUND_CHIP,
            0,
            4,
            0x2A,
            0x0C,
            0x20,
            0x08 | 0x0C | 0x10,
            4,
            ..,
        ] => true,
        _ => false,
    }
}

struct Headset<T: Transport> {
    channel: Channel<T>,
    model: &'static Model,
    given: BTreeMap<u32, Vec<u8>>,
    waits: bool,
}

impl<T: Transport> Headset<T> {
    /// The answer, without the number of the report.
    fn ask(&mut self, request: &[u8]) -> Result<Vec<u8>, Error> {
        if self.model.lamp == Lamp::Silent {
            self.channel.tell(request)?;
            return Ok(Vec::new());
        }
        let answer = self.channel.ask(request, 2)?;
        match answer.get(4..6) {
            None => Err(Error::Malformed("answer too short")),
            Some([0xFF, 0xAA]) => Err(Error::Refused("the headset refused this request".to_owned())),
            Some(_) => Ok(answer),
        }
    }

    fn give(&mut self, group: u8, what: u8, value: &[u8]) -> Result<(), Error> {
        self.ask(&[&[group, what, 0, 0], value].concat()).map(drop)
    }

    fn read_lights(&mut self) -> Result<Vec<u8>, Error> {
        let config = self.ask(&[0x12, 0x03])?;
        let is_on = match self.ask(&[0x12, 0x13]) {
            Ok(status) => status[4] != 0,
            Err(Error::Refused(_)) => true,
            Err(error) => return Err(error),
        };
        let (effect, colour) = match self.model.lamp {
            Lamp::Clavis => (config[4], &config[9..12]),
            Lamp::Earbuds => (config[5], &config[6..9]),
            _ => (config[4], &config[6..9]),
        };
        let bright = match self.model.lamp {
            Lamp::Usual => config[5].min(100),
            _ => 100,
        };
        // Without a switch, a steady black is off.
        let is_dark = self.model.lamp == Lamp::Clavis && effect == STEADY && colour == [0; 3];
        let effect = Some(effect).filter(|effect| self.model.effects.contains(effect));
        let mut lights = vec![u8::from(is_on && !is_dark), effect.unwrap_or(STEADY), bright];
        lights.extend(colour);
        Ok(lights)
    }

    fn write_lights(&mut self, before: &[u8], after: &[u8]) -> Result<(), Error> {
        let (is_on, effect, bright) = (after[0] == 1, after[1], after[2]);
        let colour = &after[3..6];
        let has_switch = matches!(self.model.lamp, Lamp::Usual | Lamp::Earbuds | Lamp::Clavis);
        if !is_on && matches!(self.model.lamp, Lamp::Usual | Lamp::Earbuds) {
            return self.give(0x51, 0x10, &[0]);
        }
        if is_on && has_switch && before[0] == 0 {
            self.give(0x51, 0x10, &[1])?;
        }
        let (effect, colour) = match (is_on, effect) {
            (false, _) => (STEADY, &[0; 3][..]),
            (true, CYCLE) if self.model.lamp == Lamp::Silent => (CYCLE, &[0; 3][..]),
            (true, effect) => (effect, colour),
        };
        let moves = u8::from([BREATHING, CYCLE].contains(&effect));
        match self.model.lamp {
            Lamp::None => {}
            Lamp::Usual => self.give(0x51, 0x28, &[&[effect, bright], colour].concat())?,
            Lamp::Earbuds => {
                self.give(0x51, 0x28, &[&[1, effect], colour].concat())?;
                self.ask(&KEEP)?;
            }
            Lamp::Silent => {
                self.give(0x51, 0x28, &[&[effect, moves, 0, 0xFF, 0], colour].concat())?;
                self.ask(&KEEP)?;
            }
            Lamp::Clavis => {
                // An effect only starts once it was given in black.
                for colour in [&[0; 3][..], colour] {
                    self.give(0x51, 0x28, &[&[effect, moves, 4, 0, 0], colour].concat())?;
                    self.ask(&KEEP)?;
                }
            }
            Lamp::Chips => {
                let own = (![CYCLE, RAINBOW].contains(&effect)).then_some(colour);
                self.show_on_chips(effect, own.map(|_| &[0; 3][..]))?;
                self.show_on_chips(effect, own)?;
            }
        }
        Ok(())
    }

    fn set_register(&mut self, register: u8, bytes: &[u8]) -> Result<(), Error> {
        for chip in CUPS {
            let head = [0x80, 0, chip, 0, 1, register, bytes.len() as u8];
            self.ask(&[&head, bytes].concat())?;
        }
        Ok(())
    }

    fn hold_bridge(&mut self, is_held: bool) -> Result<(), Error> {
        self.give(0x60, 0x10, &[u8::from(!is_held)])
    }

    /// The eight lights of each cup, then the effect, which counts once `55` and `AA` are given.
    fn show_on_chips(&mut self, effect: u8, colour: Option<&[u8]>) -> Result<(), Error> {
        self.hold_bridge(true)?;
        let shown = self.show_held(effect, colour);
        // Whatever happened, the bridge is let go.
        self.hold_bridge(false)?;
        shown
    }

    fn show_held(&mut self, effect: u8, colour: Option<&[u8]>) -> Result<(), Error> {
        if let Some(&[red, green, blue]) = colour {
            let mut lights = vec![0x18];
            lights.extend([red, blue, green].repeat(8));
            self.set_register(0, &[0x81, 0x60])?;
            self.set_register(3, &lights)?;
            self.hold_bridge(false)?;
            self.hold_bridge(true)?;
        }
        let mut config = [0; 17];
        config[0] = 0x10;
        config[2] = effect;
        config[16] = 1;
        self.set_register(0, &[0x80, 0x20])?;
        self.set_register(3, &config)?;
        for step in [0x55, 0xAA] {
            self.set_register(0, &[0x80, 0xA0])?;
            self.set_register(1, &[step])?;
            self.wait(Duration::from_millis(20));
        }
        Ok(())
    }

    fn wait(&self, time: Duration) {
        if self.waits {
            sleep(time);
        }
    }

    /// A value of the sound chip: the value, what it is, then "do it".
    fn set_sound(&mut self, what: u8, value: u8) -> Result<(), Error> {
        let mut head = [0x80, 0].to_vec();
        head.extend(&SOUND_REGISTERS[..6]);
        for tail in [&[0x10, 4, value][..], &[0x0C, 4, what, 0, 0, 0x21], &[0x08, 4, 1]] {
            self.ask(&[&head, tail].concat())?;
        }
        head[1] = 1;
        self.ask(&[&head[..], &[0x08, 4]].concat()).map(drop)
    }

    fn write_noise(&mut self, before: &[u8], after: &[u8]) -> Result<(), Error> {
        let is_on = after[0] == 1;
        match self.model.noise {
            Voice::None => {}
            Voice::Switch => self.give(0x41, 0x02, &after[..1])?,
            Voice::Levels => {
                self.give(0x41, 0x02, &after[..1])?;
                self.give(0x41, 0x10, &after[1..2])?;
            }
            Voice::Chip => {
                if after[2] != before[2] {
                    return self.set_sound(0x0C, after[2]);
                }
                self.set_sound(0x00, after[0])?;
                if is_on {
                    self.set_sound(0x14, after[1] + 1)?;
                }
            }
        }
        Ok(())
    }

    fn told(&mut self, place: (u32, usize)) -> Result<Vec<u8>, Error> {
        match place {
            LIGHTS => self.read_lights(),
            SIDETONE => {
                let is_on = self.ask(&[0x12, 0x24])?[4];
                let level = self.ask(&[0x12, 0x19])?[4];
                let most = u8::try_from(self.model.sidetone).unwrap_or(100);
                Ok(vec![u8::from(is_on == 1), level.min(most)])
            }
            NOISE => {
                let noise = self.ask(&[0x41, 0x20])?;
                Ok(vec![u8::from(noise[4] == 1), noise[5].min(2), 0])
            }
            PROMPTS => Ok(vec![self.ask(&[0x12, 0x28])?[4]]),
            POWER => {
                let power = self.ask(&[0x12, 0x07])?;
                Ok(vec![power[4], power[6], power[7]])
            }
            _ => Err(Error::Refused("this command is never sent to this headset".to_owned())),
        }
    }

    fn write_told(&mut self, place: u32, before: &[u8], after: &[u8]) -> Result<(), Error> {
        match place {
            1 => self.write_lights(before, after),
            2 => {
                self.give(0x41, 0x11, &after[..1])?;
                self.give(0x61, 0x11, &after[1..2])
            }
            3 => self.write_noise(before, after),
            4 => self.give(0x41, 0x0A, after),
            5 => self.give(0x51, 0x37, after),
            6 => {
                self.give(0x41, 0x08, &after[..1])?;
                // How much is only kept while it cancels.
                if after[0] == 1 {
                    self.give(0x41, 0x0D, &after[1..2])?;
                    self.give(0x41, 0x0C, &after[2..3])?;
                }
                Ok(())
            }
            7 => self.give(0x41, 0x05, after),
            _ => Err(Error::Refused("this command is never sent to this headset".to_owned())),
        }
    }
}

/// What a headset holds and never tells.
fn untold(model: &Model, given: &BTreeMap<u32, Vec<u8>>, (place, len): (u32, usize)) -> Option<Vec<u8>> {
    if !is_untold(model, place) {
        return None;
    }
    let new = NEW
        .iter()
        .find(|(known, _)| known.0 == place)
        .map(|(_, new)| new.to_vec());
    given.get(&place).filter(|bytes| bytes.len() == len).cloned().or(new)
}

fn image_of(model: &Model, given: &BTreeMap<u32, Vec<u8>>) -> Option<Image> {
    let has_untold = fields(model).iter().any(|field| is_untold(model, field.place));
    has_untold.then(|| Image {
        pieces: given.iter().map(|(place, bytes)| (*place, bytes.clone())).collect(),
    })
}

fn recalled(model: &Model, image: Image) -> BTreeMap<u32, Vec<u8>> {
    let is_right = |place: u32, bytes: &[u8]| is_untold(model, place) && !bytes.is_empty();
    let pieces = image.pieces.into_iter();
    pieces.filter(|(place, bytes)| is_right(*place, bytes)).collect()
}

impl<T: Transport + Send> Link for Headset<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        match untold(self.model, &self.given, (place, len)) {
            Some(bytes) => Ok(bytes),
            None => self.told((place, len)),
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let before = self.read(place, bytes.len())?;
        self.write_told(place, &before, bytes)?;
        if is_untold(self.model, place) {
            self.given.insert(place, bytes.to_vec());
        }
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        if !self.model.has_battery {
            return Ok(None);
        }
        let charge = self.ask(&[0x12, 0x07]).map_err(off)?;
        let charging = self.ask(&[0x12, 0x08]).map(|answer| answer[4]).unwrap_or(0);
        let (percent, is_charging) = if self.model.lamp == Lamp::Earbuds {
            // The left one, the right one, then their case: the first to run out.
            let ears = charge[5..7].iter().filter(|percent| **percent <= 100);
            (ears.min().copied().unwrap_or(u8::MAX), charging & 3 != 0)
        } else {
            (charge[5], charging == 1)
        };
        status(percent, is_charging, [charge[5], charge[6], charge[7], charging]).map(Some)
    }

    fn given(&self) -> Option<Image> {
        image_of(self.model, &self.given)
    }

    fn recall(&mut self, given: Image) {
        self.given = recalled(self.model, given);
    }

    fn is_guess(&self, place: u32) -> bool {
        is_untold(self.model, place) && !self.given.contains_key(&place)
    }
}

/// Behind its receiver, a headset that is off refuses to tell its charge.
fn off(error: Error) -> Error {
    match error {
        Error::Refused(_) => silence(),
        error => error,
    }
}

pub(super) fn status(percent: u8, is_charging: bool, raw: [u8; 4]) -> Result<BatteryStatus, Error> {
    if percent > 100 {
        return Err(silence());
    }
    Ok(BatteryStatus {
        feature: 0,
        level: BatteryLevel::Percent(percent),
        charging: match is_charging {
            true if percent == 100 => Charging::Full,
            true => Charging::Charging,
            false => Charging::Discharging,
        },
        raw,
    })
}

/// The Strix Go 2.4: feature reports, which only tell its charge and when it goes off.
struct StrixGo<T: Transport> {
    transport: T,
    given: BTreeMap<u32, Vec<u8>>,
    waits: bool,
}

const GO_HEAD: [u8; 5] = [0x04, 0x12, 0xF1, 0x03, 0x52];

impl<T: Transport> StrixGo<T> {
    fn exchange(&mut self, request: &[u8]) -> Result<Vec<u8>, Error> {
        let mut report = vec![GO_REPORT];
        report.extend(request);
        report.resize(64, 0);
        self.transport.send_feature(&report)?;
        if self.waits {
            sleep(Duration::from_millis(35));
        }
        Ok(self.transport.read_feature(GO_REPORT)?)
    }

    /// `1B` starts its answer; anything else: it is off.
    fn state(&mut self) -> Result<Vec<u8>, Error> {
        let answer = self.exchange(&[&[0x08, 0, 0xFD], &GO_HEAD[..], &[0x01]].concat())?;
        if answer.get(1) == Some(&0x1B) && answer.len() > 22 {
            Ok(answer)
        } else {
            Err(silence())
        }
    }
}

impl<T: Transport + Send> Link for StrixGo<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        if (place, len) == POWER {
            let state = self.state()?;
            let minutes = u16::from_le_bytes([state[21], state[22]]) / 60;
            return Ok(vec![u8::try_from(minutes).unwrap_or(u8::MAX), 0, 0]);
        }
        let model = model(STRIX_GO).ok_or_else(silence)?;
        untold(model, &self.given, (place, len)).ok_or_else(|| Error::Refused("no such setting".to_owned()))
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        match place {
            3 => {
                let value = if bytes[0] == 1 { 0x0D } else { 0x0C };
                self.exchange(&[&[0x08, 0, 0xFF], &GO_HEAD[..], &[value]].concat())?;
                self.given.insert(place, bytes.to_vec());
            }
            5 => {
                let [low, high] = (u16::from(bytes[0]) * 60).to_le_bytes();
                self.exchange(&[0x0A, 0, 0xFF, 0x04, 0x12, 0xF1, 0x05, 0x52, 0x0B, low, high])?;
            }
            _ => return Err(Error::Refused("this command is never sent to this headset".to_owned())),
        }
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let state = self.state()?;
        // Only its voltage, in steps the maker's program shows too.
        let percent = match u16::from_le_bytes([state[11], state[12]]) {
            4100.. => 100,
            3800.. => 75,
            3700.. => 50,
            3500.. => 25,
            _ => 10,
        };
        status(percent, state[9] == 0x0A, [state[11], state[12], state[9], 0]).map(Some)
    }

    fn given(&self) -> Option<Image> {
        image_of(model(STRIX_GO)?, &self.given)
    }

    fn recall(&mut self, given: Image) {
        if let Some(model) = model(STRIX_GO) {
            self.given = recalled(model, given);
        }
    }

    fn is_guess(&self, place: u32) -> bool {
        place == NOISE.0 && !self.given.contains_key(&place)
    }
}

pub fn connect<T: Transport + Send + 'static>(transport: T, product: u16) -> Result<SmallMouse, Error> {
    open(transport, product, true)
}

fn open<T: Transport + Send + 'static>(transport: T, product: u16, waits: bool) -> Result<SmallMouse, Error> {
    let model = model(product).ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    let layout = Layout {
        maker: "ASUS",
        name: model.name.to_owned(),
        fields: fields(model),
        has_battery: model.has_battery,
        probes: true,
        ..Layout::default()
    };
    if product == STRIX_GO {
        let mut link = StrixGo {
            transport,
            given: BTreeMap::new(),
            waits,
        };
        link.state()?;
        return Ok(SmallMouse::new(link, layout));
    }
    let mut channel = Channel::new(transport, REPORT, is_allowed);
    if model.lamp == Lamp::Silent {
        channel = channel.of_len(31);
    }
    let mut link = Headset {
        channel,
        model,
        given: BTreeMap::new(),
        waits,
    };
    // Switched off, only its receiver is there.
    link.battery()?;
    Ok(SmallMouse::new(link, layout))
}

fn fields(model: &Model) -> Vec<Field> {
    let mut fields = Vec::new();
    if model.sidetone > 0 {
        fields.push(Field::switch("sidetone", SIDETONE, 0));
        fields.push(Field::range("sidetone-volume", SIDETONE, 1, (0, model.sidetone, 1), 1));
    }
    if model.noise != Voice::None {
        fields.push(Field::switch("microphone-noise", NOISE, 0));
    }
    if matches!(model.noise, Voice::Levels | Voice::Chip) {
        let levels = [(0, 1), (1, 2), (2, 3)];
        fields.push(Field::codes("microphone-noise-level", NOISE, 1, &levels).only_if(|bytes| bytes[0] == 1));
    }
    if model.lamp == Lamp::Clavis {
        let kinds = [(0, 0), (1, 1), (2, 2)];
        fields.push(Field::codes("microphone-kind", NOISE, 2, &kinds));
    }
    if model.has_prompts {
        fields.push(Field::codes("prompt-language", PROMPTS, 0, &[(1, 1), (2, 2), (0, 0)]));
    }
    if model.cancels_noise {
        fields.push(Field::codes("noise-mode", CANCELLING, 0, &[(0, 0), (2, 1), (1, 2)]));
        let cancels = |bytes: &[u8]| bytes[0] == 1;
        fields.push(Field::switch("noise-adaptive", CANCELLING, 1).only_if(cancels));
        let levels = [(0, 0), (1, 1), (2, 2), (3, 3)];
        fields.push(Field::codes("noise-level", CANCELLING, 2, &levels).only_if(cancels));
        fields.push(Field::switch("dirac", DIRAC, 0));
    }
    if model.has_power {
        if model.products == [STRIX_GO] {
            let minutes = [2, 3, 5, 10, 15, 30].map(|minutes| (minutes, i32::from(minutes)));
            fields.push(Field::codes("auto-off", POWER, 0, &minutes));
        } else {
            let minutes = [2, 3, 5, 10, 15, 0].map(|minutes| (minutes, i32::from(minutes)));
            fields.push(Field::codes("auto-off", POWER, 0, &minutes));
            fields.push(Field::range("low-battery", POWER, 1, (0, 50, 10), 1));
        }
    }
    if model.lamp != Lamp::None {
        fields.extend(lights(model));
    }
    fields
}

fn lights(model: &Model) -> Vec<Field> {
    let mut effects = vec![FIRST_EFFECT];
    effects.extend(model.effects.iter().map(|effect| FIRST_EFFECT + i32::from(*effect)));
    let shows = |effects: &'static [u8]| move |bytes: &[u8]| bytes[0] == 1 && effects.contains(&bytes[1]);
    let coloured = shows(&[STEADY, BREATHING, STROBE]);
    let mut fields = vec![
        Field::new(
            "light-effect",
            OptionKind::Choice(effects),
            LIGHTS,
            |bytes| Some(FIRST_EFFECT + i32::from(if bytes[0] == 1 { bytes[1] } else { 0 })),
            |bytes, effect| {
                match u8::try_from(effect - FIRST_EFFECT).ok()? {
                    0 => bytes[0] = 0,
                    effect => {
                        bytes[..2].copy_from_slice(&[1, effect]);
                        // Black would not show.
                        if bytes[3..6] == [0; 3] {
                            bytes[3..6].fill(0xFF);
                        }
                    }
                }
                Some(())
            },
        ),
        Field::light(
            "effect-colour",
            &[1],
            LIGHTS,
            |bytes| {
                let color = bytes.get(3..6)?.try_into().ok().map(crate::color::Rgb::from_bytes)?;
                Some(LedEffect::Fixed { color })
            },
            |bytes, effect| {
                let LedEffect::Fixed { color } = effect else {
                    return None;
                };
                bytes[3..6].copy_from_slice(&color.to_bytes());
                Some(())
            },
        )
        .only_if(coloured),
    ];
    if model.lamp == Lamp::Usual {
        let any = shows(&[STEADY, BREATHING, STROBE, CYCLE, RAINBOW]);
        fields.push(Field::range("brightness", LIGHTS, 2, (0, 100, 5), 1).only_if(any));
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::super::is_silence;
    use super::*;
    use crate::color::Rgb;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::options::OptionValue;

    /// A headset that answers what it was given.
    struct Fake {
        is_off: bool,
        /// The answers, from their fifth byte, by request.
        pages: BTreeMap<[u8; 2], Vec<u8>>,
        given: Vec<Vec<u8>>,
    }

    impl Default for Fake {
        fn default() -> Self {
            let pages = [
                ([0x12, 0x07], vec![10, 77, 20, 1]),
                ([0x12, 0x08], vec![1]),
                ([0x12, 0x13], vec![1]),
                ([0x12, 0x03], vec![2, 80, 9, 8, 7]),
                ([0x12, 0x24], vec![0]),
                ([0x12, 0x19], vec![15]),
                ([0x12, 0x28], vec![1]),
                ([0x41, 0x20], vec![1, 1]),
            ];
            Self {
                is_off: false,
                pages: pages.into(),
                given: Vec::new(),
            }
        }
    }

    fn answer(headset: &mut Fake, sent: &[u8]) -> Option<Vec<u8>> {
        let request = &sent[1..];
        let what = [request[0], request[1]];
        let mut answer = vec![0; sent.len()];
        answer[0] = sent[0];
        answer[1..3].copy_from_slice(&what);
        if headset.is_off {
            answer[1..3].copy_from_slice(&[0xFF, 0xAA]);
            return Some(answer);
        }
        if let Some(page) = headset.pages.get(&what) {
            answer[5..5 + page.len()].copy_from_slice(page);
            return Some(answer);
        }
        let end = request.iter().rposition(|byte| *byte != 0).map_or(0, |at| at + 1);
        headset.given.push(request[..end].to_vec());
        let value = &request[4..];
        let mut put = |what: [u8; 2], at: usize, value: &[u8]| {
            headset.pages.get_mut(&what).unwrap()[at..at + value.len()].copy_from_slice(value);
        };
        match what {
            [0x51, 0x10] => put([0x12, 0x13], 0, &value[..1]),
            [0x51, 0x28] => put([0x12, 0x03], 0, &value[..5]),
            [0x51, 0x37] => {
                put([0x12, 0x07], 0, &value[..1]);
                put([0x12, 0x07], 2, &value[1..3]);
            }
            [0x41, 0x11] => put([0x12, 0x24], 0, &value[..1]),
            [0x61, 0x11] => put([0x12, 0x19], 0, &value[..1]),
            [0x41, 0x0A] => put([0x12, 0x28], 0, &value[..1]),
            [0x41, 0x02] => put([0x41, 0x20], 0, &value[..1]),
            [0x41, 0x10] => put([0x41, 0x20], 1, &value[..1]),
            _ => {}
        }
        Some(answer)
    }

    type Device = Answering<Fake>;

    fn headset(product: u16) -> (Device, SmallMouse) {
        let device = Answering::new(Fake::default(), answer);
        let headset = open(device.clone(), product, false).unwrap();
        (device, headset)
    }

    fn sent(device: &Device) -> Vec<Vec<u8>> {
        std::mem::take(&mut device.state().given)
    }

    fn ids(headset: &mut SmallMouse) -> Vec<String> {
        let image = headset.read_image().unwrap();
        headset.options(&image).into_iter().map(|option| option.id).collect()
    }

    fn value(headset: &mut SmallMouse, id: &str) -> OptionValue {
        let image = headset.read_image().unwrap();
        let options = headset.options(&image);
        options.into_iter().find(|option| option.id == id).unwrap().value
    }

    #[test]
    fn a_delta_tells_all_it_has() {
        let (device, mut delta) = headset(0x1AFA);
        let known = [
            "sidetone",
            "sidetone-volume",
            "microphone-noise",
            "microphone-noise-level",
            "prompt-language",
            "auto-off",
            "low-battery",
            "light-effect",
            "effect-colour",
            "brightness",
        ];
        assert_eq!(ids(&mut delta), known);
        assert_eq!(value(&mut delta, "auto-off"), 10.into());
        assert_eq!(value(&mut delta, "sidetone-volume"), 15.into());
        assert_eq!(value(&mut delta, "light-effect"), (FIRST_EFFECT + 2).into());
        let battery = delta.battery().unwrap().unwrap();
        assert_eq!(
            (battery.level, battery.charging),
            (BatteryLevel::Percent(77), Charging::Charging)
        );
        assert!(delta.given().is_none() && delta.guesses().is_empty());
        assert!(sent(&device).is_empty());
    }

    #[test]
    fn each_change_keeps_what_goes_with_it() {
        let (device, mut delta) = headset(0x1AFA);
        delta.set_option("auto-off", 0.into()).unwrap();
        delta.set_option("low-battery", 30.into()).unwrap();
        delta.set_option("sidetone", 1.into()).unwrap();
        delta.set_option("microphone-noise-level", 3.into()).unwrap();
        let wanted = [
            vec![0x51, 0x37, 0, 0, 0, 20, 1],
            vec![0x51, 0x37, 0, 0, 0, 30, 1],
            vec![0x41, 0x11, 0, 0, 1],
            vec![0x61, 0x11, 0, 0, 15],
            vec![0x41, 0x02, 0, 0, 1],
            vec![0x41, 0x10, 0, 0, 2],
        ];
        assert_eq!(sent(&device), wanted);
        assert!(delta.set_option("sidetone-volume", 21.into()).is_err());
        assert!(delta.set_option("auto-off", 4.into()).is_err());
        assert!(sent(&device).is_empty());
    }

    #[test]
    fn lights_go_off_and_come_back() {
        let (device, mut delta) = headset(0x1AFA);
        delta.set_option("light-effect", FIRST_EFFECT.into()).unwrap();
        assert_eq!(sent(&device), [vec![0x51, 0x10]]);
        assert!(!ids(&mut delta).contains(&"brightness".to_owned()));
        delta.set_option("light-effect", (FIRST_EFFECT + 5).into()).unwrap();
        let back = [vec![0x51, 0x10, 0, 0, 1], vec![0x51, 0x28, 0, 0, 5, 80, 9, 8, 7]];
        assert_eq!(sent(&device), back);
        // A rainbow has no colour of its own.
        assert!(!ids(&mut delta).contains(&"effect-colour".to_owned()));
    }

    #[test]
    fn a_headset_that_is_off_is_silent() {
        let off = Fake {
            is_off: true,
            ..Fake::default()
        };
        let device = Answering::new(off, answer);
        assert!(is_silence(&open(device, 0x1B84, false).err().unwrap()));
    }

    #[test]
    fn earbuds_remember_what_they_never_tell() {
        let (device, mut cetra) = headset(0x1AD3);
        // The left one, the right one, the case.
        device.state().pages.insert([0x12, 0x07], vec![0, 60, 55, 90]);
        assert_eq!(cetra.battery().unwrap().unwrap().level, BatteryLevel::Percent(55));
        assert!(cetra.guesses().contains(&"noise-mode".to_owned()));
        cetra.set_option("noise-mode", 2.into()).unwrap();
        cetra.set_option("noise-level", 3.into()).unwrap();
        let wanted = [
            vec![0x41, 0x08, 0, 0, 1],
            vec![0x41, 0x0D],
            vec![0x41, 0x0C],
            vec![0x41, 0x08, 0, 0, 1],
            vec![0x41, 0x0D],
            vec![0x41, 0x0C, 0, 0, 3],
        ];
        assert_eq!(sent(&device), wanted);
        assert!(!cetra.guesses().contains(&"noise-mode".to_owned()));
        let given = cetra.given().unwrap();
        let (_, mut again) = headset(0x1AD3);
        again.recall(given);
        assert_eq!(value(&mut again, "noise-level"), 3.into());
    }

    #[test]
    fn one_that_answers_nothing_takes_its_light() {
        fn mute(headset: &mut Fake, sent: &[u8]) -> Option<Vec<u8>> {
            assert_eq!(sent.len(), 32);
            headset.given.push(sent[1..14].to_vec());
            None
        }
        let device = Answering::new(Fake::default(), mute);
        let mut cetra = open(device.clone(), 0x1965, false).unwrap();
        assert_eq!(ids(&mut cetra), ["light-effect", "effect-colour"]);
        let color = Rgb::new(1, 2, 3);
        cetra
            .set_option("effect-colour", OptionValue::Light(LedEffect::Fixed { color }))
            .unwrap();
        let light = [0x51, 0x28, 0, 0, 1, 0, 0, 0xFF, 0, 1, 2, 3, 0];
        assert_eq!(sent(&device)[0], light);
        cetra.set_option("light-effect", (FIRST_EFFECT + 4).into()).unwrap();
        assert_eq!(sent(&device)[0][4..12], [4, 1, 0, 0xFF, 0, 0, 0, 0]);
    }

    #[test]
    fn a_delta_s_takes_both_by_its_chips() {
        let (device, mut delta) = headset(0x1943);
        delta.set_option("microphone-noise", 1.into()).unwrap();
        let chip = [0x80, 0, 0xBA, 0, 4, 0x2A, 0x0C, 0x20];
        let requests = sent(&device);
        assert_eq!(requests.len(), 8);
        assert_eq!(requests[0], [&chip[..], &[0x10, 4, 1]].concat());
        assert_eq!(requests[1], [&chip[..], &[0x0C, 4, 0, 0, 0, 0x21]].concat());
        assert_eq!(requests[4], [&chip[..], &[0x10, 4, 2]].concat());
        assert_eq!(requests[5], [&chip[..], &[0x0C, 4, 0x14, 0, 0, 0x21]].concat());
        delta.set_option("light-effect", (FIRST_EFFECT + 5).into()).unwrap();
        let requests = sent(&device);
        // The bridge is held, then let go.
        assert_eq!(requests[0], [0x60, 0x10]);
        assert_eq!(requests.last().unwrap(), &[0x60, 0x10, 0, 0, 1]);
        assert!(requests.iter().all(|request| is_allowed(&padded(request))));
        delta.set_option("light-effect", FIRST_EFFECT.into()).unwrap();
        assert_eq!(value(&mut delta, "light-effect"), FIRST_EFFECT.into());
    }

    /// As it was sent, before the zeros at its end were taken away.
    fn padded(request: &[u8]) -> Vec<u8> {
        let mut request = request.to_vec();
        request.resize(request.len().max(5), 0);
        request
    }

    #[test]
    fn the_clavis_starts_an_effect_in_black() {
        let (device, mut clavis) = headset(0x195B);
        device.state().pages.insert([0x12, 0x03], vec![1, 0, 4, 0, 0, 5, 6, 7]);
        assert!(ids(&mut clavis).contains(&"microphone-kind".to_owned()));
        clavis.set_option("microphone-kind", 2.into()).unwrap();
        assert_eq!(sent(&device).len(), 4);
        // The simulated one only keeps the first five bytes.
        clavis.set_option("light-effect", (FIRST_EFFECT + 2).into()).unwrap();
        let light = [
            vec![0x51, 0x28, 0, 0, 2, 1, 4],
            KEEP.to_vec(),
            vec![0x51, 0x28, 0, 0, 2, 1, 4, 0, 0, 5, 6, 7],
            KEEP.to_vec(),
        ];
        assert_eq!(sent(&device), light);
    }

    #[test]
    fn a_strix_go_speaks_its_own_way() {
        fn old(headset: &mut Fake, sent: &[u8]) -> Option<Vec<u8>> {
            let mut answer = vec![0; 64];
            answer[0] = GO_REPORT;
            if sent[3] == 0xFD {
                let power = &headset.pages[&[0x12, 0x07]];
                answer[1] = if headset.is_off { 0 } else { 0x1B };
                answer[9] = 0x0A;
                answer[11..13].copy_from_slice(&3850u16.to_le_bytes());
                answer[21..23].copy_from_slice(&(u16::from(power[0]) * 60).to_le_bytes());
            } else {
                headset.given.push(sent[1..12].to_vec());
                if sent[1] == 0x0A {
                    let minutes = u16::from_le_bytes([sent[10], sent[11]]) / 60;
                    headset.pages.insert([0x12, 0x07], vec![minutes as u8]);
                }
            }
            Some(answer)
        }
        let device = Answering::new(Fake::default(), old);
        let mut go = open(device.clone(), STRIX_GO, false).unwrap();
        assert_eq!(ids(&mut go), ["microphone-noise", "auto-off"]);
        let battery = go.battery().unwrap().unwrap();
        assert_eq!(
            (battery.level, battery.charging),
            (BatteryLevel::Percent(75), Charging::Charging)
        );
        go.set_option("auto-off", 30.into()).unwrap();
        go.set_option("microphone-noise", 1.into()).unwrap();
        let wanted = [
            vec![0x0A, 0, 0xFF, 4, 0x12, 0xF1, 5, 0x52, 0x0B, 0x08, 0x07],
            vec![0x08, 0, 0xFF, 4, 0x12, 0xF1, 3, 0x52, 0x0D, 0, 0],
        ];
        assert_eq!(sent(&device), wanted);
        device.state().is_off = true;
        assert!(is_silence(&go.battery().unwrap_err()));
    }

    #[test]
    fn only_these_collections_and_commands() {
        assert!(is_known(ASUS, 0x1AFA, 0xFF00) && !is_known(ASUS, 0x1AFA, 0x000C));
        assert!(is_known(ASUS, 0x1965, 0xFF53) && !is_known(ASUS, 0x1965, 0xFF00));
        assert!(is_known(ASUS, STRIX_GO, 0xFF07) && !is_known(ASUS, STRIX_GO, 0x000C));
        for forbidden in [
            &[0x50, 0x40][..],
            &[0x12, 0x21],
            &[0x41, 0x03, 0, 0, 1],
            &[0x41, 0x06, 0, 0, 1, 50],
            &[0x80, 0, 0x10, 0, 1, 3, 1, 1],
        ] {
            assert!(!is_allowed(forbidden));
        }
    }
}
