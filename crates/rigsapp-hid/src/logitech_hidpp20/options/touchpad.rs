//! The touchpad of a keyboard such as the K400 Plus (0x6501): the speed of its pointer, and the
//! ways it scrolls. The keyboard forgets them when it is turned off.
//!
//! The device lists its gestures and its parameters in one table; what can be turned off is
//! numbered in the order of that table, and so are the parameters.

use super::{DeviceOption, Family, OptionValue, number, word};
use crate::logitech_hidpp20::error::Error;
use crate::logitech_hidpp20::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const GET_TABLE: u8 = 0x0;
pub(crate) const GET_ENABLED: u8 = 0x1;
pub(crate) const SET_ENABLED: u8 = 0x2;
pub(crate) const GET_PARAMETER: u8 = 0x7;
pub(crate) const SET_PARAMETER: u8 = 0x8;

/// `(gesture, setting)`.
const GESTURES: [(u8, &str); 3] = [
    (45, "wheel-invert"),
    (43, "touchpad-vertical"),
    (42, "touchpad-horizontal"),
];
const POINTER_SCALE: u8 = 4;
const SPEED: &str = "touchpad-speed";
/// In percent. Beyond, a K400 Plus takes the number and goes no faster.
const SPEED_RANGE: (i32, i32, i32) = (10, 200, 1);
/// The highest number that still changes something.
const FASTEST: i32 = 0x1FF;

const PAGES: u8 = 32;
const FIELDS_A_PAGE: u8 = 8;
const EVERY_BIT: u8 = 0xFF;

/// Where the device keeps what Rigsapp can set.
#[derive(Default)]
struct Table {
    /// The place of each gesture among those that can be turned off.
    gestures: Vec<(&'static str, u8)>,
    /// The place of the pointer's scale among the parameters.
    scale: Option<u8>,
}

pub(super) fn family<T: Transport>() -> Family<T> {
    Family {
        feature: feature::GESTURES_2,
        read,
        write,
    }
}

fn read_table<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Table, Error> {
    let mut table = Table::default();
    let (mut switches, mut parameters) = (0u8, 0u8);
    for page in 0..PAGES {
        let [high, low] = (u16::from(page) * u16::from(FIELDS_A_PAGE)).to_be_bytes();
        let reply = device.call(feature::GESTURES_2, GET_TABLE, &[high, low])?;
        for field in reply.params().chunks_exact(2) {
            let (kind, id) = (field[0], field[1]);
            match kind {
                0x01 => return Ok(table),
                0x80.. => {
                    let (can_change, on_when_new, kept) = (kind & 0x01 != 0, kind & 0x20 != 0, kind & 0x10 != 0);
                    if let Some((_, setting)) = GESTURES.iter().find(|(gesture, _)| *gesture == id)
                        && can_change
                        // One that is written in its memory is left alone.
                        && !kept
                    {
                        table.gestures.push((setting, switches));
                    }
                    switches = switches.saturating_add(u8::from(can_change || on_when_new));
                }
                0x20..=0x3F => {
                    if id == POINTER_SCALE && kind & 0x0F == 2 {
                        table.scale = Some(parameters);
                    }
                    parameters = parameters.saturating_add(1);
                }
                _ => {}
            }
        }
    }
    Err(Error::Malformed("the list of gestures has no end"))
}

fn read<T: Transport>(device: &mut Hidpp20Device<T>) -> Result<Vec<DeviceOption>, Error> {
    let table = read_table(device)?;
    let mut options = Vec::new();
    if let Some(place) = table.scale {
        let raw = device
            .call(feature::GESTURES_2, GET_PARAMETER, &[place, EVERY_BIT])?
            .u16_at(0);
        let (min, max, _) = SPEED_RANGE;
        let percent = ((i32::from(raw) * 100 + 128) / 256).clamp(min, max);
        options.push(DeviceOption::range(SPEED, SPEED_RANGE, percent));
    }
    for (setting, place) in table.gestures {
        let bits = device
            .call(feature::GESTURES_2, GET_ENABLED, &[place / 8, 1, EVERY_BIT])?
            .params()[0];
        options.push(DeviceOption::switch(setting, bits & (1 << (place % 8)) != 0));
    }
    Ok(options)
}

fn write<T: Transport>(device: &mut Hidpp20Device<T>, option: &DeviceOption, value: OptionValue) -> Result<(), Error> {
    let gone = || Error::Malformed("the setting is gone from the list of gestures");
    let table = read_table(device)?;
    let value = number(value)?;
    if option.id == SPEED {
        let [high, low] = word(((value * 256 + 50) / 100).min(FASTEST))?;
        let request = [table.scale.ok_or_else(gone)?, high, low, EVERY_BIT];
        return device.call(feature::GESTURES_2, SET_PARAMETER, &request).map(drop);
    }
    let place = table
        .gestures
        .iter()
        .find(|(setting, _)| *setting == option.id)
        .map(|&(_, place)| place)
        .ok_or_else(gone)?;
    let bit = 1 << (place % 8);
    let request = [place / 8, 1, bit, if value == 0 { 0 } else { bit }];
    device.call(feature::GESTURES_2, SET_ENABLED, &request).map(drop)
}
