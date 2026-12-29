//! What Sony's controllers take from the PC and forget when they are turned off: their lights,
//! how hard they vibrate, what holds the triggers of a DualSense. They never tell it: until the
//! user chose, what is shown is what a new one does. A game that sets the same things wins while it
//! runs.
//!
//! By Bluetooth, only a controller that already sends its full reports takes them without a
//! change of mode, which would take it away from the games that read it the old way.
//!
//! Each message says which parts it changes: nothing else is ever touched, sound, microphone and
//! motors included.

use super::{PERCENT, SIDES, percent, units};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::{DeviceOption, OptionKind, OptionValue};
use crate::small_makers::field::Field;
use crate::transport::Transport;

pub use super::dualsense_edge::SONY;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    DualShock4,
    DualSense,
    DualSenseEdge,
}

impl Model {
    pub fn of(vendor: u16, product: u16) -> Option<Self> {
        match (vendor, product) {
            (SONY, 0x05C4 | 0x09CC) => Some(Self::DualShock4),
            (SONY, 0x0CE6) => Some(Self::DualSense),
            (SONY, super::dualsense_edge::EDGE) => Some(Self::DualSenseEdge),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::DualShock4 => "DualShock 4",
            Self::DualSense => "DualSense",
            Self::DualSenseEdge => "DualSense Edge",
        }
    }
}

/// What Rigsapp gives, in an order of its own.
type State = [u8; 17];
const WHOLE: (u32, usize) = (0, 17);

const COLOUR: usize = 0;
/// The lights under the touchpad: a player's, or none.
const PLAYER: usize = 3;
const BRIGHTNESS: usize = 4;
const MICROPHONE: usize = 5;
/// By how many eighths each is weaker.
const VIBRATION: usize = 6;
const TRIGGERS: usize = 7;
/// For each trigger: its effect, where it starts, its strength, its speed.
const EFFECTS: [usize; 2] = [8, 12];
/// How long the light bar of a DualShock 4 stays on, then off when it blinks.
const BLINK: usize = 16;

/// Blue, as Windows' games know it.
const NEW: State = [0, 0, 64, 0, 0, 0, 0, 0, 0, 2, 5, 20, 0, 2, 5, 20, 0];

/// The effects of the triggers: the same numbers as the other makers'.
mod effect {
    pub const NONE: u8 = 0;
    /// The same force all along.
    pub const PEDAL: u8 = 1;
    /// A point that gives way.
    pub const SHOT: u8 = 3;
    pub const VIBRATION: u8 = 5;
}

fn strength(id: &str, at: usize) -> Field {
    Field::new(
        id,
        OptionKind::Range {
            min: 1,
            max: 8,
            step: 1,
        },
        WHOLE,
        move |bytes| Some(8 - i32::from(bytes[at])),
        move |bytes, value| {
            bytes[at] = u8::try_from(8 - value).ok()?;
            Some(())
        },
    )
}

fn trigger(side: usize) -> Vec<Field> {
    let at = EFFECTS[side];
    let prefix = format!("{}-trigger-effect", SIDES[side]);
    let on = move |bytes: &[u8]| bytes[at] != effect::NONE;
    let knob = |name: &str, place: usize, least: i32, most: i32| {
        let kind = OptionKind::Range {
            min: least,
            max: most,
            step: 1,
        };
        Field::new(
            format!("{prefix}-{name}"),
            kind,
            WHOLE,
            move |bytes| Some(bytes[at + place].into()),
            move |bytes, value| {
                bytes[at + place] = u8::try_from(value).ok()?;
                Some(())
            },
        )
    };
    let codes = [effect::NONE, effect::PEDAL, effect::SHOT, effect::VIBRATION].map(|code| (code, code.into()));
    vec![
        Field::codes(prefix.clone(), WHOLE, at, &codes),
        knob("zone", 1, 0, 9).only_if(on),
        knob("force", 2, 1, 8).only_if(on),
        knob("hertz", 3, 1, 60).only_if(move |bytes| bytes[at] == effect::VIBRATION),
    ]
}

fn fields(model: Model) -> Vec<Field> {
    let mut fields = vec![Field::colour("light-bar", WHOLE, COLOUR, |_| {})];
    if model == Model::DualShock4 {
        fields.push(Field::new(
            "light-blink",
            PERCENT,
            WHOLE,
            |bytes| Some(percent(bytes[BLINK].into(), 255)),
            |bytes, value| {
                bytes[BLINK] = u8::try_from(units(value, 255)).ok()?;
                Some(())
            },
        ));
        return fields;
    }
    let same = |codes: std::ops::RangeInclusive<u8>| codes.map(|code| (code, code.into())).collect::<Vec<_>>();
    fields.push(Field::codes("light-player", WHOLE, PLAYER, &same(0..=5)));
    fields.push(Field::codes("light-player-brightness", WHOLE, BRIGHTNESS, &same(0..=2)));
    fields.push(Field::codes("light-microphone", WHOLE, MICROPHONE, &same(0..=2)));
    fields.push(strength("vibration-strength", VIBRATION));
    fields.push(strength("trigger-effects-strength", TRIGGERS));
    fields.extend((0..2).flat_map(trigger));
    fields
}

/// What the triggers of a DualSense are sent.
fn encode_trigger(knobs: &[u8]) -> [u8; 11] {
    let [kind, start, force, speed] = [knobs[0], knobs[1].min(9), knobs[2].clamp(1, 8), knobs[3]];
    let mut out = [0; 11];
    match kind {
        effect::PEDAL | effect::VIBRATION => {
            let from_start = (start..10).map(|zone| (1u16 << zone, u32::from(force - 1) << (3 * zone)));
            let (zones, forces) = from_start.fold((0, 0), |all, zone| (all.0 | zone.0, all.1 | zone.1));
            out[0] = if kind == effect::PEDAL { 0x21 } else { 0x26 };
            out[1..3].copy_from_slice(&u16::to_le_bytes(zones));
            out[3..7].copy_from_slice(&u32::to_le_bytes(forces));
            if kind == effect::VIBRATION {
                out[9] = speed;
            }
        }
        effect::SHOT => {
            let start = start.clamp(2, 7);
            out[0] = 0x25;
            out[1..3].copy_from_slice(&(1u16 << start | 1 << (start + 1)).to_le_bytes());
            out[3] = force - 1;
        }
        _ => out[0] = 5,
    }
    out
}

/// The part of a DualSense's message that changes `before` into `now`.
fn encode_dualsense(before: &State, now: &State) -> [u8; 47] {
    let mut out = [0; 47];
    let changed = |at: std::ops::Range<usize>| before[at.clone()] != now[at];
    // Right first.
    for (side, bit, at) in [(1, 4, 10), (0, 8, 21)] {
        let knobs = EFFECTS[side]..EFFECTS[side] + 4;
        if changed(knobs.clone()) {
            out[0] |= bit;
            out[at..at + 11].copy_from_slice(&encode_trigger(&now[knobs]));
        }
    }
    if changed(MICROPHONE..MICROPHONE + 1) {
        out[1] |= 1;
        out[8] = now[MICROPHONE];
    }
    if changed(COLOUR..COLOUR + 3) {
        out[1] |= 4;
        out[44..47].copy_from_slice(&now[COLOUR..COLOUR + 3]);
    }
    if changed(PLAYER..PLAYER + 1) {
        out[1] |= 0x10;
        out[43] = [0, 0b00100, 0b01010, 0b10101, 0b11011, 0b11111][usize::from(now[PLAYER].min(5))];
    }
    if changed(VIBRATION..TRIGGERS + 1) {
        out[1] |= 0x40;
        out[36] = now[VIBRATION] | now[TRIGGERS] << 4;
    }
    if changed(BRIGHTNESS..BRIGHTNESS + 1) {
        out[38] |= 1;
        out[42] = now[BRIGHTNESS];
    }
    out
}

/// The same for a DualShock 4, from its flags.
fn encode_dualshock(before: &State, now: &State) -> [u8; 10] {
    let mut out = [0; 10];
    if before[COLOUR..COLOUR + 3] != now[COLOUR..COLOUR + 3] {
        out[0] |= 2;
        out[5..8].copy_from_slice(&now[COLOUR..COLOUR + 3]);
    }
    if before[BLINK] != now[BLINK] {
        out[0] |= 4;
        out[8..10].fill(now[BLINK]);
    }
    out
}

fn seal(report: &mut [u8]) {
    let mut crc = crc32fast::Hasher::new();
    crc.update(&[0xA2]);
    let end = report.len() - 4;
    crc.update(&report[..end]);
    report[end..].copy_from_slice(&crc.finalize().to_le_bytes());
}

fn report(model: Model, bluetooth: bool, before: &State, now: &State) -> Vec<u8> {
    let mut report = vec![0; if bluetooth { 78 } else { 48 }];
    match (model, bluetooth) {
        (Model::DualShock4, false) => {
            report.truncate(32);
            report[0] = 5;
            report[1..11].copy_from_slice(&encode_dualshock(before, now));
        }
        (Model::DualShock4, true) => {
            report[..2].copy_from_slice(&[0x11, 0xC0]);
            report[3..13].copy_from_slice(&encode_dualshock(before, now));
        }
        (_, false) => {
            report[0] = 2;
            report[1..].copy_from_slice(&encode_dualsense(before, now));
        }
        (_, true) => {
            report[0] = 0x31;
            report[2] = 0x10;
            report[3..50].copy_from_slice(&encode_dualsense(before, now));
            if report[4] & 0x14 != 0 {
                // Takes its lights from what it shows when it connects.
                report[4] |= 8;
            }
        }
    }
    if bluetooth {
        seal(&mut report);
    }
    report
}

/// A controller, and what Rigsapp gave it.
pub struct SonyPad<T: Transport> {
    transport: T,
    model: Model,
    bluetooth: bool,
    state: State,
    fields: Vec<Field>,
}

impl<T: Transport> SonyPad<T> {
    pub fn new(transport: T, model: Model, bluetooth: bool) -> Self {
        Self {
            transport,
            model,
            bluetooth,
            state: NEW,
            fields: fields(model),
        }
    }

    pub fn options(&self) -> Vec<DeviceOption> {
        self.fields
            .iter()
            .filter_map(|field| {
                let value = field.value(&self.state)?;
                Some(DeviceOption::new(&field.id, field.kind.clone(), value))
            })
            .collect()
    }

    fn with(&self, id: &str, value: OptionValue) -> Result<State, Error> {
        let mut state = self.state;
        let field = self.fields.iter().find(|field| field.id == id);
        let field = field.ok_or_else(|| Error::Refused(format!("this device has no setting \"{id}\"")))?;
        if !DeviceOption::new(&field.id, field.kind.clone(), value).accepts(value) {
            return Err(Error::Refused(format!(
                "the device does not take {value:?} for \"{id}\""
            )));
        }
        field.put(&mut state, value)?;
        Ok(state)
    }

    /// What it was given before, by this program or an earlier one: nothing is sent.
    pub fn recall<'a>(&mut self, given: impl IntoIterator<Item = (&'a str, OptionValue)>) {
        for (id, value) in given {
            if let Ok(state) = self.with(id, value) {
                self.state = state;
            }
        }
    }

    pub fn set_option(&mut self, id: &str, value: OptionValue) -> Result<DeviceOption, Error> {
        let state = self.with(id, value)?;
        self.send(state)?;
        let options = self.options();
        let now = options.into_iter().find(|option| option.id == id);
        now.ok_or_else(|| Error::Refused("this setting is gone".to_owned()))
    }

    /// Gives it all of `wanted`, in one message.
    pub fn give<'a>(&mut self, wanted: impl IntoIterator<Item = (&'a str, OptionValue)>) -> Result<(), Error> {
        let before = self.state;
        self.recall(wanted);
        let now = std::mem::replace(&mut self.state, before);
        self.send(now)
    }

    fn send(&mut self, now: State) -> Result<(), Error> {
        if now != self.state {
            self.transport
                .write(&report(self.model, self.bluetooth, &self.state, &now))?;
            self.state = now;
        }
        Ok(())
    }
}

#[cfg(windows)]
pub fn open(collection: &crate::listing::Collection) -> Result<SonyPad<crate::hid_transport::HidTransport>, Error> {
    let model = Model::of(collection.vendor_id, collection.product_id)
        .ok_or_else(|| Error::Refused("an unknown model".to_owned()))?;
    let (transport, bluetooth) = crate::gamepad::outputs(collection)?;
    Ok(SonyPad::new(transport, model, bluetooth))
}

#[cfg(not(windows))]
pub fn open(_: &crate::listing::Collection) -> Result<SonyPad<crate::hid_transport::HidTransport>, Error> {
    Err(Error::Refused("only on Windows".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Rgb;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::onboard::LedEffect;

    type Heard = Answering<Vec<Vec<u8>>>;

    fn pad(model: Model, bluetooth: bool) -> (SonyPad<Heard>, Heard) {
        let fake = Answering::new(Vec::new(), |sent: &mut Vec<Vec<u8>>, report: &[u8]| {
            sent.push(report.to_vec());
            None
        });
        (SonyPad::new(fake.clone(), model, bluetooth), fake)
    }

    fn colour(red: u8, green: u8, blue: u8) -> OptionValue {
        OptionValue::Light(LedEffect::Fixed {
            color: Rgb::new(red, green, blue),
        })
    }

    #[test]
    fn only_what_changes_is_sent() {
        let (mut pad, fake) = pad(Model::DualSense, false);
        pad.set_option("light-bar", colour(1, 2, 3)).unwrap();
        pad.set_option("light-bar", colour(1, 2, 3)).unwrap();
        pad.set_option("vibration-strength", 4.into()).unwrap();
        pad.set_option("light-player", 2.into()).unwrap();
        let sent = fake.state();
        assert_eq!(sent.len(), 3);
        let (first, second, third) = (&sent[0], &sent[1], &sent[2]);
        assert_eq!((first[..3].to_vec(), &first[45..48]), (vec![2, 0, 4], &[1, 2, 3][..]));
        assert_eq!((second[1], second[2], second[37]), (0, 0x40, 4));
        assert_eq!((third[2], third[44]), (0x10, 0b01010));
        assert!(second[3..37].iter().chain(&second[38..]).all(|byte| *byte == 0));
    }

    #[test]
    fn a_trigger_resists_from_where_the_user_chose() {
        let (mut pad, fake) = pad(Model::DualSenseEdge, false);
        assert!(pad.set_option("left-trigger-effect-force", 9.into()).is_err());
        pad.recall([
            ("left-trigger-effect-zone", 3.into()),
            ("left-trigger-effect-force", 5.into()),
        ]);
        for kind in [1, 3, 5, 0] {
            pad.set_option("left-trigger-effect", kind.into()).unwrap();
        }
        let sent = fake.state();
        assert!(sent.iter().all(|report| report[1] == 8 && report[11..22] == [0; 11]));
        // Zones 3 to 9, each at 4.
        assert_eq!(sent[0][22..29], [0x21, 0xF8, 3, 0, 0x48, 0x92, 0x24]);
        assert_eq!(sent[1][22..26], [0x25, 0x18, 0, 4]);
        assert_eq!((sent[2][22], sent[2][31]), (0x26, 20));
        assert_eq!(sent[3][22..33], [5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn a_controller_that_comes_back_gets_all_at_once() {
        let (mut pad, fake) = pad(Model::DualShock4, true);
        pad.give([
            ("light-bar", colour(9, 8, 7)),
            ("light-blink", 100.into()),
            ("gone", 1.into()),
        ])
        .unwrap();
        pad.give([]).unwrap();
        let sent = fake.state();
        assert_eq!(sent.len(), 1);
        let report = &sent[0];
        assert_eq!(
            (report.len(), &report[..13]),
            (78, &[0x11, 0xC0, 0, 6, 0, 0, 0, 0, 9, 8, 7, 255, 255][..])
        );
        let mut again = report.clone();
        seal(&mut again);
        assert_eq!(again, *report);
    }

    #[test]
    fn every_setting_takes_all_it_offers() {
        for model in [Model::DualShock4, Model::DualSense] {
            let (mut pad, _) = pad(model, true);
            for side in SIDES {
                if model != Model::DualShock4 {
                    pad.set_option(&format!("{side}-trigger-effect"), 5.into()).unwrap();
                }
            }
            for option in pad.options() {
                let values: Vec<i32> = match option.kind {
                    OptionKind::Choice(values) => values,
                    OptionKind::Range { min, max, step } => (min..=max).step_by(step as usize).collect(),
                    _ => continue,
                };
                for value in values {
                    let now = pad.set_option(&option.id, value.into());
                    if let Ok(now) = now {
                        assert_eq!(now.value, value.into(), "{}", option.id);
                    }
                }
            }
        }
    }
}
