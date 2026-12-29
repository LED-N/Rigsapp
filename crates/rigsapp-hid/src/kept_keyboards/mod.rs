//! Keyboards that keep their settings themselves and work alone with them: Wooting's
//! ([`wooting`]), Keychron's and all those VIA can set ([`keychron`]), AULA's ([`aula`], and its magnetic ones, [`bytech`], [`si_magnetic`] and [`hfd`]), Redragon's ([`evision`]), those of
//! many brands with a RongYuan chip ([`royuan`]), ATK's magnetic ones ([`atk`]), and three makers' that never tell them all:
//! Glorious ([`glorious`]), ASUS ([`asus`]) and Ajazz ([`ajazz`]).
//!
//! What the user sets is written in the keyboard's own memory, and read again to be sure. Each
//! protocol has its list of the requests Rigsapp may send: firmware, factory reset, bootloader
//! and pairing are not in it, and are refused before anything is sent. Only the makers' own HID
//! collections are opened, never the keyboard ones.
//!
//! Written from the documentation of the OpenMouse project and, for the places of Wooting's keys
//! and for Redragon, of OpenRGB; for AULA and Redragon, of aula-f87-control, aula-f99-pro-hub,
//! asl and rgb_keyboard; for RongYuan, of monsgeek-akko-linux; for Glorious, of Wheelguard (AGPL, GPL and MIT: facts only, no code).
//! Tried on simulated keyboards only.

pub mod ajazz;
pub mod asus;
pub mod atk;
pub mod aula;
pub mod bytech;
mod discovery;
pub mod evision;
pub mod glorious;
pub mod hfd;
pub mod keychron;
mod keychron_models;
pub mod keycodes;
mod proto;
pub mod royuan;
mod royuan_models;
pub mod si_magnetic;
mod via;
pub mod wooting;

pub use discovery::{Endpoint, Family, find_endpoints, is_vendor, vendors};

use crate::battery::BatteryStatus;
use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::{DeviceOption, OptionValue};
use crate::logitech_hidpp20::{Light, Lights};
use crate::razer::{KeyDepth, Remap};
use crate::small_makers::Image;

/// What a key does alone, or with the keyboard's Fn key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layer {
    Alone,
    WithFn,
}

/// The two ways to turn the knob, given as keys: no key has these numbers.
pub const KNOB_LEFT: u8 = 0xF0;
pub const KNOB_RIGHT: u8 = 0xF1;

pub(crate) const BRIGHTNESS: &str = "brightness";
pub(crate) const PROFILE: &str = crate::small_makers::PROFILE;

/// A key that can have another job, and the one it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyJob {
    pub layer: Layer,
    /// Rigsapp's number of the key ([`crate::razer::number_of`]), or a way to turn the knob.
    pub key: u8,
    pub job: Job,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    /// What it did before Rigsapp.
    Own,
    Other(Remap),
    /// Something Rigsapp does not know, left as it is.
    Unknown,
}

/// All a keyboard says of itself.
#[derive(Debug, Clone, Default)]
pub struct Shown {
    pub options: Vec<DeviceOption>,
    pub depths: Vec<KeyDepth>,
    /// The longest press, in tenths of a millimetre.
    pub travel: u8,
    pub lights: Option<Lights>,
    /// What the lights show; `None`: something Rigsapp does not know.
    pub light: Option<Light>,
    pub jobs: Vec<KeyJob>,
    /// What it said that Rigsapp does not understand, for the log; what it is about is not shown.
    pub trouble: Option<String>,
}

/// A keyboard, open. Every change is for good, and read again.
pub trait KeptKeyboard: Send {
    fn maker(&self) -> &'static str;
    fn name(&self) -> &str;
    /// What tells this very keyboard from another of its model, when it says it.
    fn serial(&self) -> Option<&str>;
    fn firmware(&self) -> Option<&str>;

    /// Whether what it says is understood well enough to change it. If not, it is only read.
    fn can_change(&self) -> bool {
        true
    }

    /// What it was before Rigsapp changed it, from the first backup: where a key's own job is.
    fn remember(&mut self, original: Image) {
        let _ = original;
    }

    /// What Rigsapp gave a keyboard that never tells its settings; `None`: this one tells them.
    fn given(&self) -> Option<Image> {
        None
    }

    /// What [`KeptKeyboard::given`] returned another time.
    fn recall(&mut self, given: Image) {
        let _ = given;
    }

    /// The settings shown as on a new keyboard, since this one does not tell them.
    fn guesses(&self) -> Vec<String> {
        Vec::new()
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        Ok(None)
    }

    fn read(&mut self) -> Result<Shown, Error>;
    fn set_option(&mut self, id: &str, value: OptionValue) -> Result<(), Error>;
    /// Sets these keys and leaves the others; `None`: every key follows the general setting.
    fn set_depths(&mut self, wanted: Option<&[KeyDepth]>) -> Result<(), Error>;
    fn set_light(&mut self, light: &Light) -> Result<(), Error>;

    /// Gives a key another job, or the one it had before Rigsapp.
    fn remap(&mut self, layer: Layer, key: u8, to: Option<Remap>) -> Result<(), Error> {
        let _ = (layer, key, to);
        Err(refused("this keyboard's keys cannot be changed from Rigsapp"))
    }

    /// Everything Rigsapp may change, in every profile.
    fn read_image(&mut self) -> Result<Image, Error>;
    /// Writes back what differs from `image`; returns how many pieces did.
    fn put_back(&mut self, image: &Image) -> Result<usize, Error>;
}

pub(crate) fn refused(why: impl Into<String>) -> Error {
    Error::Refused(why.into())
}

/// For a change that the keyboard does not say it has, once written.
pub(crate) fn not_kept(what: &str) -> Error {
    Error::NotKept(format!("the keyboard did not keep {what}"))
}

/// The option `id` with this value, if `options` has it and takes it.
fn accepted(options: &[DeviceOption], id: &str, value: OptionValue) -> Result<i32, Error> {
    let option = options
        .iter()
        .find(|option| option.id == id)
        .ok_or_else(|| refused(format!("this keyboard has no setting \"{id}\"")))?;
    match value {
        OptionValue::Number(number) if option.accepts(value) => Ok(number),
        _ => Err(refused(format!("the keyboard does not take {value:?} for \"{id}\""))),
    }
}

fn to_percent(raw: u8) -> i32 {
    (i32::from(raw) * 100 + 127) / 255
}

fn from_percent(percent: i32) -> u8 {
    u8::try_from((percent.clamp(0, 100) * 255 + 50) / 100).unwrap_or(u8::MAX)
}

/// The colour most keys have, and the keys that have another.
fn mostly(colours: Vec<(u8, Rgb)>) -> (Rgb, Vec<(u8, Rgb)>) {
    let count = |colour: Rgb| colours.iter().filter(|(_, other)| *other == colour).count();
    let everywhere = colours
        .iter()
        .map(|(_, colour)| *colour)
        .max_by_key(|&colour| (count(colour), colour.to_bytes()));
    let everywhere = everywhere.unwrap_or(Rgb::new(0, 0, 0));
    (
        everywhere,
        colours
            .into_iter()
            .filter(|(_, colour)| *colour != everywhere)
            .collect(),
    )
}

/// The depths of all the keys once `wanted` is done; an unknown key is an error.
fn merged(now: &[KeyDepth], wanted: &[KeyDepth], travel: u8, min: u8) -> Result<Vec<KeyDepth>, Error> {
    let mut all = now.to_vec();
    for depth in wanted {
        let key = all
            .iter_mut()
            .find(|known| known.key == depth.key)
            .ok_or_else(|| refused("this keyboard has no such key"))?;
        key.press = depth.press.clamp(min, travel);
        key.rapid = if depth.rapid == 0 { 0 } else { depth.rapid.max(min) };
    }
    Ok(all)
}

#[cfg(test)]
mod tests;
