//! Keychron's keyboards that Keychron Launcher or VIA can set: K, Q, V, C and B series with QMK,
//! and the Hall-effect ones (HE). Those of other makers that VIA can set speak the same way:
//! [`via`](super::via).
//!
//! A request is 32 bytes, without a report ID; the answer starts with the same command. Two
//! languages share that channel: VIA's (what each key types, the lights) and Keychron's own,
//! `A9 <request>`, for the depths of the HE. A command a keyboard does not know comes back as `FF`.
//!
//! A QMK keyboard has layers: 0 and 1 for a Mac, 2 and 3 for Windows, alone and with Fn. Rigsapp
//! only changes those of Windows. Which key is where comes from the Mac's, which it leaves alone.
//! Another maker's has them in the other order, or only two: the order of the Alt and Windows
//! keys tells, and which key is where is read before Rigsapp changes anything.
//!
//! How the keys are wired is known for the HE only. For the others, it is found by reading the
//! same keys in two ways, by row and column and by place in memory; a keyboard where the two do
//! not agree on one answer is left alone.
//!
//! Left out: several actions along one press, opposite keys (what their modes mean is not
//! documented), gamepad and calibration of the HE; macros, colours key by key, debounce and
//! polling rate of all.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use super::keychron_models::{Matrix, Travel, hall_effect};
use super::keycodes::{self, plain_key};
use super::via::RGB_MATRIX;
use super::{
    BRIGHTNESS, Job, KNOB_LEFT, KNOB_RIGHT, KeptKeyboard, KeyJob, Layer, Live, PROFILE, Shown, accepted, colour_in,
    from_percent, merged, not_kept, refused, to_percent, via,
};
use crate::color::Rgb;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::logitech_hidpp20::{Direction, Error, Light, LightKind, Lights};
use crate::razer::keys::number_of;
use crate::razer::{KeyDepth, Remap};
use crate::small_makers::{Image, silence};
use crate::transport::Transport;

pub const KEYCHRON: u16 = 0x3434;
pub const MAKER: &str = "Keychron";
/// The receiver of its wireless keyboards: the keyboard says itself which one it is.
const RECEIVER: u16 = 0xD030;

const SIZE: usize = 32;
const TIMEOUT: Duration = Duration::from_millis(500);
/// What a keyboard answers to a command it does not know.
const UNKNOWN: u8 = 0xFF;

const PROTOCOL: u8 = 0x01;
const GET_KEY: u8 = 0x04;
const SET_KEY: u8 = 0x05;
const SET_LIGHT: u8 = 0x07;
const GET_LIGHT: u8 = 0x08;
const KEEP_LIGHTS: u8 = 0x09;
const LAYERS: u8 = 0x11;
const READ_KEYS: u8 = 0x12;
const GET_KNOB: u8 = 0x14;
const SET_KNOB: u8 = 0x15;
const FIRMWARE: u8 = 0xA1;
const KEY_COLOURS: u8 = 0xA8;
const HALL: u8 = 0xA9;

/// The requests after [`KEY_COLOURS`], as Keychron publishes them. All of it stays in the keyboard's
/// RAM until a request that Rigsapp never sends.
const COLOURS_VERSION: u8 = 0x01;
const COLOURS_PLACES: u8 = 0x06;
const COLOURS_WAY: u8 = 0x07;
const SET_COLOURS_WAY: u8 = 0x08;
const COLOURS_OF: u8 = 0x09;
const SET_COLOURS: u8 = 0x0A;
/// The keys show their own colours, without a motion.
const STEADY: u8 = 0;
/// The most keys in a request.
const COLOURS_AT_ONCE: usize = 9;
const NO_LED: u8 = 0xFF;

/// The requests after [`HALL`].
const HALL_VERSION: u8 = 0x01;
const HALL_PROFILES: u8 = 0x10;
const HALL_CHOOSE: u8 = 0x11;
const HALL_READ: u8 = 0x12;
const HALL_TRAVEL: u8 = 0x14;
const HALL_KEEP: u8 = 0x1F;

const LIGHT_BRIGHTNESS: u8 = 1;
const LIGHT_EFFECT: u8 = 2;
const LIGHT_SPEED: u8 = 3;
const LIGHT_COLOUR: u8 = 4;
/// Before, the lights were asked in another way.
const FIRST_PROTOCOL_WITH_LIGHTS: u8 = 11;

const EFFECT: &str = "light-effect";
const SPEED: &str = "light-speed";
/// The last effect of the K3 Max, the only list documented.
const LAST_EFFECT: u8 = 24;

const WINDOWS: u8 = 2;
const WINDOWS_FN: u8 = 3;
const KEYS_A_READ: u16 = 14;
const HALL_A_READ: u16 = 26;

/// The parts of an [`Image`]: a layer, a way to turn the knob in a layer, a value of the lights,
/// a profile's depths.
const LAYER_PLACE: u32 = 0x100;
const KNOB_PLACE: u32 = 0x200;
const LIGHT_PLACE: u32 = 0x300;
const HALL_PLACE: u32 = 0x400;
/// In what [`Keychron::own_light`] returns: the way of the keys' colours, then the colours themselves.
const WAY_PLACE: u32 = 0x500;
const COLOURS_PLACE: u32 = 0x501;
const LIGHT_VALUES: [u8; 4] = [LIGHT_COLOUR, LIGHT_SPEED, LIGHT_BRIGHTNESS, LIGHT_EFFECT];

/// What differs from one maker, or model, to the other.
#[derive(Debug, Clone)]
pub struct Board {
    pub maker: &'static str,
    /// It has Keychron's own requests and codes.
    pub is_keychron: bool,
    /// The layers Rigsapp may change: keys alone, and with Fn.
    pub alone: u8,
    pub with_fn: u8,
    /// VIA's number of its lights.
    pub channel: u8,
    /// The number of the effects that are also a [`Light`].
    pub kinds: Vec<(u8, LightKind)>,
    /// `(number in the keyboard, number on the page)`.
    pub effects: Vec<(u8, i32)>,
}

impl Board {
    fn keychron() -> Self {
        Self {
            maker: MAKER,
            is_keychron: true,
            alone: WINDOWS,
            with_fn: WINDOWS_FN,
            channel: RGB_MATRIX,
            kinds: vec![
                (0, LightKind::Off),
                (1, LightKind::Colours),
                (2, LightKind::Breathing),
                (4, LightKind::Cycle),
                (5, LightKind::Wave),
                (18, LightKind::Reactive),
                (22, LightKind::Ripple),
            ],
            effects: (0..=LAST_EFFECT).map(|effect| (effect, i32::from(effect))).collect(),
        }
    }

    fn lights(&self) -> Lights {
        let kinds: Vec<LightKind> = self.kinds.iter().map(|(_, kind)| *kind).collect();
        Lights::of_kinds(&kinds, Vec::new())
    }
}

/// Whether Rigsapp may send this request.
fn allowed(board: &Board, request: &[u8]) -> bool {
    match request {
        [PROTOCOL | GET_KEY | LAYERS | READ_KEYS | GET_KNOB, ..] => true,
        [FIRMWARE, ..] => board.is_keychron,
        // Only the layers of Windows.
        [SET_KEY | SET_KNOB, layer, ..] => [board.alone, board.with_fn].contains(layer),
        [GET_LIGHT | SET_LIGHT | KEEP_LIGHTS, channel, ..] => *channel == board.channel,
        [KEY_COLOURS, request, ..] if board.is_keychron => matches!(
            *request,
            COLOURS_VERSION | COLOURS_PLACES | COLOURS_WAY | SET_COLOURS_WAY | COLOURS_OF | SET_COLOURS
        ),
        [HALL, request, ..] if board.is_keychron => matches!(
            *request,
            HALL_VERSION | HALL_PROFILES | HALL_CHOOSE | HALL_READ | HALL_TRAVEL | HALL_KEEP
        ),
        _ => false,
    }
}

/// How the keys of a model are wired, once found: it does not change.
static FOUND: Mutex<Option<HashMap<(u16, u16), Matrix>>> = Mutex::new(None);

#[derive(Debug, Clone, Copy)]
struct Key {
    number: u8,
    /// Its HID usage: what it types when it is new.
    usage: u8,
    row: u8,
    column: u8,
}

/// The magnetic keys.
#[derive(Debug, Clone, Copy)]
struct Hall {
    version: u8,
    travel: Travel,
    profiles: u8,
    /// How many of its steps make a tenth of a millimetre.
    steps: u16,
}

/// What a magnetic key is set to, in the keyboard's steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Depth {
    /// 0: as the whole profile; 1: a depth; 2: with Rapid Trigger.
    mode: u8,
    press: u16,
    rapid_press: u16,
    rapid_release: u16,
    /// Several actions, analog…: 0 for a plain key.
    advanced: u8,
}

impl Depth {
    fn is_like(self, other: Self) -> bool {
        self.mode == other.mode
            && (self.mode == 0 || self.press == other.press)
            && (self.mode != 2 || (self.rapid_press, self.rapid_release) == (other.rapid_press, other.rapid_release))
    }
}

pub struct Keychron<T> {
    transport: T,
    board: Board,
    name: String,
    serial: Option<String>,
    firmware: Option<String>,
    protocol: u8,
    layers: u8,
    matrix: Matrix,
    keys: Vec<Key>,
    hall: Option<Hall>,
    has_knob: bool,
    original: Option<Image>,
    /// The LED of each key, by its number, on a keyboard that takes a colour for each.
    leds: Vec<(u8, u8)>,
}

fn word(bytes: &[u8]) -> u16 {
    match *bytes {
        [high, low, ..] => u16::from_be_bytes([high, low]),
        _ => 0,
    }
}

fn words(bytes: &[u8]) -> Vec<u16> {
    bytes.chunks_exact(2).map(word).collect()
}

/// The hue and saturation of a colour; its brightness is the lights' own.
fn hue_of(colour: Rgb) -> [u8; 2] {
    let [red, green, blue] = colour.to_bytes().map(i32::from);
    let most = red.max(green).max(blue);
    let spread = most - red.min(green).min(blue);
    if spread == 0 {
        return [0, 0];
    }
    // Six parts of 43 steps, as QMK reads it.
    let part = |ahead: i32, behind: i32| (43 * (ahead - behind)) / spread;
    let hue = match most {
        _ if most == red => part(green, blue),
        _ if most == green => 86 + part(blue, red),
        _ => 171 + part(red, green),
    };
    [
        u8::try_from(hue.rem_euclid(256)).unwrap_or_default(),
        u8::try_from(255 * spread / most).unwrap_or(u8::MAX),
    ]
}

fn from_hue([hue, saturation]: [u8; 2]) -> Rgb {
    let (hue, saturation) = (i32::from(hue), i32::from(saturation));
    let place = hue * 6 / 256;
    let within = hue * 6 - place * 256;
    let low = 255 - saturation;
    let up = low + saturation * within / 255;
    let down = 255 - saturation * within / 255;
    let [red, green, blue] = match place {
        0 => [255, up, low],
        1 => [down, 255, low],
        2 => [low, 255, up],
        3 => [low, down, 255],
        4 => [up, low, 255],
        _ => [255, low, down],
    }
    .map(|part| u8::try_from(part.clamp(0, 255)).unwrap_or_default());
    Rgb::new(red, green, blue)
}

impl<T: Transport + Send> Keychron<T> {
    fn unknown(transport: T, board: Board, serial: Option<String>) -> Self {
        Self {
            transport,
            board,
            name: String::new(),
            serial,
            firmware: None,
            protocol: 0,
            layers: 0,
            matrix: Matrix { rows: 0, columns: 0 },
            keys: Vec::new(),
            hall: None,
            has_knob: false,
            original: None,
            leds: Vec::new(),
        }
    }

    /// The same for another maker's.
    pub fn connect_via(
        transport: T,
        (vendor_id, product_id): (u16, u16),
        usb_name: Option<&str>,
        serial: Option<String>,
    ) -> Result<Self, Error> {
        let (board, name, matrix) = via::board(vendor_id, product_id, usb_name);
        let mut keyboard = Self::unknown(transport, board, serial);
        keyboard.name = name;
        keyboard.protocol = keyboard.needed(&[PROTOCOL], 1)?[2];
        keyboard.layers = keyboard.needed(&[LAYERS], 1)?[1];
        keyboard.matrix = match matrix {
            Some(matrix) => matrix,
            None => keyboard.known_matrix((vendor_id, product_id))?,
        };
        let first = keyboard.layer(0)?;
        if keyboard.layers > WINDOWS_FN && keyboard.is_for_mac(&first) == Some(true) {
            let third = keyboard.layer(WINDOWS)?;
            if keyboard.is_for_mac(&third) == Some(false) {
                keyboard.use_layers(WINDOWS);
            }
        }
        let alone = keyboard.layer(keyboard.board.alone)?;
        keyboard.keys = keyboard.plain_keys(&alone);
        keyboard.find_knob()?;
        Ok(keyboard)
    }

    fn use_layers(&mut self, alone: u8) {
        (self.board.alone, self.board.with_fn) = (alone, alone + 1);
    }

    /// Whether the left Alt comes before the left Windows key, as on a Mac's.
    fn is_for_mac(&self, codes: &[u16]) -> Option<bool> {
        let row = codes.chunks(usize::from(self.matrix.columns)).last()?;
        let place = |usage: u16| row.iter().position(|code| *code == usage);
        Some(place(0xE2)? < place(0xE3)?)
    }

    /// The plain keys of a layer Rigsapp has not changed, each once.
    fn plain_keys(&self, codes: &[u16]) -> Vec<Key> {
        let mut keys: Vec<Key> = Vec::new();
        for (place, code) in codes.iter().enumerate() {
            if let Some(usage) = plain_key(*code)
                && !keys.iter().any(|key| key.usage == usage)
            {
                let columns = usize::from(self.matrix.columns);
                keys.push(Key {
                    number: number_of(usage),
                    usage,
                    row: u8::try_from(place / columns).unwrap_or_default(),
                    column: u8::try_from(place % columns).unwrap_or_default(),
                });
            }
        }
        keys
    }

    /// Asks the keyboard who it is, and finds its keys.
    pub fn connect(
        transport: T,
        product_id: u16,
        usb_name: Option<&str>,
        serial: Option<String>,
    ) -> Result<Self, Error> {
        let mut keyboard = Self::unknown(transport, Board::keychron(), serial);
        let version = keyboard.needed(&[PROTOCOL], 1)?;
        keyboard.protocol = version[2];
        // Behind a receiver, the keyboard says which one it is.
        let own = (word(&version[3..]) == KEYCHRON).then(|| word(&version[5..]));
        let product_id = match own {
            Some(own) if product_id == RECEIVER => own,
            _ => product_id,
        };
        let usb_name = usb_name.unwrap_or_default().trim();
        let short = usb_name.strip_prefix(MAKER).unwrap_or(usb_name).trim();
        keyboard.name = if short.is_empty() || short.starts_with("Link") {
            format!("Keyboard {product_id:04X}")
        } else {
            short.to_owned()
        };
        keyboard.layers = keyboard.needed(&[LAYERS], 1)?[1];
        keyboard.firmware = match keyboard.ask(&[FIRMWARE], 1) {
            Ok(answer) => answer.and_then(|answer| text(&answer[1..])),
            Err(Error::Timeout { .. }) => None,
            Err(error) => return Err(error),
        };
        match hall_effect(product_id) {
            Some((matrix, travel)) => {
                keyboard.matrix = matrix;
                keyboard.hall = keyboard.find_hall(travel)?;
            }
            None => keyboard.matrix = keyboard.known_matrix((KEYCHRON, product_id))?,
        }
        keyboard.find_keys()?;
        keyboard.find_knob()?;
        // Behind its receiver, pictures would cost it its battery.
        if product_id != RECEIVER {
            keyboard.find_leds()?;
        }
        Ok(keyboard)
    }

    /// A request about the colours of the keys; the answer from its first value.
    fn colours_ask(&mut self, request: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        let mut whole = vec![KEY_COLOURS];
        whole.extend(request);
        // It says there whether it did it.
        let done = |answer: &[u8]| answer[2] == 0;
        Ok(self
            .ask(&whole, 2)?
            .filter(|answer| done(answer))
            .map(|answer| answer[3..].to_vec()))
    }

    fn colours_tell(&mut self, request: &[u8]) -> Result<Vec<u8>, Error> {
        self.colours_ask(request)?
            .ok_or_else(|| refused("the keyboard did not take the colours of its keys"))
    }

    fn find_leds(&mut self) -> Result<(), Error> {
        if self.protocol < FIRST_PROTOCOL_WITH_LIGHTS || self.colours_ask(&[COLOURS_VERSION])?.is_none() {
            return Ok(());
        }
        let mut leds = Vec::new();
        for row in 0..self.matrix.rows {
            let keys: Vec<Key> = self.keys.iter().filter(|key| key.row == row).copied().collect();
            let mask = keys
                .iter()
                .filter(|key| key.column < 24)
                .fold(0u32, |mask, key| mask | 1 << key.column);
            let [a, b, c, _] = mask.to_le_bytes();
            let Some(places) = self.colours_ask(&[COLOURS_PLACES, row, a, b, c])? else {
                continue;
            };
            leds.extend(keys.iter().filter_map(|key| {
                let led = places.get(usize::from(key.column)).filter(|_| key.column < 24)?;
                (*led != NO_LED).then_some((key.number, *led))
            }));
        }
        leds.sort_unstable_by_key(|(_, led)| *led);
        self.leds = leds;
        Ok(())
    }

    /// Has the keyboard show the colours of its keys, at full brightness, for now.
    fn show_key_colours(&mut self) -> Result<(), Error> {
        self.colours_tell(&[SET_COLOURS_WAY, STEADY])?;
        self.tell_light(LIGHT_BRIGHTNESS, [u8::MAX, 0])?;
        // The two last effects are the colours of the keys, then those of parts of the keyboard. Beyond
        // the last, the keyboard takes the last: that is how its number is known.
        self.tell_light(LIGHT_EFFECT, [u8::MAX, 0])?;
        let last = self.light_value(LIGHT_EFFECT)?.map_or(0, |[last, _]| last);
        if !(3..u8::MAX).contains(&last) {
            return Err(refused(
                "the keyboard does not say how it shows the colours of its keys",
            ));
        }
        self.tell_light(LIGHT_EFFECT, [last - 1, 0])?;
        Ok(())
    }

    fn led_count(&self) -> usize {
        self.leds.last().map_or(0, |(_, led)| usize::from(*led) + 1)
    }

    /// Shown until the keyboard loses its power, unless [`Self::keep_lights`] follows.
    fn tell_light(&mut self, value: u8, [first, second]: [u8; 2]) -> Result<(), Error> {
        self.needed(&[SET_LIGHT, self.board.channel, value, first, second], 3)?;
        Ok(())
    }

    /// Colours as the keyboard counts them, hue, saturation and brightness, from the first LED.
    fn give_colours(&mut self, colours: &[[u8; 3]], before: &[[u8; 3]]) -> Result<(), Error> {
        for (part, some) in colours.chunks(COLOURS_AT_ONCE).enumerate() {
            let first = part * COLOURS_AT_ONCE;
            if before.get(first..first + some.len()) == Some(some) {
                continue;
            }
            let mut request = vec![SET_COLOURS, first as u8, some.len() as u8];
            request.extend(some.as_flattened());
            self.colours_tell(&request)?;
        }
        Ok(())
    }

    fn picture(&self, picture: &[(u8, Rgb)]) -> Vec<[u8; 3]> {
        if picture.is_empty() {
            return Vec::new();
        }
        let mut colours = vec![[0; 3]; self.led_count()];
        for (key, led) in &self.leds {
            if let Some(colour) = colour_in(picture, *key) {
                let [hue, saturation] = hue_of(colour);
                let most = colour.to_bytes().into_iter().max().unwrap_or_default();
                colours[usize::from(*led)] = [hue, saturation, most];
            }
        }
        colours
    }

    fn find_knob(&mut self) -> Result<(), Error> {
        let alone = self.board.alone;
        self.has_knob = self.layers > self.board.with_fn
            && self.knob(alone, true)?.is_some_and(|code| code != 0)
            && self.knob(alone, false)?.is_some_and(|code| code != 0);
        Ok(())
    }

    /// Sends a request; the answer starts with its first `same` bytes. `None`: the keyboard does
    /// not know this request.
    fn ask(&mut self, request: &[u8], same: usize) -> Result<Option<Vec<u8>>, Error> {
        if !allowed(&self.board, request) {
            return Err(refused(format!("request {request:02X?} is not one Rigsapp may send")));
        }
        while self.transport.read(Duration::ZERO)?.is_some() {}
        let mut report = vec![0; SIZE + 1];
        report[1..=request.len()].copy_from_slice(request);
        self.transport.write(&report)?;
        for _ in 0..32 {
            let Some(answer) = self.transport.read(TIMEOUT)? else {
                return Err(silence());
            };
            if answer.len() < SIZE {
                continue;
            }
            if answer[0] == UNKNOWN {
                return Ok(None);
            }
            if answer[..same] == request[..same] {
                return Ok(Some(answer));
            }
        }
        Err(silence())
    }

    fn needed(&mut self, request: &[u8], same: usize) -> Result<Vec<u8>, Error> {
        self.ask(request, same)?
            .ok_or_else(|| refused(format!("the keyboard does not know request {:02X}", request[0])))
    }

    fn code(&mut self, layer: u8, row: u8, column: u8) -> Result<u16, Error> {
        Ok(word(&self.needed(&[GET_KEY, layer, row, column], 4)?[4..]))
    }

    /// Codes from the `first` of the memory.
    fn codes(&mut self, first: u16, count: u16) -> Result<Vec<u16>, Error> {
        let mut codes = Vec::new();
        for at in (0..count).step_by(usize::from(KEYS_A_READ)) {
            let [high, low] = ((first + at) * 2).to_be_bytes();
            let bytes = (count - at).min(KEYS_A_READ) * 2;
            let len = bytes.to_le_bytes()[0];
            let answer = self.needed(&[READ_KEYS, high, low, len], 4)?;
            codes.extend(words(&answer[4..4 + usize::from(bytes)]));
        }
        Ok(codes)
    }

    fn keys_a_layer(&self) -> u16 {
        u16::from(self.matrix.rows) * u16::from(self.matrix.columns)
    }

    fn layer(&mut self, layer: u8) -> Result<Vec<u16>, Error> {
        let count = self.keys_a_layer();
        self.codes(u16::from(layer) * count, count)
    }

    fn place(&self, key: Key) -> usize {
        usize::from(key.row) * usize::from(self.matrix.columns) + usize::from(key.column)
    }

    fn known_matrix(&mut self, numbers: (u16, u16)) -> Result<Matrix, Error> {
        let known = |found: &Option<HashMap<(u16, u16), Matrix>>| found.as_ref()?.get(&numbers).copied();
        if let Some(matrix) = known(&FOUND.lock().unwrap_or_else(PoisonError::into_inner)) {
            return Ok(matrix);
        }
        let matrix = self.find_matrix()?;
        let mut found = FOUND.lock().unwrap_or_else(PoisonError::into_inner);
        found.get_or_insert_default().insert(numbers, matrix);
        Ok(matrix)
    }

    /// Only one width puts the second and third rows where they are in memory, then only one
    /// height the third layer.
    fn find_matrix(&mut self) -> Result<Matrix, Error> {
        const WIDEST: u8 = 24;
        const HIGHEST: u8 = 8;
        const ROWS: u8 = 3;
        let unsure = || refused("the way this keyboard's keys are wired could not be found");
        if self.layers <= WINDOWS_FN {
            return Err(unsure());
        }
        let mut read = |layer: u8| -> Result<Vec<Vec<u16>>, Error> {
            (0..ROWS)
                .map(|row| (0..WIDEST).map(|column| self.code(layer, row, column)).collect())
                .collect()
        };
        let (mac, windows) = (read(0)?, read(WINDOWS)?);
        let matches = |rows: &[Vec<u16>], memory: &[u16], columns: u8| {
            let columns = usize::from(columns);
            rows.iter()
                .zip(memory.chunks(columns))
                .all(|(row, there)| row[..columns] == *there)
        };
        let memory = self.codes(0, u16::from(ROWS) * u16::from(WIDEST))?;
        let mut widths = (4..=WIDEST).filter(|columns| matches(&mac, &memory, *columns));
        let (Some(columns), None) = (widths.next(), widths.next()) else {
            return Err(unsure());
        };
        let mut found = None;
        for rows in ROWS..=HIGHEST {
            let first = u16::from(WINDOWS) * u16::from(rows) * u16::from(columns);
            let there = self.codes(first, u16::from(ROWS) * u16::from(columns))?;
            if matches(&windows, &there, columns) && found.replace(rows).is_some() {
                return Err(unsure());
            }
        }
        let rows = found.ok_or_else(unsure)?;
        Ok(Matrix { rows, columns })
    }

    /// Which key is at each place, as the layers of the Mac tell.
    fn find_keys(&mut self) -> Result<(), Error> {
        let mac = self.layer(0)?;
        let mac_fn = if self.layers > 1 { self.layer(1)? } else { Vec::new() };
        let windows = if self.layers > WINDOWS_FN {
            self.layer(WINDOWS)?
        } else {
            Vec::new()
        };
        let first_custom = match self.protocol {
            12.. => 0x7E00,
            11 => 0x7F00,
            _ => 0x5F80,
        };
        let last_row = self.matrix.rows - 1;
        self.keys.clear();
        for row in 0..self.matrix.rows {
            for column in 0..self.matrix.columns {
                let place = usize::from(row) * usize::from(self.matrix.columns) + usize::from(column);
                let on_mac = mac[place];
                let usage = match plain_key(on_mac) {
                    // Option and Command are the other way round on a PC.
                    Some(usage @ (0xE2 | 0xE3 | 0xE6 | 0xE7)) => Some(usage ^ 1),
                    Some(usage) => Some(usage),
                    // Keychron's own Option and Command, left then right, are the first ones.
                    None if row == last_row && (first_custom..first_custom + 4).contains(&on_mac) => {
                        Some([0xE3, 0xE7, 0xE2, 0xE6][usize::from(on_mac - first_custom)])
                    }
                    // F1 to F12 need Fn on a Mac.
                    None => [&mac_fn, &windows]
                        .into_iter()
                        .find_map(|layer| plain_key(*layer.get(place)?)),
                };
                if let Some(usage) = usage
                    && !self.keys.iter().any(|key| key.usage == usage)
                {
                    self.keys.push(Key {
                        number: number_of(usage),
                        usage,
                        row,
                        column,
                    });
                }
            }
        }
        Ok(())
    }

    fn knob(&mut self, layer: u8, right: bool) -> Result<Option<u16>, Error> {
        let answer = self.ask(&[GET_KNOB, layer, 0, u8::from(right)], 4)?;
        Ok(answer.map(|answer| word(&answer[4..])))
    }

    /// Writes what a key does, for good, and reads it again.
    fn write_code(&mut self, layer: u8, row: u8, column: u8, code: u16) -> Result<bool, Error> {
        if self.code(layer, row, column)? == code {
            return Ok(false);
        }
        let [high, low] = code.to_be_bytes();
        self.needed(&[SET_KEY, layer, row, column, high, low], 4)?;
        if self.code(layer, row, column)? == code {
            Ok(true)
        } else {
            Err(not_kept("the key's new job"))
        }
    }

    fn write_knob(&mut self, layer: u8, right: bool, code: u16) -> Result<bool, Error> {
        if self.knob(layer, right)? == Some(code) {
            return Ok(false);
        }
        let [high, low] = code.to_be_bytes();
        self.needed(&[SET_KNOB, layer, 0, u8::from(right), high, low], 4)?;
        if self.knob(layer, right)? == Some(code) {
            Ok(true)
        } else {
            Err(not_kept("the knob's new job"))
        }
    }

    /// The two bytes of a value of the lights; most have one.
    fn light_value(&mut self, value: u8) -> Result<Option<[u8; 2]>, Error> {
        if self.protocol < FIRST_PROTOCOL_WITH_LIGHTS {
            return Ok(None);
        }
        // One colour: only its brightness can be asked.
        if self.board.kinds.is_empty() && value != LIGHT_BRIGHTNESS {
            return Ok(None);
        }
        let answer = self.ask(&[GET_LIGHT, self.board.channel, value], 3)?;
        Ok(answer.map(|answer| [answer[3], if value == LIGHT_COLOUR { answer[4] } else { 0 }]))
    }

    fn write_light(&mut self, value: u8, wanted: [u8; 2]) -> Result<bool, Error> {
        if self.light_value(value)? == Some(wanted) {
            return Ok(false);
        }
        self.needed(&[SET_LIGHT, self.board.channel, value, wanted[0], wanted[1]], 3)?;
        // Many keep it on a scale of their own: it comes back close.
        let is_close = |now: [u8; 2]| match value {
            LIGHT_BRIGHTNESS => now[0].abs_diff(wanted[0]) <= 3,
            _ => now == wanted,
        };
        if !self.light_value(value)?.is_some_and(is_close) {
            return Err(refused("the keyboard did not take this light"));
        }
        Ok(true)
    }

    /// Shows a light the keyboard has; returns whether it is another.
    fn show(&mut self, light: &Light) -> Result<bool, Error> {
        if !self.board.lights().accepts(light) {
            return Err(refused("the keyboard cannot show this light"));
        }
        let (kind, colour) = match light {
            Light::Off => (LightKind::Off, None),
            Light::Colours { everywhere, .. } => (LightKind::Colours, Some(*everywhere)),
            Light::Breathing { colour, .. } => (LightKind::Breathing, Some(*colour)),
            Light::Cycle { .. } => (LightKind::Cycle, None),
            Light::Wave { .. } => (LightKind::Wave, None),
            Light::Reactive { colour } => (LightKind::Reactive, Some(*colour)),
            Light::Ripple { colour } => (LightKind::Ripple, Some(*colour)),
            Light::Starlight { colour } => (LightKind::Starlight, Some(*colour)),
            Light::Painted { .. } => return Err(refused("the keyboard cannot show this light")),
        };
        let known = self.board.kinds.iter().find(|(_, known)| *known == kind);
        let effect = known.ok_or_else(|| refused("the keyboard cannot show this light"))?.0;
        let mut changed = false;
        if let Some(colour) = colour {
            changed |= self.write_light(LIGHT_COLOUR, hue_of(colour))?;
        }
        changed |= self.write_light(LIGHT_EFFECT, [effect, 0])?;
        if kind != LightKind::Off && self.light_value(LIGHT_BRIGHTNESS)? == Some([0, 0]) {
            changed |= self.write_light(LIGHT_BRIGHTNESS, [u8::MAX, 0])?;
        }
        Ok(changed)
    }

    fn keep_lights(&mut self) -> Result<(), Error> {
        self.needed(&[KEEP_LIGHTS, self.board.channel], 2)?;
        Ok(())
    }

    fn hall_ask(&mut self, request: &[u8]) -> Result<Vec<u8>, Error> {
        let mut whole = vec![HALL];
        whole.extend(request);
        self.needed(&whole, 2)
    }

    /// A request that changes something: the answer holds 0 when it is done.
    fn hall_tell(&mut self, request: &[u8]) -> Result<(), Error> {
        match self.hall_ask(request)?[2] {
            0 => Ok(()),
            why => Err(refused(format!("the keyboard refused the change ({why})"))),
        }
    }

    /// `None`: its firmware does not know this language, or a version Rigsapp does not.
    fn find_hall(&mut self, travel: Travel) -> Result<Option<Hall>, Error> {
        let Some(answer) = self.ask(&[HALL, HALL_VERSION], 2)? else {
            return Ok(None);
        };
        let version = answer[2];
        if !(1..=5).contains(&version) {
            return Ok(None);
        }
        let info = self.hall_ask(&[HALL_PROFILES])?;
        let size = u16::from_le_bytes([info[4], info[5]]);
        let steps = match info[8] {
            2 if version == 5 => 10,
            3 if version == 5 => 100,
            _ => 1,
        };
        let hall = Hall {
            version,
            travel,
            profiles: info[3],
            steps,
        };
        let keys = usize::from(self.keys_a_layer()) + 1;
        let fits = keys * hall.slot_len() <= usize::from(size) && (1..=8).contains(&hall.profiles);
        Ok(fits.then_some(hall))
    }

    fn profile(&mut self, hall: Hall) -> Result<u8, Error> {
        let profile = self.hall_ask(&[HALL_PROFILES])?[2];
        if profile < hall.profiles {
            Ok(profile)
        } else {
            Err(Error::Malformed("the keyboard does not say its profile"))
        }
    }

    /// The part of a profile that holds the depths: the general one, then each key's.
    fn depth_bytes(&mut self, hall: Hall, profile: u8) -> Result<Vec<u8>, Error> {
        let len = (self.keys_a_layer() + 1) * u16::try_from(hall.slot_len()).unwrap_or_default();
        let mut bytes = Vec::new();
        for at in (0..len).step_by(usize::from(HALL_A_READ)) {
            let part = (len - at).min(HALL_A_READ);
            let [low, high] = at.to_le_bytes();
            let answer = self.hall_ask(&[HALL_READ, profile, low, high, part.to_le_bytes()[0]])?;
            bytes.extend(&answer[6..6 + usize::from(part)]);
        }
        Ok(bytes)
    }

    fn depths(&mut self, hall: Hall, profile: u8) -> Result<Vec<Depth>, Error> {
        let bytes = self.depth_bytes(hall, profile)?;
        Ok(bytes
            .chunks_exact(hall.slot_len())
            .map(|slot| hall.decode(slot))
            .collect())
    }

    /// The keys without a special job, and how deep each acts.
    fn shown_depths(&self, hall: Hall, depths: &[Depth]) -> Vec<(Key, KeyDepth)> {
        self.keys
            .iter()
            .filter_map(|&key| {
                let own = depths[self.place(key) + 1];
                let used = if own.mode == 0 { depths[0] } else { own };
                (own.advanced == 0).then(|| {
                    let shown = KeyDepth {
                        key: key.number,
                        press: hall.tenths(used.press),
                        rapid: if used.mode == 2 {
                            hall.tenths(used.rapid_press).max(1)
                        } else {
                            0
                        },
                    };
                    (key, shown)
                })
            })
            .collect()
    }

    /// Gives keys, by place, their depths: those with the same together.
    fn write_depths(&mut self, hall: Hall, profile: u8, wanted: &[(usize, Depth)]) -> Result<bool, Error> {
        let now = self.depths(hall, profile)?;
        let mut kinds: Vec<(Depth, Vec<usize>)> = Vec::new();
        for &(place, depth) in wanted {
            if now[place + 1].is_like(depth) {
                continue;
            }
            match kinds.iter_mut().find(|(known, _)| *known == depth) {
                Some((_, places)) => places.push(place),
                None => kinds.push((depth, vec![place])),
            }
        }
        if kinds.is_empty() {
            return Ok(false);
        }
        for (depth, places) in &kinds {
            let mut request = vec![HALL_TRAVEL, profile, depth.mode];
            for value in [depth.press, depth.rapid_press, depth.rapid_release] {
                let [low, high] = value.to_le_bytes();
                request.push(low);
                if hall.version == 5 {
                    request.push(high);
                } else if high != 0 {
                    return Err(refused("this depth is more than the keyboard takes"));
                }
            }
            // These keys only, by a bit each: three bytes a row.
            request.push(0);
            let mut bits = [0u8; 24];
            for place in places {
                let columns = usize::from(self.matrix.columns);
                let (row, column) = (place / columns, place % columns);
                bits[3 * row + column / 8] |= 1 << (column % 8);
            }
            // The last bytes of a longer request do not fit: they are rows no keyboard has.
            let room = SIZE - 1 - request.len();
            if bits[room.min(24)..].iter().any(|bits| *bits != 0) {
                return Err(refused("this keyboard has more rows than expected"));
            }
            request.extend(&bits[..room.min(24)]);
            self.hall_tell(&request)?;
        }
        let now = self.depths(hall, profile)?;
        if wanted.iter().any(|&(place, depth)| !now[place + 1].is_like(depth)) {
            return Err(not_kept("the depths"));
        }
        self.hall_tell(&[HALL_KEEP, profile])?;
        Ok(true)
    }

    fn options(&mut self) -> Result<Vec<DeviceOption>, Error> {
        let mut options = Vec::new();
        if let Some(hall) = self.hall
            && hall.profiles > 1
        {
            let profile = i32::from(self.profile(hall)?) + 1;
            let all: Vec<i32> = (1..=i32::from(hall.profiles)).collect();
            options.push(DeviceOption::choice(PROFILE, all, profile));
        }
        let Some([brightness, _]) = self.light_value(LIGHT_BRIGHTNESS)? else {
            return Ok(options);
        };
        options.push(DeviceOption::range(BRIGHTNESS, (0, 100, 1), to_percent(brightness)));
        if let Some([effect, _]) = self.light_value(LIGHT_EFFECT)? {
            let mut all: Vec<i32> = self.board.effects.iter().map(|(_, shown)| *shown).collect();
            let known = self.board.effects.iter().find(|(number, _)| *number == effect);
            match known {
                Some((_, shown)) => options.push(DeviceOption::choice(EFFECT, all, *shown)),
                None if self.board.is_keychron => {
                    all.push(i32::from(effect));
                    options.push(DeviceOption::choice(EFFECT, all, i32::from(effect)));
                }
                None => {}
            }
        }
        if let Some([speed, _]) = self.light_value(LIGHT_SPEED)? {
            options.push(DeviceOption::range(SPEED, (0, 100, 1), to_percent(speed)));
        }
        Ok(options)
    }

    fn light(&mut self) -> Result<Option<(Lights, Option<Light>)>, Error> {
        let (Some([effect, _]), Some(colour)) = (self.light_value(LIGHT_EFFECT)?, self.light_value(LIGHT_COLOUR)?)
        else {
            return Ok(None);
        };
        let colour = from_hue(colour);
        // These have no duration nor brightness of their own here.
        let (period_ms, brightness) = (4000, 100);
        let kind = self.board.kinds.iter().find(|(number, _)| *number == effect);
        let light = kind.and_then(|(_, kind)| {
            Some(match kind {
                LightKind::Off => Light::Off,
                LightKind::Colours => Light::Colours {
                    everywhere: colour,
                    keys: Vec::new(),
                },
                LightKind::Breathing => Light::Breathing {
                    colour,
                    period_ms,
                    brightness,
                },
                LightKind::Cycle => Light::Cycle { period_ms, brightness },
                LightKind::Wave => Light::Wave {
                    period_ms,
                    brightness,
                    direction: Direction::Right,
                },
                LightKind::Reactive => Light::Reactive { colour },
                LightKind::Ripple => Light::Ripple { colour },
                LightKind::Starlight => Light::Starlight { colour },
                LightKind::Painted => return None,
            })
        });
        Ok(Some((self.board.lights(), light)))
    }

    /// What a key does with Fn that Rigsapp did not choose.
    fn original_code(&self, layer: u8, place: usize) -> Option<u16> {
        let image = self.original.as_ref()?;
        let (_, bytes) = image
            .pieces
            .iter()
            .find(|(at, _)| *at == LAYER_PLACE + u32::from(layer))?;
        bytes.get(2 * place..2 * place + 2).map(word)
    }

    fn original_knob(&self, layer: u8, right: bool) -> Option<u16> {
        let image = self.original.as_ref()?;
        let place = knob_place(layer, right);
        image
            .pieces
            .iter()
            .find(|(at, _)| *at == place)
            .map(|(_, bytes)| word(bytes))
    }

    fn jobs(&mut self) -> Result<Vec<KeyJob>, Error> {
        if self.layers <= self.board.with_fn {
            return Ok(Vec::new());
        }
        let mut jobs = Vec::new();
        for (layer, number) in [(Layer::Alone, self.board.alone), (Layer::WithFn, self.board.with_fn)] {
            let codes = self.layer(number)?;
            for key in &self.keys {
                let place = self.place(*key);
                let code = codes[place];
                let own = match layer {
                    Layer::Alone => Some(u16::from(key.usage)),
                    Layer::WithFn => self.original_code(number, place),
                };
                // Changing the key that reaches a layer could shut it for good.
                if !reaches_a_layer(code) {
                    jobs.push(KeyJob {
                        layer,
                        key: key.number,
                        job: job(code, own),
                    });
                }
            }
            if self.has_knob {
                for (key, right) in [(KNOB_LEFT, false), (KNOB_RIGHT, true)] {
                    let code = self.knob(number, right)?.unwrap_or_default();
                    jobs.push(KeyJob {
                        layer,
                        key,
                        job: job(code, self.original_knob(number, right)),
                    });
                }
            }
        }
        Ok(jobs)
    }
}

fn job(code: u16, own: Option<u16>) -> Job {
    match own {
        None => Job::Own,
        Some(own) if own == code => Job::Own,
        Some(_) => keycodes::decode(code).map_or(Job::Unknown, Job::Other),
    }
}

/// Keys that hold or change a layer, alone or when held.
fn reaches_a_layer(code: u16) -> bool {
    matches!(code, 0x4000..=0x5EFF)
}

fn knob_place(layer: u8, right: bool) -> u32 {
    KNOB_PLACE + 2 * u32::from(layer) + u32::from(right)
}

fn text(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    let text = &bytes[..end];
    let printable = !text.is_empty() && text.iter().all(|byte| (0x20..0x7F).contains(byte));
    printable.then(|| String::from_utf8_lossy(text).into_owned())
}

impl Hall {
    fn slot_len(self) -> usize {
        if self.version == 5 { 7 } else { 4 }
    }

    fn tenths(self, raw: u16) -> u8 {
        let tenths = (raw + self.steps / 2) / self.steps;
        u8::try_from(tenths).unwrap_or(self.travel.max).min(self.travel.max)
    }

    fn raw(self, tenths: u8) -> u16 {
        u16::from(tenths) * self.steps
    }

    fn decode(self, slot: &[u8]) -> Depth {
        let mut bytes = [0; 8];
        let word_len = if self.version == 5 { 6 } else { 4 };
        bytes[..word_len].copy_from_slice(&slot[..word_len]);
        let whole = u64::from_le_bytes(bytes);
        let width = if self.version == 5 { 14 } else { 6 };
        let part = |at: u32, width: u32| u16::try_from(whole >> at & ((1 << width) - 1)).unwrap_or_default();
        Depth {
            mode: part(0, 2).to_le_bytes()[0],
            press: part(2, width),
            rapid_press: part(2 + width, width),
            rapid_release: part(2 + 2 * width, width),
            advanced: part(2 + 3 * width, 4).to_le_bytes()[0],
        }
    }
}

impl<T: Transport + Send> KeptKeyboard for Keychron<T> {
    fn maker(&self) -> &'static str {
        self.board.maker
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn serial(&self) -> Option<&str> {
        self.serial.as_deref()
    }

    fn firmware(&self) -> Option<&str> {
        self.firmware.as_deref()
    }

    fn remember(&mut self, original: Image) {
        if !self.board.is_keychron {
            // As it was before Rigsapp changed any key.
            let layer = |layer: u8| {
                let of_layer = |(place, _): &&(u32, Vec<u8>)| *place == LAYER_PLACE + u32::from(layer);
                original.pieces.iter().find(of_layer).map(|(_, bytes)| words(bytes))
            };
            let known = [0, WINDOWS].into_iter().find_map(|alone| Some((alone, layer(alone)?)));
            if let Some((alone, codes)) = known
                && codes.len() == usize::from(self.keys_a_layer())
                && alone < self.layers
            {
                self.use_layers(alone);
                self.keys = self.plain_keys(&codes);
            }
        }
        self.original = Some(original);
    }

    fn read(&mut self) -> Result<Shown, Error> {
        let options = self.options()?;
        let depths = match self.hall {
            Some(hall) => {
                let profile = self.profile(hall)?;
                let depths = self.depths(hall, profile)?;
                let shown = self.shown_depths(hall, &depths);
                shown.into_iter().map(|(_, depth)| depth).collect()
            }
            None => Vec::new(),
        };
        let (lights, light) = self.light()?.unzip();
        Ok(Shown {
            options,
            depths,
            travel: self.hall.map_or(0, |hall| hall.travel.max),
            lights,
            light: light.flatten(),
            jobs: self.jobs()?,
            trouble: None,
        })
    }

    fn set_option(&mut self, id: &str, value: OptionValue) -> Result<(), Error> {
        let number = accepted(&self.options()?, id, value)?;
        let small = u8::try_from(number).unwrap_or_default();
        let (place, value) = match id {
            PROFILE => {
                let hall = self.hall.ok_or_else(|| refused("this keyboard has no profiles"))?;
                let profile = small.saturating_sub(1);
                if self.profile(hall)? != profile {
                    self.hall_ask(&[HALL_CHOOSE, profile])?;
                    if self.profile(hall)? != profile {
                        return Err(refused("the keyboard stayed on its profile"));
                    }
                }
                return Ok(());
            }
            BRIGHTNESS => (LIGHT_BRIGHTNESS, from_percent(number)),
            SPEED => (LIGHT_SPEED, from_percent(number)),
            _ => {
                let known = self.board.effects.iter().find(|(_, shown)| *shown == number);
                (LIGHT_EFFECT, known.map_or(small, |(number, _)| *number))
            }
        };
        if self.write_light(place, [value, 0])? {
            self.keep_lights()?;
        }
        Ok(())
    }

    fn set_depths(&mut self, wanted: Option<&[KeyDepth]>) -> Result<(), Error> {
        let hall = self
            .hall
            .ok_or_else(|| refused("this keyboard's keys have no depth to set"))?;
        let profile = self.profile(hall)?;
        let depths = self.depths(hall, profile)?;
        let (keys, now): (Vec<Key>, Vec<KeyDepth>) = self.shown_depths(hall, &depths).into_iter().unzip();
        let changes: Vec<(usize, Depth)> = match wanted {
            None => {
                let general = Depth {
                    mode: 0,
                    advanced: 0,
                    ..depths[0]
                };
                keys.iter().map(|key| (self.place(*key), general)).collect()
            }
            Some(wanted) => {
                let after = merged(&now, wanted, hall.travel.max, hall.travel.min)?;
                let mut changes = Vec::new();
                for ((key, before), after) in keys.iter().zip(&now).zip(&after) {
                    if before == after {
                        continue;
                    }
                    let place = self.place(*key);
                    let own = depths[place + 1];
                    let mut depth = if own.mode == 0 { depths[0] } else { own };
                    if before.press != after.press {
                        depth.press = hall.raw(after.press);
                    }
                    if after.rapid != 0 && before.rapid != after.rapid {
                        depth.rapid_press = hall.raw(after.rapid);
                        depth.rapid_release = depth.rapid_press;
                    }
                    depth.mode = if after.rapid == 0 { 1 } else { 2 };
                    depth.advanced = 0;
                    changes.push((place, depth));
                }
                changes
            }
        };
        self.write_depths(hall, profile, &changes)?;
        Ok(())
    }

    fn set_light(&mut self, light: &Light) -> Result<(), Error> {
        if self.show(light)? {
            self.keep_lights()?;
        }
        Ok(())
    }

    fn live(&self) -> Option<Live> {
        if !self.leds.is_empty() {
            return Some(Live {
                hides_own: true,
                ..Live::drawn(self.leds.iter().map(|(key, _)| *key).collect(), 100)
            });
        }
        let kinds: Vec<LightKind> = self.board.kinds.iter().map(|(_, kind)| *kind).collect();
        let takes_lights = self.protocol >= FIRST_PROTOCOL_WITH_LIGHTS;
        (takes_lights && kinds.contains(&LightKind::Colours)).then(|| Live::by_itself(self.board.lights()))
    }

    fn light_now(&mut self) -> Result<Image, Error> {
        let mut now = Image::default();
        for value in LIGHT_VALUES {
            if let Some(told) = self.light_value(value)? {
                now.pieces.push((LIGHT_PLACE | u32::from(value), told.to_vec()));
            }
        }
        Ok(now)
    }

    fn own_light(&mut self) -> Result<Image, Error> {
        let mut own = self.light_now()?;
        if self.leds.is_empty() {
            return Ok(own);
        }
        let way = self.colours_tell(&[COLOURS_WAY])?[0];
        own.pieces.push((WAY_PLACE, vec![way]));
        let mut colours = Vec::new();
        while colours.len() < 3 * self.led_count() {
            let first = colours.len() / 3;
            let count = (self.led_count() - first).min(COLOURS_AT_ONCE);
            let some = self.colours_tell(&[COLOURS_OF, first as u8, count as u8])?;
            colours.extend(&some[..3 * count]);
        }
        own.pieces.push((COLOURS_PLACE, colours));
        Ok(own)
    }

    fn lend(&mut self) -> Result<(), Error> {
        if self.leds.is_empty() {
            return Ok(());
        }
        self.show_key_colours()
    }

    fn show_live(&mut self, light: &Light, picture: &[(u8, Rgb)], before: &[(u8, Rgb)]) -> Result<(), Error> {
        if self.leds.is_empty() {
            return self.show(light).map(drop);
        }
        let (now, before) = (self.picture(picture), self.picture(before));
        self.give_colours(&now, &before)
    }

    fn take_back(&mut self, own: &Image) -> Result<(), Error> {
        for (place, bytes) in own.pieces.iter().rev() {
            match (*place, bytes.as_slice()) {
                (COLOURS_PLACE, bytes) => self.give_colours(
                    &bytes
                        .chunks_exact(3)
                        .map(|one| [one[0], one[1], one[2]])
                        .collect::<Vec<_>>(),
                    &[],
                )?,
                (WAY_PLACE, &[way]) => {
                    self.colours_tell(&[SET_COLOURS_WAY, way])?;
                }
                _ => {}
            }
        }
        for value in LIGHT_VALUES {
            let own = own
                .pieces
                .iter()
                .find(|(place, _)| *place == LIGHT_PLACE | u32::from(value));
            if let Some((_, bytes)) = own
                && let &[first, second] = bytes.as_slice()
            {
                self.tell_light(value, [first, second])?;
            }
        }
        Ok(())
    }

    fn remap(&mut self, layer: Layer, number: u8, to: Option<Remap>) -> Result<(), Error> {
        let known = self.jobs()?;
        if !known.iter().any(|job| (job.layer, job.key) == (layer, number)) {
            return Err(refused("this key cannot be changed from Rigsapp"));
        }
        let code = to
            .map(|to| keycodes::encode(to).ok_or_else(|| refused("this keyboard cannot do that with a key")))
            .transpose()?;
        let place = match layer {
            Layer::Alone => self.board.alone,
            Layer::WithFn => self.board.with_fn,
        };
        if matches!(number, KNOB_LEFT | KNOB_RIGHT) {
            let right = number == KNOB_RIGHT;
            if let Some(code) = code.or_else(|| self.original_knob(place, right)) {
                self.write_knob(place, right, code)?;
            }
            return Ok(());
        }
        let key = self.keys.iter().find(|key| key.number == number).copied();
        let key = key.ok_or_else(|| refused("this keyboard has no such key"))?;
        let own = match layer {
            Layer::Alone => Some(u16::from(key.usage)),
            // Never changed by Rigsapp when there is no backup.
            Layer::WithFn => self.original_code(place, self.place(key)),
        };
        if let Some(code) = code.or(own) {
            self.write_code(place, key.row, key.column, code)?;
        }
        Ok(())
    }

    fn read_image(&mut self) -> Result<Image, Error> {
        let mut pieces = Vec::new();
        if self.layers > self.board.with_fn {
            for layer in [self.board.alone, self.board.with_fn] {
                let bytes = self.layer(layer)?.into_iter().flat_map(u16::to_be_bytes).collect();
                pieces.push((LAYER_PLACE + u32::from(layer), bytes));
                if self.has_knob {
                    for right in [false, true] {
                        let code = self.knob(layer, right)?.unwrap_or_default();
                        pieces.push((knob_place(layer, right), code.to_be_bytes().to_vec()));
                    }
                }
            }
        }
        for value in [LIGHT_BRIGHTNESS, LIGHT_EFFECT, LIGHT_SPEED, LIGHT_COLOUR] {
            if let Some(bytes) = self.light_value(value)? {
                pieces.push((LIGHT_PLACE + u32::from(value), bytes.to_vec()));
            }
        }
        if let Some(hall) = self.hall {
            for profile in 0..hall.profiles {
                pieces.push((HALL_PLACE + u32::from(profile), self.depth_bytes(hall, profile)?));
            }
        }
        Ok(Image { pieces })
    }

    fn put_back(&mut self, image: &Image) -> Result<usize, Error> {
        let now = self.read_image()?;
        let same_shape = now.pieces.len() == image.pieces.len()
            && now
                .pieces
                .iter()
                .zip(&image.pieces)
                .all(|((place, bytes), (wanted, there))| place == wanted && bytes.len() == there.len());
        if !same_shape {
            return Err(refused("this backup is not from this model"));
        }
        let (mut changed, mut lights_changed) = (0, false);
        let columns = usize::from(self.matrix.columns);
        for ((place, before), (_, after)) in now.pieces.iter().zip(&image.pieces) {
            if before == after {
                continue;
            }
            let part = place.to_le_bytes()[0];
            changed += 1;
            match place & 0xFF00 {
                LAYER_PLACE => {
                    for (at, (before, after)) in words(before).into_iter().zip(words(after)).enumerate() {
                        if before != after {
                            let row = u8::try_from(at / columns).unwrap_or_default();
                            let column = u8::try_from(at % columns).unwrap_or_default();
                            self.write_code(part, row, column, after)?;
                        }
                    }
                }
                KNOB_PLACE => {
                    self.write_knob(part / 2, part % 2 == 1, word(after))?;
                }
                LIGHT_PLACE => lights_changed |= self.write_light(part, [after[0], after[1]])?,
                _ => {
                    let hall = self.hall.ok_or_else(|| refused("this backup is not from this model"))?;
                    let wanted: Vec<(usize, Depth)> = after
                        .chunks_exact(hall.slot_len())
                        .skip(1)
                        .map(|slot| hall.decode(slot))
                        .enumerate()
                        .filter(|(_, depth)| depth.advanced == 0)
                        .collect();
                    self.write_depths(hall, part, &wanted)?;
                }
            }
        }
        if lights_changed {
            self.keep_lights()?;
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_these_requests_are_sent() {
        // Factory reset, macros reset, jump to the bootloader, another layer, other lights.
        for request in [[0x06, 0], [0x0A, 0], [0x0B, 0], [0x10, 0], [SET_KEY, 0], [SET_LIGHT, 0]] {
            assert!(!allowed(&Board::keychron(), &request), "{request:02X?}");
        }
        let hall: Vec<u8> = (0..=0xFF)
            .filter(|request| allowed(&Board::keychron(), &[HALL, *request]))
            .collect();
        assert_eq!(hall, [0x01, 0x10, 0x11, 0x12, 0x14, 0x1F]);
        let (other, ..) = via::board(0xFFFE, 0x0005, None);
        for (request, sent) in [
            ([SET_KEY, 0], true),
            ([SET_KEY, 2], false),
            ([HALL, 1], false),
            ([FIRMWARE, 0], false),
        ] {
            assert_eq!(allowed(&other, &request), sent, "{request:02X?}");
        }
    }

    #[test]
    fn colours_come_back_close() {
        for colour in [
            Rgb::new(255, 0, 0),
            Rgb::new(0, 255, 0),
            Rgb::new(0, 0, 255),
            Rgb::new(255, 128, 0),
            Rgb::new(255, 0, 255),
            Rgb::new(255, 255, 255),
        ] {
            let back = from_hue(hue_of(colour));
            let far = colour
                .to_bytes()
                .iter()
                .zip(back.to_bytes())
                .any(|(a, b)| a.abs_diff(b) > 10);
            assert!(!far, "{colour} {back}");
        }
    }
}
