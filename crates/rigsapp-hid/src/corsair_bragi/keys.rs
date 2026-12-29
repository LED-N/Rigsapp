//! The keys of a Corsair keyboard: their numbers, what the keyboard does when one is pressed,
//! how deep they act.
//!
//! Corsair counts them by HID usage up to 0x65, then its own way. Rigsapp names a key as it does
//! on the other keyboards it drives (`rigsapp_ipc::key_usage`): its HID usage less 3, the
//! modifiers from 104, and numbers of its own for what types nothing.

use super::models::{Feature, Model, Parts, Role};
use super::{Bragi, resource};
use crate::logitech_hidpp20::Error;
pub use crate::razer::KeyDepth;
use crate::transport::Transport;

pub const LIGHT_KEY: u8 = 153;
pub const PLAY: u8 = 155;
pub const MUTE: u8 = 156;
pub const NEXT: u8 = 157;
pub const PREVIOUS: u8 = 158;
pub const STOP: u8 = 159;
pub const RECORD: u8 = 160;
pub const PROFILE: u8 = 161;
pub const GAME_MODE: u8 = 162;
pub const LOCK_KEY: u8 = 163;
pub const FN: u8 = 170;
/// G1 to G6; S1 to S6 on some.
pub const FIRST_G: u8 = 180;
pub const ASSISTANT: u8 = 186;
pub const ELGATO: u8 = 187;

/// What a control is numbered from: a mouse's buttons by [`Role`], a keyboard's keys by number.
pub const BUTTONS: u16 = 0x8000;
pub const KEYS: u16 = 0x9000;
/// The dial, one control for each way.
pub const DIAL_LEFT: u16 = 0x80F0;
pub const DIAL_RIGHT: u16 = 0x80F1;

/// `(Corsair's code, Rigsapp's number)` of the keys that type nothing.
#[rustfmt::skip]
const OTHERS: &[(u8, u8)] = &[
    (0x66, MUTE), (0x71, LIGHT_KEY), (0x72, LOCK_KEY), (0x7A, FN), (0x7B, STOP), (0x7C, PLAY), (0x7D, NEXT),
    (0x7E, PREVIOUS), (0x7F, RECORD), (0x80, PROFILE), (0x82, GAME_MODE), (0x83, FIRST_G), (0x84, FIRST_G + 1),
    (0x85, FIRST_G + 2), (0x86, FIRST_G + 3), (0x87, FIRST_G + 4), (0x88, FIRST_G + 5), (0x89, ASSISTANT), (0x8A, ELGATO),
];

/// Rigsapp's number of a key.
pub fn number_of(code: u8) -> Option<u8> {
    match code {
        0x04..=0x65 => Some(code - 3),
        0x69..=0x70 => Some(code - 1),
        _ => OTHERS
            .iter()
            .find(|(known, _)| *known == code)
            .map(|(_, number)| *number),
    }
}

pub fn code_of(number: u8) -> Option<u8> {
    match number {
        1..=0x62 => Some(number + 3),
        104..=111 => Some(number + 1),
        _ => OTHERS.iter().find(|(_, known)| *known == number).map(|(code, _)| *code),
    }
}

/// What a key that types nothing is for: the usage of the media key Rigsapp presses, as the
/// keyboard does not in software mode.
pub fn own_media(control: u16) -> Option<u16> {
    match control {
        DIAL_LEFT => return Some(0xEA),
        DIAL_RIGHT => return Some(0xE9),
        _ => {}
    }
    match u8::try_from(control.checked_sub(KEYS)?).ok()? {
        MUTE => Some(0xE2),
        STOP => Some(0xB7),
        PLAY => Some(0xCD),
        NEXT => Some(0xB5),
        PREVIOUS => Some(0xB6),
        _ => None,
    }
}

/// The keys a keyboard has, by Corsair's code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// Of the full set, the ranges it lacks.
    without: &'static [(u8, u8)],
    with: &'static [u8],
    pub dial: bool,
}

const NUMPAD: (u8, u8) = (0x53, 0x63);

impl Layout {
    pub const K70_CORE: Self = Self::new(&[], &[0x7A, 0x7C], true);
    pub const CORE_TKL: Self = Self::new(&[(0x46, 0x48), NUMPAD], &[0x7A, 0x7C], true);
    pub const K70_PRO_TKL: Self = Self::new(&[(0x46, 0x48), NUMPAD], &[0x7A, 0x7C], true);
    pub const K70_PRO: Self = Self::new(&[], &[0x66, 0x71, 0x72, 0x7A, 0x7B, 0x7C, 0x7D, 0x7E, 0x80], true);
    pub const K70_RGB_TKL: Self = Self::new(&[NUMPAD], &[0x66, 0x71, 0x72, 0x7A, 0x7B, 0x7C, 0x7D, 0x7E, 0x80], true);
    pub const K70_PRO_MINI: Self = Self::new(&[(0x35, 0x35), (0x3A, 0x52), NUMPAD], &[0x7A], false);
    pub const K55_CORE: Self = Self::new(&[(0x4B, 0x4B)], &[0x66, 0x71, 0x72, 0x7A, 0x7C], false);
    pub const K55_CORE_TKL: Self = Self::new(&[(0x46, 0x48), NUMPAD], &[0x66, 0x71, 0x72, 0x7A, 0x7C], false);
    #[rustfmt::skip]
    pub const K55_PRO: Self = Self::new(&[], &[
        0x66, 0x71, 0x72, 0x7A, 0x7B, 0x7C, 0x7D, 0x7E, 0x7F, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88,
    ], false);
    pub const K60: Self = Self::new(&[], &[0x7A], false);
    pub const K65_PRO_MINI: Self = Self::new(
        &[
            (0x35, 0x35),
            (0x3A, 0x4A),
            (0x4D, 0x4D),
            NUMPAD,
            (0x65, 0x65),
            (0x6D, 0x6D),
        ],
        &[0x7A],
        false,
    );
    pub const K65_PLUS: Self = Self::new(&[(0x46, 0x49), (0x4D, 0x4D), NUMPAD, (0x65, 0x65)], &[0x7A], true);
    #[rustfmt::skip]
    pub const K100: Self = Self::new(&[], &[
        0x66, 0x72, 0x7A, 0x7B, 0x7C, 0x7D, 0x7E, 0x80, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88,
    ], true);
    pub const K100_AIR: Self = Self::new(
        &[],
        &[0x66, 0x71, 0x72, 0x7A, 0x7C, 0x7D, 0x7E, 0x80, 0x83, 0x84, 0x85, 0x86],
        true,
    );
    pub const VANGUARD_96: Self = Self::new(
        &[(0x47, 0x4B), (0x4D, 0x4E), (0x65, 0x65), (0x6D, 0x6D)],
        &[0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88],
        true,
    );
    pub const VANGUARD_99: Self = Self::new(
        &[(0x46, 0x49), (0x65, 0x65), (0x6D, 0x6D)],
        &[0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A],
        true,
    );

    const fn new(without: &'static [(u8, u8)], with: &'static [u8], dial: bool) -> Self {
        Self { without, with, dial }
    }

    pub fn codes(self) -> impl Iterator<Item = u8> {
        let lacks = move |code: u8| self.without.iter().any(|&(first, last)| (first..=last).contains(&code));
        (0x04..=0x65)
            // None has a right Windows key.
            .chain(0x69..=0x6F)
            .filter(move |code| !lacks(*code))
            .chain(self.with.iter().copied())
    }
}

/// How a keyboard is told what each key does: a byte for each code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    /// Where the table is opened.
    pub(super) handle: u8,
    len: u8,
    plain: u8,
    modifier: u8,
    function: u8,
    /// Only told to the program: `(of a plain key, of a modifier)`.
    told: (u8, u8),
    /// The keys with another use while Fn is held.
    functions: &'static [(u8, u8)],
}

impl Style {
    /// 1: the keyboard does the key's work; 0: it only tells.
    pub(super) const fn plain(handle: u8, len: u8) -> Self {
        Self {
            handle,
            len,
            plain: 1,
            modifier: 1,
            function: 1,
            told: (0, 0),
            functions: &[],
        }
    }

    pub(super) const fn told(handle: u8, len: u8, functions: &'static [(u8, u8)]) -> Self {
        Self {
            handle,
            len,
            plain: 0x39,
            modifier: 0x3F,
            function: 0x3B,
            told: (0x38, 0x3E),
            functions,
        }
    }

    pub(super) const fn mini(len: u8) -> Self {
        Self {
            handle: 2,
            len,
            plain: 0x3A,
            modifier: 0x3E,
            function: 0x3A,
            told: (0x38, 0x3C),
            functions: &[],
        }
    }

    fn table(&self, layout: Layout, told: &[u8]) -> Vec<u8> {
        let mut table = vec![1; self.len.into()];
        for code in layout.codes() {
            let is_modifier = matches!(code, 0x69..=0x6F | 0x7A);
            let function = self
                .functions
                .iter()
                .any(|&(first, last)| (first..=last).contains(&code));
            let value = match (told.contains(&code), is_modifier) {
                (true, false) => self.told.0,
                (true, true) => self.told.1,
                (false, true) => self.modifier,
                (false, false) if function => self.function,
                (false, false) => self.plain,
            };
            if let Some(place) = table.get_mut(usize::from(code)) {
                *place = value;
            }
        }
        table
    }
}

/// Every control the user can give another job.
pub fn controls(model: &Model) -> Vec<u16> {
    match &model.parts {
        // The left button is left alone: without it, nothing can be clicked any more.
        Parts::Mouse { buttons, .. } => (buttons.iter())
            .filter(|role| !matches!(role, Role::Left | Role::Nothing))
            .map(|role| BUTTONS + *role as u16)
            .collect(),
        Parts::Keyboard { layout, .. } => {
            let keys = layout.codes().filter(|code| *code != 0x7A).filter_map(number_of);
            let dial = layout.dial.then_some([DIAL_LEFT, DIAL_RIGHT]);
            keys.map(|number| KEYS + u16::from(number))
                .chain(dial.into_iter().flatten())
                .collect()
        }
        Parts::Headset | Parts::Lights => Vec::new(),
    }
}

/// The controls Rigsapp acts for even without another job: in software mode the device does not.
pub fn is_ours(control: u16) -> bool {
    let role = |role: Role| BUTTONS + role as u16;
    [Role::Dpi, Role::DpiUp, Role::DpiDown, Role::Sniper]
        .map(role)
        .contains(&control)
        || [LIGHT_KEY, LOCK_KEY]
            .map(|key| KEYS + u16::from(key))
            .contains(&control)
        || own_media(control).is_some()
}

/// How far these keys go, in tenths of a millimetre.
pub const TRAVEL: u8 = 40;
const PRESS: u8 = 20;
/// Between the first and the second action of a key.
const SECOND: u8 = 15;
/// What an analog table starts with.
const DEPTHS: [u8; 2] = [0x30, 0];

/// How deep each key acts until the user says otherwise; empty: they are not analog. The
/// keyboard cannot be asked.
pub fn depths(model: &Model) -> Vec<KeyDepth> {
    let Parts::Keyboard { layout, .. } = &model.parts else {
        return Vec::new();
    };
    if !model.has(Feature::Depth) {
        return Vec::new();
    }
    analog(*layout)
        .filter_map(number_of)
        .map(|key| KeyDepth {
            key,
            press: PRESS,
            rapid: 0,
        })
        .collect()
}

fn analog(layout: Layout) -> impl Iterator<Item = u8> {
    layout
        .codes()
        .filter(|code| *code <= 0x7A && !matches!(code, 0x66 | 0x71 | 0x72))
}

/// Whether the keyboard takes it.
pub fn is_depth(depth: &KeyDepth) -> bool {
    (2..=TRAVEL).contains(&depth.press) && depth.rapid < depth.press && depth.rapid <= 10
}

impl<T: Transport> Bragi<T> {
    /// Has the controls of `told` only tell their presses; the device does the work of the
    /// others.
    pub fn assign(&mut self, model: &Model, told: &[u16]) -> Result<(), Error> {
        if model.dialect.is_early() {
            return self.assign_roles(model, told);
        }
        let (handle, table) = match &model.parts {
            Parts::Mouse { buttons, .. } => {
                let by_itself = |role: &Role| u8::from(!told.contains(&(BUTTONS + *role as u16)));
                (1, buttons.iter().map(by_itself).collect::<Vec<u8>>())
            }
            Parts::Keyboard { layout, style, .. } => {
                let numbers = told.iter().filter_map(|control| control.checked_sub(KEYS));
                let codes: Vec<u8> = numbers
                    .filter_map(|number| code_of(u8::try_from(number).ok()?))
                    .collect();
                // Behind a receiver it is always the first place.
                let handle = if self.target == 0 { style.handle } else { 1 };
                (handle, style.table(*layout, &codes))
            }
            Parts::Headset | Parts::Lights => return Ok(()),
        };
        self.write_resource(handle, resource::KEYS, &table)
    }

    /// Says how deep every key acts, `depths` having them all.
    pub fn set_depths(&mut self, model: &Model, depths: &[KeyDepth]) -> Result<(), Error> {
        if !model.has(Feature::Depth) {
            return Err(Error::Refused("its keys are not analog".to_owned()));
        }
        if !depths.iter().all(is_depth) {
            return Err(Error::Refused("the keys do not go there".to_owned()));
        }
        type Values = fn(&KeyDepth) -> (bool, u8);
        let tables: [(u8, Values); 4] = [
            (resource::PRESS, |depth| (true, depth.press)),
            (resource::RELEASE, |depth| {
                (depth.rapid > 0, depth.press - depth.rapid.max(1))
            }),
            // The second action stays off: these keys have only one here.
            (resource::SECOND_PRESS, |depth| {
                (false, (depth.press + SECOND).min(TRAVEL))
            }),
            (resource::SECOND_RELEASE, |depth| {
                (false, (depth.press + SECOND).min(TRAVEL) - 1)
            }),
        ];
        for (resource, value) in tables {
            let known: Vec<(u8, &KeyDepth)> = depths
                .iter()
                .filter_map(|depth| Some((code_of(depth.key)?, depth)))
                .collect();
            let mut data = DEPTHS.to_vec();
            data.push(u8::try_from(known.len()).unwrap_or(u8::MAX));
            for (code, depth) in known {
                let (on, at) = value(depth);
                data.extend([code, u8::from(on), at]);
            }
            self.write_resource(2, resource, &data)?;
        }
        Ok(())
    }
}
