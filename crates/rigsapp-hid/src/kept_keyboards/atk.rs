//! ATK's magnetic keyboards (68, 60, RS6, RS7, RS8, EDGE, A87, A98, V75X) and those of its
//! neighbours MADLIONS and VELOTA.
//!
//! They use VIA's collection with commands of their own: a request is `[command, …]` in 32 bytes,
//! and the answer begins the same. Command 2 reads and 3 writes a setting, `[command, 0x96,
//! setting, …]`: an answer repeats those three bytes, then holds the value.
//!
//! What each key is comes from the keyboard's own table of keys, only read here: its maker's
//! program does not write it either.
//!
//! Left out: the effects, whose numbers nobody has written down, the colour of each key, the
//! areas that never act at both ends of a key, two keys that exclude each other, the four-step
//! keys, screens and calibration.

use std::time::{Duration, Instant};

use super::{KeptKeyboard, Shown, accepted, keycodes, merged, not_kept, refused};
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::logitech_hidpp20::{Error, Light};
use crate::razer::KeyDepth;
use crate::razer::keys::number_of;
use crate::small_makers::{Image, is_silence, silence};
use crate::transport::Transport;

pub const VENDOR: u16 = 0x373B;
pub const USAGE: (u16, u16) = (0xFF60, 0x61);

const LEN: usize = 32;
const TRIES: usize = 3;
const PATIENCE: Duration = Duration::from_millis(600);

const READ: u8 = 0x02;
const WRITE: u8 = 0x03;
const SET_LIGHTS: u8 = 0x07;
const GET_LIGHTS: u8 = 0x08;
const GET_KEYS: u8 = 0x12;
const OURS: u8 = 0x96;
const LIGHTS: u8 = 0x41;

const DEPTH: u8 = 0x03;
const RAPID: u8 = 0x07;
const FEATURES: u8 = 0x11;
const GAME: u8 = 0x1E;
const LIMITS: u8 = 0x24;
const LIGHTS_OFF: u8 = 0x26;
const RATE: u8 = 0x46;
/// Written before the rate: the keyboard starts again with the new one.
const RESTART: u8 = 0x4E;

/// Where the value is in an answer.
const VALUE: usize = 3;
/// How many bytes of keys one answer holds.
const KEYS_LEN: usize = 28;

const REPORT_RATE: &str = "report-rate";
const RATES: [i32; 4] = [8000, 4000, 2000, 1000];
const OFF_AFTER: &str = "lights-off-minutes";
const WASD_SWAP: &str = "wasd-swap";
const NO_WINDOWS: &str = "disable-windows";
const GAME_MODE: &str = "game-mode";
const RAINBOW_LIGHT: &str = "rainbow-light";
const LONGEST_WAIT: u8 = 60;

/// The longest press of the shortest of their switches, for a keyboard that does not say its own.
const TRAVEL: u8 = 33;
/// A tenth of a millimetre.
const TENTH: u16 = 100;

/// Where the pieces of an [`Image`] are; then one for each key.
const RATE_PLACE: u32 = 1;
const OFF_PLACE: u32 = 2;
const FEATURES_PLACE: u32 = 3;
const GAME_PLACE: u32 = 4;
const LIGHTS_PLACE: u32 = 5;
const KEY_PLACE: u32 = 0x1_0000;

/// Maker, name, rows and columns of the table of keys (0: unknown), USB numbers.
type Model = (&'static str, &'static str, u8, u8, &'static [u16]);

#[rustfmt::skip]
const MODELS: &[Model] = &[
    ("ATK", "RS7", 6, 16, &[0x1044]),
    ("ATK", "68 V2 Pro", 5, 15, &[0x1048]),
    ("MADLIONS", "MAD68 HE", 5, 15, &[0x105C]),
    ("ATK", "EDGE 60HE ULTIMATE", 5, 14, &[0x1082, 0x10AF, 0x10B0, 0x1114, 0x115F, 0x1160, 0x1161, 0x12EB]),
    ("ATK", "EDGE 75", 6, 15, &[0x108E, 0x1090, 0x1206]),
    ("ATK", "RS6 Ultra", 5, 15, &[0x109C, 0x109D, 0x109E, 0x1162, 0x1163, 0x1164, 0x11B8, 0x11B9, 0x11D6, 0x11E8, 0x11E9, 0x11EA, 0x11EB]),
    ("ATK", "68 V3", 5, 15, &[0x1112, 0x116B, 0x11E6]),
    ("ATK", "A87 PRO", 8, 16, &[0x111E, 0x111F, 0x1231]),
    ("ATK", "EDGE 63HE ULTIMATE", 5, 14, &[0x113B, 0x113C, 0x113D, 0x1168, 0x1169, 0x116A]),
    ("ATK", "A98", 8, 16, &[0x114D, 0x114E, 0x1151, 0x1152]),
    ("ATK", "RS7 V2 Ultra", 6, 15, &[0x1174, 0x1197, 0x1198, 0x11A8, 0x11AD, 0x11AE, 0x11AF, 0x11B0, 0x11BA, 0x11DA, 0x11DF, 0x1336]),
    ("ATK", "68 RX", 5, 15, &[0x119A, 0x11C0, 0x11C1]),
    ("ATK", "60 RX", 5, 14, &[0x11C5, 0x11C6, 0x11C7, 0x11FC]),
    ("ATK", "RS6 Air", 5, 15, &[0x11D0, 0x1209, 0x125B, 0x125C, 0x1294]),
    ("ATK", "RS7 TURBO", 6, 15, &[0x11E0, 0x11E1]),
    ("ATK", "RS6 +", 5, 15, &[0x120F, 0x1210, 0x12FE]),
    ("ATK", "RS7 Air", 6, 15, &[0x1220, 0x1221, 0x122B, 0x1257, 0x1258, 0x1295, 0x12C1, 0x1335, 0x1339]),
    ("ATK", "RS8 Air", 6, 17, &[0x122C, 0x12A0, 0x12A1, 0x12CA, 0x12CB]),
    ("ATK", "RS8 TURBO", 6, 17, &[0x122E, 0x122F]),
    ("ATK", "A87 Ultra", 6, 16, &[0x1241]),
    ("ATK", "A87 Ultra 2.4G", 6, 16, &[0x1242]),
    ("ATK", "A98 Ultra", 6, 18, &[0x1243]),
    ("ATK", "A98 Ultra 2.4G", 6, 18, &[0x1244]),
    ("ATK", "V75X Ultra", 6, 15, &[0x1247]),
    ("ATK", "V75X Ultra 2.4G", 6, 15, &[0x124B]),
    ("ATK", "RS8 Neo", 0, 0, &[0x1254]),
    ("ATK", "RS8 Neo 2.4G", 0, 0, &[0x1255]),
    ("ATK", "RS6 Cube", 5, 15, &[0x1259, 0x12F0]),
    ("VELOTA", "FUZZY 60 V2", 5, 14, &[0x125D, 0x1267]),
    ("ATK", "RS 63 Air", 5, 14, &[0x126A, 0x126B]),
    ("VELOTA", "FUZZY 63", 5, 15, &[0x12A6]),
    ("ATK", "keyboard", 0, 0, &[0x12AD, 0x12AE, 0x12C0, 0x12FC, 0x12FD]),
];

fn model(product: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.4.contains(&product))
}

pub fn is_known(product: u16) -> bool {
    model(product).is_some()
}

/// The only requests Rigsapp sends: the rest is firmware, calibration or not understood.
fn allowed(request: &[u8]) -> bool {
    match request {
        [READ, OURS, setting, ..] => {
            matches!(
                *setting,
                0 | DEPTH | RAPID | FEATURES | GAME | LIMITS | LIGHTS_OFF | RATE
            )
        }
        [WRITE, OURS, setting, ..] => {
            matches!(*setting, DEPTH | RAPID | FEATURES | GAME | LIGHTS_OFF | RATE | RESTART)
        }
        [SET_LIGHTS | GET_LIGHTS, LIGHTS, ..] | [GET_KEYS, ..] => true,
        _ => false,
    }
}

/// Where a key is in the table, and its HID usage.
#[derive(Debug, Clone, Copy)]
struct Key {
    row: u8,
    column: u8,
    usage: u8,
}

impl Key {
    fn place(self) -> u32 {
        KEY_PLACE | u32::from(self.row) << 8 | u32::from(self.column)
    }
}

pub struct Atk<T> {
    transport: T,
    model: &'static Model,
    firmware: String,
    serial: Option<String>,
    keys: Vec<Key>,
    /// The shortest and the longest press, in tenths of a millimetre.
    reach: (u8, u8),
    original: Option<Image>,
    /// The settings it did not answer for when it was opened.
    missing: Vec<u8>,
}

impl<T: Transport + Send> Atk<T> {
    pub fn connect(transport: T, product: u16, serial: Option<String>) -> Result<Self, Error> {
        let model = model(product).ok_or_else(|| refused("Rigsapp does not know this keyboard"))?;
        let mut keyboard = Self {
            transport,
            model,
            firmware: String::new(),
            serial,
            keys: Vec::new(),
            reach: (1, TRAVEL),
            original: None,
            missing: Vec::new(),
        };
        let told = keyboard.ask(&[READ, OURS, 0])?;
        keyboard.firmware = format!("{:X}.{:02X}", told[5], told[6]);
        if let Some(limits) = keyboard.setting(LIMITS, &[])? {
            let tenths = |at: usize| u8::try_from(u16::from_be_bytes([limits[at], limits[at + 1]]) / TENTH).ok();
            if let Some(longest @ 10..=50) = tenths(0) {
                keyboard.reach = (tenths(2).unwrap_or(1).clamp(1, 10), longest);
            }
        }
        keyboard.keys = keyboard.read_keys()?;
        for setting in [RATE, LIGHTS_OFF, FEATURES, GAME, DEPTH, RAPID] {
            let which = keyboard
                .keys
                .first()
                .map(|key| [key.row, key.column])
                .unwrap_or_default();
            let which: &[u8] = if matches!(setting, DEPTH | RAPID) { &which } else { &[] };
            if keyboard.setting(setting, which)?.is_none() {
                keyboard.missing.push(setting);
            }
        }
        match keyboard.ask(&[GET_LIGHTS, LIGHTS]) {
            Err(error) if is_silence(&error) => keyboard.missing.push(LIGHTS),
            other => drop(other?),
        }
        Ok(keyboard)
    }

    /// The answer to a request, told from other traffic by how it begins.
    fn ask(&mut self, request: &[u8]) -> Result<Vec<u8>, Error> {
        if !allowed(request) || request.len() > LEN {
            return Err(refused(format!(
                "request {:02X} is not one Rigsapp may send",
                request[0]
            )));
        }
        let mut report = vec![0];
        report.extend(request);
        report.resize(1 + LEN, 0);
        let repeated = if matches!(request[0], READ | WRITE) { 3 } else { 1 };
        for _ in 0..TRIES {
            while self.transport.read(Duration::ZERO)?.is_some() {}
            self.transport.write(&report)?;
            let end = Instant::now() + PATIENCE;
            while let Some(answer) = self.transport.read(end.saturating_duration_since(Instant::now()))? {
                if answer.len() >= LEN && answer[..repeated] == report[1..=repeated] {
                    return Ok(answer);
                }
            }
        }
        Err(silence())
    }

    /// What follows the name of a setting; `None`: this keyboard does not answer for it.
    fn setting(&mut self, setting: u8, which: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        if self.missing.contains(&setting) {
            return Ok(None);
        }
        let mut request = vec![READ, OURS, setting];
        request.extend(which);
        match self.ask(&request) {
            Ok(mut answer) => Ok(Some(answer.split_off(VALUE))),
            Err(error) if is_silence(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn read_keys(&mut self) -> Result<Vec<Key>, Error> {
        let (rows, columns) = (self.model.2, self.model.3);
        let len = 2 * usize::from(rows) * usize::from(columns);
        let mut table = Vec::with_capacity(len);
        while table.len() < len {
            let [low, high] = u16::try_from(table.len()).unwrap_or_default().to_le_bytes();
            let count = KEYS_LEN.min(len - table.len());
            let answer = self.ask(&[GET_KEYS, high, low, u8::try_from(count).unwrap_or_default()])?;
            table.extend(&answer[4..4 + count]);
        }
        let places = (0..rows).flat_map(|row| (0..columns).map(move |column| (row, column)));
        Ok(places
            .zip(table.chunks_exact(2))
            .filter_map(|((row, column), code)| {
                let usage = keycodes::plain_key(u16::from_be_bytes([code[0], code[1]]))?;
                Some(Key { row, column, usage })
            })
            .collect())
    }

    /// A piece of an [`Image`]; `None`: this keyboard has no such thing.
    fn piece(&mut self, place: u32) -> Result<Option<Vec<u8>>, Error> {
        let short = |value: Option<Vec<u8>>, len: usize| value.map(|value| value[..len].to_vec());
        Ok(match place {
            RATE_PLACE => short(self.setting(RATE, &[])?, 1).filter(|rate| usize::from(rate[0]) < RATES.len()),
            OFF_PLACE => short(self.setting(LIGHTS_OFF, &[])?, 1),
            FEATURES_PLACE => short(self.setting(FEATURES, &[])?, 5),
            GAME_PLACE => short(self.setting(GAME, &[])?, 1),
            LIGHTS_PLACE if self.missing.contains(&LIGHTS) => None,
            LIGHTS_PLACE => Some(self.ask(&[GET_LIGHTS, LIGHTS])?[2..10].to_vec()),
            key => {
                let [column, row, ..] = key.to_le_bytes();
                let (Some(depth), Some(rapid)) = (
                    self.setting(DEPTH, &[row, column])?,
                    self.setting(RAPID, &[row, column])?,
                ) else {
                    return Ok(None);
                };
                // Press, then whether Rapid Trigger is on, release and press again.
                Some([&depth[2..4], &rapid[2..7]].concat())
            }
        })
    }

    fn write_piece(&mut self, place: u32, wanted: &[u8]) -> Result<bool, Error> {
        let Some(now) = self.piece(place)? else {
            return Err(refused("this keyboard has no such setting"));
        };
        if now == wanted {
            return Ok(false);
        }
        if now.len() != wanted.len() {
            return Err(refused("this is not what the keyboard expects"));
        }
        let write = |setting: u8, value: &[u8]| [&[WRITE, OURS, setting], value].concat();
        match place {
            RATE_PLACE => {
                self.ask(&write(RESTART, &[1]))?;
                self.ask(&write(RATE, wanted))?;
                return match self.piece(place)? {
                    // It is starting again.
                    None => Ok(true),
                    Some(kept) if kept == wanted => Ok(true),
                    Some(_) => Err(not_kept("the change")),
                };
            }
            OFF_PLACE => drop(self.ask(&write(LIGHTS_OFF, wanted))?),
            FEATURES_PLACE => drop(self.ask(&write(FEATURES, wanted))?),
            GAME_PLACE => drop(self.ask(&write(GAME, wanted))?),
            LIGHTS_PLACE => drop(self.ask(&[&[SET_LIGHTS, LIGHTS], wanted].concat())?),
            key => {
                let [column, row, ..] = key.to_le_bytes();
                if now[..2] != wanted[..2] {
                    self.ask(&write(DEPTH, &[row, column, wanted[0], wanted[1]]))?;
                }
                if now[2..] != wanted[2..] {
                    self.ask(&write(RAPID, &[&[row, column], &wanted[2..]].concat()))?;
                }
            }
        }
        if self.piece(place)?.as_deref() != Some(wanted) {
            return Err(not_kept("the change"));
        }
        Ok(true)
    }

    fn options(&mut self) -> Result<Vec<DeviceOption>, Error> {
        let mut options = Vec::new();
        if let Some(rate) = self.piece(RATE_PLACE)? {
            options.push(DeviceOption::choice(REPORT_RATE, RATES, RATES[usize::from(rate[0])]));
        }
        if let Some(features) = self.piece(FEATURES_PLACE)? {
            options.push(DeviceOption::switch(WASD_SWAP, features[1] != 0));
            options.push(DeviceOption::switch(NO_WINDOWS, features[3] != 0));
        }
        if let Some(game) = self.piece(GAME_PLACE)? {
            options.push(DeviceOption::switch(GAME_MODE, game[0] != 0));
        }
        if let Some(lights) = self.piece(LIGHTS_PLACE)? {
            options.push(DeviceOption::switch(RAINBOW_LIGHT, lights[7] != 0));
        }
        if let Some(minutes) = self.piece(OFF_PLACE)? {
            let longest = i32::from(minutes[0].max(LONGEST_WAIT));
            options.push(DeviceOption::range(OFF_AFTER, (0, longest, 1), i32::from(minutes[0])));
        }
        Ok(options)
    }

    fn shown_depths(&mut self) -> Result<Vec<KeyDepth>, Error> {
        let tenths = |high: u8, low: u8| {
            let rounded = (u16::from_be_bytes([high, low]).saturating_add(TENTH / 2)) / TENTH;
            u8::try_from(rounded).unwrap_or(u8::MAX).max(1)
        };
        let mut depths = Vec::with_capacity(self.keys.len());
        for key in self.keys.clone() {
            let Some(bytes) = self.piece(key.place())? else {
                return Ok(Vec::new());
            };
            depths.push(KeyDepth {
                key: number_of(key.usage),
                press: tenths(bytes[0], bytes[1]),
                rapid: if bytes[2] == 0 { 0 } else { tenths(bytes[3], bytes[4]) },
            });
        }
        Ok(depths)
    }

    fn places(&self) -> Vec<u32> {
        let common = [RATE_PLACE, OFF_PLACE, FEATURES_PLACE, GAME_PLACE, LIGHTS_PLACE];
        // The rate last: the keyboard starts again after it.
        let common = common
            .into_iter()
            .skip(1)
            .chain(self.keys.iter().map(|key| key.place()));
        common.chain([RATE_PLACE]).collect()
    }
}

impl<T: Transport + Send> KeptKeyboard for Atk<T> {
    fn maker(&self) -> &'static str {
        self.model.0
    }

    fn name(&self) -> &str {
        self.model.1
    }

    fn serial(&self) -> Option<&str> {
        self.serial.as_deref()
    }

    fn firmware(&self) -> Option<&str> {
        Some(&self.firmware)
    }

    fn remember(&mut self, original: Image) {
        self.original = Some(original);
    }

    fn read(&mut self) -> Result<Shown, Error> {
        let depths = self.shown_depths()?;
        Ok(Shown {
            options: self.options()?,
            travel: if depths.is_empty() { 0 } else { self.reach.1 },
            depths,
            ..Shown::default()
        })
    }

    fn set_option(&mut self, id: &str, value: OptionValue) -> Result<(), Error> {
        let number = accepted(&self.options()?, id, value)?;
        let byte = u8::try_from(number).unwrap_or_default();
        let (place, at, byte) = match id {
            REPORT_RATE => {
                let code = RATES.iter().position(|rate| *rate == number);
                (RATE_PLACE, 0, u8::try_from(code.unwrap_or(3)).unwrap_or(3))
            }
            WASD_SWAP => (FEATURES_PLACE, 1, byte),
            NO_WINDOWS => (FEATURES_PLACE, 3, byte),
            GAME_MODE => (GAME_PLACE, 0, byte),
            RAINBOW_LIGHT => (LIGHTS_PLACE, 7, byte),
            OFF_AFTER => (OFF_PLACE, 0, byte),
            _ => return Err(refused(format!("this keyboard has no setting \"{id}\""))),
        };
        let mut wanted = self.piece(place)?.ok_or_else(silence)?;
        wanted[at] = byte;
        self.write_piece(place, &wanted)?;
        Ok(())
    }

    fn set_depths(&mut self, wanted: Option<&[KeyDepth]>) -> Result<(), Error> {
        let Some(wanted) = wanted else {
            // As they were before Rigsapp.
            let original = self.original.clone().unwrap_or_default();
            for (place, bytes) in original.pieces.iter().filter(|(place, _)| *place >= KEY_PLACE) {
                self.write_piece(*place, bytes)?;
            }
            return Ok(());
        };
        let now = self.shown_depths()?;
        let after = merged(&now, wanted, self.reach.1, self.reach.0)?;
        for ((key, before), after) in self.keys.clone().into_iter().zip(&now).zip(&after) {
            if before == after {
                continue;
            }
            let mut bytes = self.piece(key.place())?.ok_or_else(silence)?;
            let units = |tenths: u8| (u16::from(tenths) * TENTH).to_be_bytes();
            if before.press != after.press {
                bytes[..2].copy_from_slice(&units(after.press));
            }
            bytes[2] = u8::from(after.rapid != 0);
            if after.rapid != 0 && before.rapid != after.rapid {
                bytes[3..5].copy_from_slice(&units(after.rapid));
                bytes[5..7].copy_from_slice(&units(after.rapid));
            }
            self.write_piece(key.place(), &bytes)?;
        }
        Ok(())
    }

    fn set_light(&mut self, _light: &Light) -> Result<(), Error> {
        Err(refused("Rigsapp does not know this keyboard's effects"))
    }

    fn read_image(&mut self) -> Result<Image, Error> {
        let mut pieces = Vec::new();
        for place in self.places() {
            if let Some(bytes) = self.piece(place)? {
                pieces.push((place, bytes));
            }
        }
        Ok(Image { pieces })
    }

    fn put_back(&mut self, image: &Image) -> Result<usize, Error> {
        let known = self.places();
        if !image.pieces.iter().all(|(place, _)| known.contains(place)) {
            return Err(refused("this backup is not from this model"));
        }
        let mut changed = 0;
        for (place, bytes) in &image.pieces {
            changed += usize::from(self.write_piece(*place, bytes)?);
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::fake::Answering;

    /// What it keeps, by setting (and key), and what it was written.
    #[derive(Default)]
    struct Fake {
        kept: BTreeMap<Vec<u8>, Vec<u8>>,
        writes: Vec<Vec<u8>>,
    }

    /// Two rows of keys, as on a MAD68 HE: the number of each is its place, but for Fn.
    fn code(place: usize) -> u16 {
        if place == 70 {
            0x5221
        } else {
            4 + u16::try_from(place).unwrap()
        }
    }

    fn answer(state: &mut Fake, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (1 + LEN, 0));
        let mut told = report[1..].to_vec();
        let key_len = if matches!(told[2], DEPTH | RAPID) { 2 } else { 0 };
        let name = told[2..3 + key_len].to_vec();
        match told[0] {
            READ if told[2] == 0 => told[5..7].copy_from_slice(&[0x01, 0x06]),
            READ => {
                let value = state.kept.get(&name).or_else(|| state.kept.get(&name[..1]))?;
                told[3 + key_len..][..value.len()].copy_from_slice(value);
            }
            WRITE => {
                state.writes.push(told[2..12].to_vec());
                state.kept.insert(name, told[3 + key_len..][..5].to_vec());
            }
            GET_LIGHTS => told[2..10].copy_from_slice(&state.kept[&vec![LIGHTS]]),
            SET_LIGHTS => drop(state.kept.insert(vec![LIGHTS], told[2..10].to_vec())),
            GET_KEYS => {
                let at = usize::from(u16::from_be_bytes([told[1], told[2]]));
                for (n, byte) in told[4..].iter_mut().enumerate() {
                    *byte = code((at + n) / 2).to_be_bytes()[(at + n) % 2];
                }
            }
            other => panic!("command {other:02X}"),
        }
        Some(told)
    }

    fn mad68() -> (Atk<Answering<Fake>>, Answering<Fake>) {
        let mut state = Fake::default();
        for (setting, value) in [
            (DEPTH, vec![0, 150]),
            (RAPID, vec![0, 0, 50, 0, 50]),
            (FEATURES, vec![1, 0, 0, 0, 1, 2]),
            (GAME, vec![0]),
            (LIMITS, vec![0; 12]),
            (LIGHTS_OFF, vec![5]),
            (RATE, vec![0]),
            (LIGHTS, vec![3, 0, 2, 255, 0, 0, 4, 0]),
        ] {
            state.kept.insert(vec![setting], value);
        }
        let device = Answering::new(state, answer);
        (Atk::connect(device.clone(), 0x105C, None).unwrap(), device)
    }

    fn value(keyboard: &mut Atk<Answering<Fake>>, id: &str) -> Option<i32> {
        let shown = keyboard.read().unwrap();
        let option = shown.options.iter().find(|option| option.id == id)?;
        option.value.number()
    }

    #[test]
    fn only_these_requests_are_sent() {
        for setting in 0..=u8::MAX {
            assert_eq!(
                allowed(&[WRITE, OURS, setting]),
                [DEPTH, RAPID, FEATURES, GAME, LIGHTS_OFF, RATE, RESTART].contains(&setting)
            );
        }
        for command in (0..=u8::MAX).filter(|command| ![READ, WRITE].contains(command)) {
            let is_known = [SET_LIGHTS, GET_LIGHTS, GET_KEYS].contains(&command);
            assert_eq!(allowed(&[command, LIGHTS]), is_known);
        }
        assert!(!allowed(&[WRITE, 0x05, 1]));
    }

    #[test]
    fn numbers_are_named_once() {
        let mut numbers: Vec<u16> = MODELS.iter().flat_map(|model| model.4).copied().collect();
        let count = numbers.len();
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!((numbers.len(), count), (108, 108));
    }

    #[test]
    fn settings_are_read_and_kept() {
        let (mut keyboard, device) = mad68();
        assert_eq!((keyboard.maker(), keyboard.name()), ("MADLIONS", "MAD68 HE"));
        assert_eq!(keyboard.firmware(), Some("1.06"));
        for (id, before, after) in [
            (REPORT_RATE, 8000, 1000),
            (OFF_AFTER, 5, 0),
            (WASD_SWAP, 0, 1),
            (NO_WINDOWS, 0, 1),
            (GAME_MODE, 0, 1),
            (RAINBOW_LIGHT, 0, 1),
        ] {
            assert_eq!(value(&mut keyboard, id), Some(before), "{id}");
            keyboard.set_option(id, after.into()).unwrap();
            assert_eq!(value(&mut keyboard, id), Some(after), "{id}");
        }
        // The rest of the block stays: two keys at once, the lit area.
        assert_eq!(device.state().kept[&vec![FEATURES]], [1, 1, 0, 1, 1]);
        assert!(keyboard.set_option(REPORT_RATE, 500.into()).is_err());
    }

    #[test]
    fn a_key_gets_its_own_depth_and_goes_back() {
        let (mut keyboard, device) = mad68();
        let original = keyboard.read_image().unwrap();
        keyboard.remember(original.clone());
        let shown = keyboard.read().unwrap();
        // Fn is not one of them.
        assert_eq!((shown.depths.len(), shown.travel), (74, TRAVEL));
        let key = number_of(0x1A);
        assert_eq!(
            shown.depths.iter().find(|depth| depth.key == key),
            Some(&KeyDepth {
                key,
                press: 2,
                rapid: 0
            })
        );
        let wanted = KeyDepth {
            key,
            press: 12,
            rapid: 3,
        };
        keyboard.set_depths(Some(&[wanted])).unwrap();
        assert!(keyboard.read().unwrap().depths.contains(&wanted));
        // W is on the second row; nothing else was written.
        assert_eq!(
            device.state().writes,
            [
                vec![DEPTH, 1, 7, 0x04, 0xB0, 0, 0, 0, 0, 0],
                vec![RAPID, 1, 7, 1, 0x01, 0x2C, 0x01, 0x2C, 0, 0]
            ]
        );
        assert_eq!(keyboard.put_back(&original).unwrap(), 1);
        assert_eq!(keyboard.put_back(&original).unwrap(), 0);
        keyboard.set_depths(Some(&[wanted])).unwrap();
        keyboard.set_depths(None).unwrap();
        assert_eq!(keyboard.read_image().unwrap(), original);
    }
}
