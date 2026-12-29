//! One onboard profile. Formats 1 to 5 and 10 (G502 HERO, G703, G203 LIGHTSYNC, PRO X
//! SUPERLIGHT, G502 X PLUS…) share one layout, formats 6 to 8 (PRO X SUPERLIGHT 2, PRO X2
//! SUPERSTRIKE) another. Formats 2 and 3 were read on real mice by Rigsapp; the others come
//! from the documentation of other projects only (facts: libratbag, Solaar, OpenMouse).
//!
//! Formats 1 to 5 and 10:
//!
//! ```text
//! offset  size
//!   0       1   report interval, in ms (1 = 1000 Hz)
//!   1       1   default DPI slot (0-based)
//!   2       1   DPI slot used while the DPI shift ("sniper") button is held
//!   3    5x 2   DPI slots, u16 LITTLE-endian (0 or 0xFFFF = unused)
//!  13       3   profile colour (RGB, unused on the G502)
//!  16       1   power mode          17   angle snapping (0 off, 1 on, 0xFF: not on this mouse)
//!  18       2   how many times it was written
//!  28       2   idle for this long: saves power (LITTLE-endian; wireless mice)
//!  30       2   idle for this long: switches off
//!  32   16x 4   button bindings     96   16x 4 bindings while G-shift is held
//!  86    5x 2   format 10 only: vertical DPI of each slot (it has 13 bindings, not 16)
//! 160      48   name, UTF-16LE (24 characters)
//! 208   2x 11   LED effects (formats 2 and up)
//! 230   2x 11   second copy of the LED effects, kept identical by Logitech's software
//! end-2     2   CRC (BE)
//! ```
//!
//! Formats 6 to 8:
//!
//! ```text
//!   0       1   report rate with the receiver, 1 by cable: 0 = 125 Hz, doubling up to 6 = 8000 Hz
//!   2       1   default DPI slot      3   DPI shift slot
//!   4    5x 5   DPI slots: horizontal, vertical (u16 LITTLE-endian, 0 = unused), lift-off
//!               distance (0: not set by the profile, 1 low, 2 medium, 3 high)
//!  33       1   power mode           34   angle snapping     35  2  how many times it was written
//!  37       1   from format 7: bunny hop, in tens of ms (10 to 100; 0xFF: off)
//!  38    2x 3   format 8: left and right buttons: click point x 4, rapid trigger x 4 (bit 0:
//!               on), strength of the click felt x 4
//!  44       2   idle for this long: saves power       46   2  switches off
//!  48   12x 4   button bindings     112   12x 4 bindings while G-shift is held
//! 160      48   name
//! end-2     2   CRC (BE)
//! ```
//!
//! The profile keeps the raw sector and reads fields from it: bytes Rigsapp does not
//! understand are never touched, and writing back an unmodified profile gives the very same
//! bytes. Each setter changes only its field and recomputes the CRC. In C++ one might overlay
//! a packed struct; here fields are read explicitly with slices, which checks bounds and keeps
//! the byte order visible.

use std::ops::RangeInclusive;

use super::binding::ButtonBinding;
use super::led_effect::{LED_EFFECT_LEN, LedEffect};
use super::{FormatError, crc16_ccitt, sector_crc_ok};
use crate::color::Rgb;

/// Profile formats whose layout Rigsapp knows.
pub const SUPPORTED_FORMATS: [u8; 9] = [1, 2, 3, 4, 5, 6, 7, 8, 10];
pub const DPI_SLOT_COUNT: usize = 5;
/// Binding slots in a profile, at most ([`Profile::binding_slots`]); only the device's
/// `button_count` first ones are used.
pub const BINDING_SLOTS: usize = 16;
pub const LED_SLOT_COUNT: usize = 2;

/// Where a family of formats keeps its fields.
#[derive(Debug, PartialEq, Eq)]
struct Layout {
    default_dpi_slot: usize,
    shift_dpi_slot: usize,
    dpi_slots: usize,
    /// Bytes from one DPI slot to the next.
    dpi_slot_len: usize,
    angle_snapping: usize,
    save_power: usize,
    switch_off: usize,
    bindings: usize,
    shift_bindings: usize,
    binding_slots: usize,
}

/// Formats 1 to 5.
const FIRST: Layout = Layout {
    default_dpi_slot: 1,
    shift_dpi_slot: 2,
    dpi_slots: 3,
    dpi_slot_len: 2,
    angle_snapping: 17,
    save_power: 28,
    switch_off: 30,
    bindings: 32,
    shift_bindings: 96,
    binding_slots: 16,
};
/// Format 10: the vertical DPI took the place of the last bindings.
const FIRST_WITH_Y: Layout = Layout {
    binding_slots: 13,
    ..FIRST
};
/// Formats 6 to 8.
const SECOND: Layout = Layout {
    default_dpi_slot: 2,
    shift_dpi_slot: 3,
    dpi_slots: 4,
    dpi_slot_len: 5,
    angle_snapping: 34,
    save_power: 44,
    switch_off: 46,
    bindings: 48,
    shift_bindings: 112,
    binding_slots: 12,
};

/// First layout only.
const REPORT_INTERVAL: usize = 0;
/// First layout only.
const COLOR: usize = 13;
/// Format 10 only.
const DPI_Y_SLOTS: usize = 86;
/// Second layout: a rate for each way the mouse is connected ([`Link`]).
const RATE_WIRELESS: usize = 0;
const RATE_WIRED: usize = 1;
/// Second layout: places inside a DPI slot.
const SLOT_Y: usize = 2;
const SLOT_LIFT_OFF: usize = 4;
/// Formats 7 and 8.
const BUNNY_HOP: usize = 37;
/// Format 8: 3 bytes for the left button, 3 for the right one.
const ANALOG: usize = 38;
const ANALOG_LEN: usize = 3;
const BINDING_LEN: usize = 4;
const NAME: usize = 160;
const NAME_LEN: usize = 48;
const LEDS: usize = 208;
/// Second copy of the LED effects, kept identical to the first.
const LEDS_COPY: usize = 230;
/// End of the last field (second LED copy), before the CRC.
const LAYOUT_END: usize = 252;
/// Formats with LED effects.
const FORMATS_WITH_LEDS: [u8; 5] = [2, 3, 4, 5, 10];

/// The buttons whose click point can be set (format 8): left, then right.
pub const ANALOG_BUTTONS: usize = 2;

/// How the mouse talks to the PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Wireless,
    Wired,
}

/// How high the lifted mouse still follows its move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiftOff {
    Low,
    Medium,
    High,
}

impl LiftOff {
    pub const ALL: [Self; 3] = [Self::Low, Self::Medium, Self::High];

    pub const fn from_wire(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Low),
            2 => Some(Self::Medium),
            3 => Some(Self::High),
            _ => None,
        }
    }

    pub const fn to_wire(self) -> u8 {
        match self {
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 3,
        }
    }
}

/// Bunny hop: the times it accepts, in ms.
pub const BUNNY_HOP_MS: RangeInclusive<u16> = 100..=1000;

/// A main button that measures how far it is pressed (PRO X2 SUPERSTRIKE), in the mouse's own
/// steps: the feature 0x1B0C says how many there are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnalogButton {
    /// How far it is pressed before it clicks.
    pub click_point: u8,
    /// How far it comes back up before it can click again; kept while it is off.
    pub rapid_trigger: u8,
    pub rapid_trigger_on: bool,
    /// How strongly the click is felt.
    pub haptics: u8,
}

/// The rate a wire index stands for: 0 = 125 Hz, doubling up to 6 = 8000 Hz.
pub const fn rate_from_index(index: u8) -> Option<u16> {
    if index <= 6 { Some(125 << index) } else { None }
}

pub fn rate_to_index(hertz: u16) -> Option<u8> {
    (0..=6).find(|&index| rate_from_index(index) == Some(hertz))
}

/// One DPI slot in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DpiSlot {
    x: u16,
    /// 0: this format has no vertical DPI.
    y: u16,
    /// 0: this format (or this mouse) does not set it.
    lift_off: u8,
}

/// Longest profile name, in UTF-16 units.
pub const MAX_NAME_UNITS: usize = NAME_LEN / 2;

/// What an idle wireless mouse does, in seconds: the unit is taken from what the two fields
/// hold on such mice, no document gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepDelays {
    pub save_power: u16,
    pub switch_off: u16,
}

/// An onboard profile, as the raw bytes of its sector (CRC included).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    format: u8,
    layout: &'static Layout,
    bytes: Vec<u8>,
}

impl Profile {
    /// Wraps a profile sector read from a device whose description reports `format`.
    pub fn parse(format: u8, bytes: Vec<u8>) -> Result<Self, FormatError> {
        if !SUPPORTED_FORMATS.contains(&format) {
            return Err(FormatError::new(format!("profile format {format} is not supported")));
        }
        if bytes.len() < LAYOUT_END + 2 {
            return Err(FormatError::new(format!(
                "a profile needs at least {} bytes, the sector has {}",
                LAYOUT_END + 2,
                bytes.len()
            )));
        }
        let layout = match format {
            10 => &FIRST_WITH_Y,
            6..=8 => &SECOND,
            _ => &FIRST,
        };
        Ok(Self { format, layout, bytes })
    }

    pub fn format(&self) -> u8 {
        self.format
    }

    /// The whole sector, CRC included.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn crc_ok(&self) -> bool {
        sector_crc_ok(&self.bytes)
    }

    /// Formats 6 to 8: a report rate for each link, a DPI for each axis, a lift-off distance.
    fn is_second(&self) -> bool {
        self.layout == &SECOND
    }

    /// How many buttons the profile can bind.
    pub fn binding_slots(&self) -> usize {
        self.layout.binding_slots
    }

    /// Interval between two reports to the computer, in ms (1 = 1000 Hz). Formats with a rate
    /// for each link: 0, see [`Self::report_rate_hz`].
    pub fn report_interval_ms(&self) -> u8 {
        if self.is_second() {
            0
        } else {
            self.bytes[REPORT_INTERVAL]
        }
    }

    /// Reports per second over `link`; `None`: this format has one rate for both
    /// ([`Self::report_interval_ms`]), or the value is unknown.
    pub fn report_rate_hz(&self, link: Link) -> Option<u16> {
        self.is_second()
            .then(|| self.bytes[rate_offset(link)])
            .and_then(rate_from_index)
    }

    /// Slot selected when the profile is activated (0-based).
    pub fn default_dpi_slot(&self) -> u8 {
        self.bytes[self.layout.default_dpi_slot]
    }

    /// Slot used while the DPI shift button is held (0-based).
    pub fn shift_dpi_slot(&self) -> u8 {
        self.bytes[self.layout.shift_dpi_slot]
    }

    /// The DPI slots; `None` for an unused slot.
    pub fn dpi_slots(&self) -> [Option<u16>; DPI_SLOT_COUNT] {
        self.stages().map(|stage| stage.map(|stage| stage.x))
    }

    /// The vertical DPI of each slot; `None`: this format has one DPI for both directions.
    pub fn dpi_y_slots(&self) -> Option<[Option<u16>; DPI_SLOT_COUNT]> {
        self.has_dpi_y()
            .then(|| self.stages().map(|stage| stage.map(|stage| stage.y)))
    }

    fn has_dpi_y(&self) -> bool {
        self.is_second() || self.format == 10
    }

    /// The lift-off distance of the slots in use, which Rigsapp keeps the same in all of them:
    /// the default slot's. `None`: the profile does not set it.
    pub fn lift_off(&self) -> Option<LiftOff> {
        let stages = self.stages();
        let slot = stages.get(usize::from(self.default_dpi_slot())).copied().flatten();
        slot.or(stages[0]).and_then(|stage| LiftOff::from_wire(stage.lift_off))
    }

    /// Time during which jumps on the wheel are gathered into one movement ("BHOP"):
    /// `Some(None)` = off; `None`: this format does not have it.
    pub fn bunny_hop_ms(&self) -> Option<Option<u16>> {
        matches!(self.format, 7 | 8).then(|| {
            let ms = u16::from(self.bytes[BUNNY_HOP]) * 10;
            BUNNY_HOP_MS.contains(&ms).then_some(ms)
        })
    }

    /// The left (0) and right (1) buttons that measure how far they are pressed.
    pub fn analog_button(&self, button: usize) -> Option<AnalogButton> {
        if self.format != 8 || button >= ANALOG_BUTTONS {
            return None;
        }
        let at = ANALOG + ANALOG_LEN * button;
        let bytes = &self.bytes[at..at + ANALOG_LEN];
        if bytes.contains(&0xFF) {
            return None;
        }
        Some(AnalogButton {
            click_point: bytes[0] >> 2,
            rapid_trigger: bytes[1] >> 2,
            rapid_trigger_on: bytes[1] & 1 == 1,
            haptics: bytes[2] >> 2,
        })
    }

    fn stages(&self) -> [Option<DpiSlot>; DPI_SLOT_COUNT] {
        std::array::from_fn(|slot| {
            let offset = self.layout.dpi_slots + self.layout.dpi_slot_len * slot;
            let read = |at: usize| u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]]);
            let x = read(offset);
            if x == 0x0000 || x == 0xFFFF {
                return None;
            }
            let (y, lift_off) = if self.is_second() {
                (read(offset + SLOT_Y), self.bytes[offset + SLOT_LIFT_OFF])
            } else if self.format == 10 {
                (read(DPI_Y_SLOTS + 2 * slot), 0)
            } else {
                (0, 0)
            };
            Some(DpiSlot { x, y, lift_off })
        })
    }

    fn write_stage(&mut self, slot: usize, stage: Option<DpiSlot>) {
        // Unused slots hold 0, as Logitech's software writes them.
        let DpiSlot { x, y, lift_off } = stage.unwrap_or(DpiSlot {
            x: 0,
            y: 0,
            lift_off: 0,
        });
        let offset = self.layout.dpi_slots + self.layout.dpi_slot_len * slot;
        self.write_u16(offset, x);
        if self.is_second() {
            self.write_u16(offset + SLOT_Y, y);
            self.bytes[offset + SLOT_LIFT_OFF] = lift_off;
        } else if self.format == 10 {
            self.write_u16(DPI_Y_SLOTS + 2 * slot, y);
        }
    }

    fn write_u16(&mut self, offset: usize, value: u16) {
        self.bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    /// A slot not used yet: the same DPI in both directions, the lift-off of the others.
    fn new_stage(&self, dpi: u16) -> DpiSlot {
        DpiSlot {
            x: dpi,
            y: if self.has_dpi_y() { dpi } else { 0 },
            lift_off: self.stages()[0].map_or(0, |stage| stage.lift_off),
        }
    }

    /// The profile's own colour; `None`: this format has none.
    pub fn color(&self) -> Option<Rgb> {
        (!self.is_second()).then(|| Rgb::new(self.bytes[COLOR], self.bytes[COLOR + 1], self.bytes[COLOR + 2]))
    }

    /// Angle snapping: small sideways moves are straightened. `None`: the profile does not set
    /// it, which is how a mouse without it is told apart (the G502 HERO: 0xFF everywhere).
    pub fn angle_snapping(&self) -> Option<bool> {
        match self.bytes[self.layout.angle_snapping] {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    /// `None`: the profile does not set them (a wired mouse holds 0xFFFF in both).
    pub fn sleep(&self) -> Option<SleepDelays> {
        let read = |at: usize| u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]]);
        let delays = SleepDelays {
            save_power: read(self.layout.save_power),
            switch_off: read(self.layout.switch_off),
        };
        let set = |seconds: u16| seconds != 0 && seconds != 0xFFFF;
        (set(delays.save_power) && set(delays.switch_off)).then_some(delays)
    }

    /// Binding of button `slot` (0-based, below [`Self::binding_slots`]).
    pub fn binding(&self, slot: usize) -> Option<ButtonBinding> {
        self.binding_at(self.layout.bindings, slot)
    }

    /// Binding of button `slot` while G-shift is held.
    pub fn shift_binding(&self, slot: usize) -> Option<ButtonBinding> {
        self.binding_at(self.layout.shift_bindings, slot)
    }

    fn binding_at(&self, base: usize, slot: usize) -> Option<ButtonBinding> {
        if slot >= self.layout.binding_slots {
            return None;
        }
        let offset = base + BINDING_LEN * slot;
        let bytes: [u8; BINDING_LEN] = self.bytes[offset..offset + BINDING_LEN]
            .try_into()
            .expect("slice of BINDING_LEN bytes");
        Some(ButtonBinding::decode(bytes))
    }

    /// Profile name; `None` when unset (all zeros or all 0xFF).
    pub fn name(&self) -> Option<String> {
        let units: Vec<u16> = self.bytes[NAME..NAME + NAME_LEN]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|&unit| unit != 0x0000 && unit != 0xFFFF)
            .collect();
        if units.is_empty() {
            return None;
        }
        Some(
            char::decode_utf16(units)
                .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
        )
    }

    /// Lighting effect of LED slot `slot`; `None` if the format has no LED effects.
    pub fn led(&self, slot: usize) -> Option<LedEffect> {
        if !FORMATS_WITH_LEDS.contains(&self.format) || slot >= LED_SLOT_COUNT {
            return None;
        }
        let offset = LEDS + LED_EFFECT_LEN * slot;
        let bytes: [u8; LED_EFFECT_LEN] = self.bytes[offset..offset + LED_EFFECT_LEN]
            .try_into()
            .expect("slice of LED_EFFECT_LEN bytes");
        Some(LedEffect::decode(bytes))
    }

    /// Sets the report interval, in ms (1 = 1000 Hz … 8 = 125 Hz).
    pub fn set_report_interval_ms(&mut self, interval: u8) -> Result<(), FormatError> {
        if !(1..=8).contains(&interval) {
            return Err(FormatError::new(format!(
                "report interval {interval} ms is out of range (1 to 8)"
            )));
        }
        if self.is_second() {
            return Err(FormatError::new("this mouse has a report rate for each connection"));
        }
        self.bytes[REPORT_INTERVAL] = interval;
        self.seal();
        Ok(())
    }

    /// Sets the reports per second over `link`, for a format that has one for each.
    pub fn set_report_rate_hz(&mut self, link: Link, hertz: u16) -> Result<(), FormatError> {
        if !self.is_second() {
            return Err(FormatError::new("this mouse has one report rate for all connections"));
        }
        let index = rate_to_index(hertz).ok_or_else(|| FormatError::new(format!("{hertz} Hz is not a report rate")))?;
        self.bytes[rate_offset(link)] = index;
        self.seal();
        Ok(())
    }

    /// Sets the vertical DPI of slot `slot` (0-based, in use).
    pub fn set_dpi_y(&mut self, slot: usize, dpi: u16) -> Result<(), FormatError> {
        check_dpi(dpi)?;
        if !self.has_dpi_y() {
            return Err(FormatError::new("this mouse has one DPI for both directions"));
        }
        self.used_dpi_slot(slot)?;
        let stage = self.stages()[slot].map(|stage| DpiSlot { y: dpi, ..stage });
        self.write_stage(slot, stage);
        self.seal();
        Ok(())
    }

    /// Sets the lift-off distance of every slot in use. Refused where the profile does not
    /// hold it ([`Self::lift_off`]).
    pub fn set_lift_off(&mut self, distance: LiftOff) -> Result<(), FormatError> {
        if self.lift_off().is_none() {
            return Err(FormatError::new("this mouse has no lift-off distance in its profiles"));
        }
        for (slot, stage) in self.stages().into_iter().enumerate() {
            if let Some(stage) = stage {
                let lift_off = distance.to_wire();
                self.write_stage(slot, Some(DpiSlot { lift_off, ..stage }));
            }
        }
        self.seal();
        Ok(())
    }

    /// `None` turns it off.
    pub fn set_bunny_hop_ms(&mut self, ms: Option<u16>) -> Result<(), FormatError> {
        if self.bunny_hop_ms().is_none() {
            return Err(FormatError::new("this mouse has no bunny hop setting"));
        }
        self.bytes[BUNNY_HOP] = match ms {
            None => 0xFF,
            Some(ms) if BUNNY_HOP_MS.contains(&ms) => u8::try_from(ms / 10).expect("100 at most"),
            Some(ms) => {
                return Err(FormatError::new(format!(
                    "bunny hop goes from 100 to 1000 ms, not {ms}"
                )));
            }
        };
        self.seal();
        Ok(())
    }

    /// Sets the left (0) or right (1) button. Refused where the profile does not hold it
    /// ([`Self::analog_button`]). The caller checks the steps the mouse accepts.
    pub fn set_analog_button(&mut self, button: usize, set: AnalogButton) -> Result<(), FormatError> {
        if self.analog_button(button).is_none() {
            return Err(FormatError::new("this mouse's buttons have no click point to set"));
        }
        if [set.click_point, set.rapid_trigger, set.haptics]
            .iter()
            .any(|&step| step >= 0x3F)
        {
            return Err(FormatError::new("out of range"));
        }
        let at = ANALOG + ANALOG_LEN * button;
        // The bits Rigsapp does not know stay as they are.
        let unknown = |byte: u8, known: u8| byte & 0x03 & !known;
        self.bytes[at] = set.click_point << 2 | unknown(self.bytes[at], 0);
        self.bytes[at + 1] = set.rapid_trigger << 2 | u8::from(set.rapid_trigger_on) | unknown(self.bytes[at + 1], 1);
        self.bytes[at + 2] = set.haptics << 2 | unknown(self.bytes[at + 2], 0);
        self.seal();
        Ok(())
    }

    /// Refused where the profile does not hold this setting ([`Self::angle_snapping`]).
    pub fn set_angle_snapping(&mut self, on: bool) -> Result<(), FormatError> {
        if self.angle_snapping().is_none() {
            return Err(FormatError::new("this mouse has no angle snapping"));
        }
        self.bytes[self.layout.angle_snapping] = u8::from(on);
        self.seal();
        Ok(())
    }

    /// Refused where the profile does not hold these settings ([`Self::sleep`]).
    pub fn set_sleep(&mut self, delays: SleepDelays) -> Result<(), FormatError> {
        if self.sleep().is_none() {
            return Err(FormatError::new("this mouse has no sleep delays"));
        }
        let SleepDelays { save_power, switch_off } = delays;
        if save_power == 0 || switch_off == 0xFFFF || save_power > switch_off {
            return Err(FormatError::new("a mouse saves power before it switches off"));
        }
        self.write_u16(self.layout.save_power, save_power);
        self.write_u16(self.layout.switch_off, switch_off);
        self.seal();
        Ok(())
    }

    /// Names the profile; an empty name removes it.
    pub fn set_name(&mut self, name: &str) -> Result<(), FormatError> {
        let units: Vec<u16> = name.encode_utf16().collect();
        if units.len() > MAX_NAME_UNITS || name.chars().any(char::is_control) || name.contains('\u{FFFF}') {
            return Err(FormatError::new(format!(
                "a profile's name has {MAX_NAME_UNITS} characters at most, on one line"
            )));
        }
        let bytes = &mut self.bytes[NAME..NAME + NAME_LEN];
        bytes.fill(0);
        for (place, unit) in bytes.chunks_exact_mut(2).zip(units) {
            place.copy_from_slice(&unit.to_le_bytes());
        }
        self.seal();
        Ok(())
    }

    /// Sets DPI slot `slot` (0-based). A slot may follow the used ones, not leave a gap. The
    /// vertical DPI follows when it was the same.
    pub fn set_dpi(&mut self, slot: usize, dpi: u16) -> Result<(), FormatError> {
        check_dpi(dpi)?;
        let used = self.dpi_slots().iter().take_while(|dpi| dpi.is_some()).count();
        if slot >= DPI_SLOT_COUNT || slot > used {
            return Err(FormatError::new(format!(
                "DPI slot {} cannot be set: {used} slot(s) in use, at most {DPI_SLOT_COUNT}",
                slot + 1
            )));
        }
        let stage = match self.stages()[slot] {
            Some(stage) => DpiSlot {
                x: dpi,
                y: if stage.y == stage.x { dpi } else { stage.y },
                ..stage
            },
            None => self.new_stage(dpi),
        };
        self.write_stage(slot, Some(stage));
        self.seal();
        Ok(())
    }

    /// Replaces all the DPI slots with 1 to 5 values; the other slots become unused. The
    /// default and shift slots move to the last value when they pointed past it. A value kept
    /// keeps its vertical DPI.
    pub fn set_dpi_slots(&mut self, values: &[u16]) -> Result<(), FormatError> {
        if values.is_empty() || values.len() > DPI_SLOT_COUNT {
            return Err(FormatError::new(format!(
                "a profile has 1 to {DPI_SLOT_COUNT} DPI slots, got {}",
                values.len()
            )));
        }
        for &dpi in values {
            check_dpi(dpi)?;
        }
        let before = self.stages();
        let stages: Vec<DpiSlot> = values
            .iter()
            .enumerate()
            .map(|(slot, &dpi)| {
                let same = |stage: &DpiSlot| stage.x == dpi;
                let here = before.get(slot).copied().flatten().filter(same);
                here.or_else(|| before.iter().flatten().copied().find(same))
                    .unwrap_or_else(|| self.new_stage(dpi))
            })
            .collect();
        for slot in 0..DPI_SLOT_COUNT {
            self.write_stage(slot, stages.get(slot).copied());
        }
        let last = u8::try_from(values.len() - 1).expect("at most 5 slots");
        for field in [self.layout.default_dpi_slot, self.layout.shift_dpi_slot] {
            self.bytes[field] = self.bytes[field].min(last);
        }
        self.seal();
        Ok(())
    }

    /// Removes DPI slot `slot` (0-based, in use): the following ones move down. The default
    /// and shift slots keep their DPI value when it was in a following slot; when theirs is
    /// the slot removed, they take the value that follows it (the last one, if none follows).
    /// The last slot left cannot be removed.
    pub fn remove_dpi_slot(&mut self, slot: usize) -> Result<(), FormatError> {
        let removed = self.used_dpi_slot(slot)?;
        let mut values: Vec<u16> = self.dpi_slots().iter().map_while(|dpi| *dpi).collect();
        if values.len() < 2 {
            return Err(FormatError::new("the last DPI slot cannot be removed".to_owned()));
        }
        // `used_dpi_slot` does not see a gap before `slot`: a profile with one is left alone.
        if slot >= values.len() {
            return Err(FormatError::new(format!("DPI slot {} is not in use", slot + 1)));
        }
        values.remove(slot);
        let (default_field, shift_field) = (self.layout.default_dpi_slot, self.layout.shift_dpi_slot);
        let (default, shift) = (self.bytes[default_field], self.bytes[shift_field]);
        self.set_dpi_slots(&values)?;
        let last = u8::try_from(values.len() - 1).expect("at most 5 slots");
        for (field, was) in [(default_field, default), (shift_field, shift)] {
            let now = if was > removed { was - 1 } else { was };
            self.bytes[field] = now.min(last);
        }
        self.seal();
        Ok(())
    }

    /// Makes DPI slot `slot` (0-based, in use) the one selected when the profile is activated.
    pub fn set_default_dpi_slot(&mut self, slot: usize) -> Result<(), FormatError> {
        let slot = self.used_dpi_slot(slot)?;
        self.bytes[self.layout.default_dpi_slot] = slot;
        self.seal();
        Ok(())
    }

    /// Makes DPI slot `slot` (0-based, in use) the one used while the DPI shift ("sniper")
    /// button is held.
    pub fn set_shift_dpi_slot(&mut self, slot: usize) -> Result<(), FormatError> {
        let slot = self.used_dpi_slot(slot)?;
        self.bytes[self.layout.shift_dpi_slot] = slot;
        self.seal();
        Ok(())
    }

    /// `slot` as a byte, if it holds a DPI value.
    fn used_dpi_slot(&self, slot: usize) -> Result<u8, FormatError> {
        match (self.dpi_slots().get(slot), u8::try_from(slot)) {
            (Some(Some(_)), Ok(slot)) => Ok(slot),
            _ => Err(FormatError::new(format!("DPI slot {} is not in use", slot + 1))),
        }
    }

    /// Sets the binding of button `slot`.
    pub fn set_binding(&mut self, slot: usize, binding: ButtonBinding) -> Result<(), FormatError> {
        self.set_binding_at(self.layout.bindings, slot, binding)
    }

    /// Sets the binding of button `slot` while G-shift is held.
    pub fn set_shift_binding(&mut self, slot: usize, binding: ButtonBinding) -> Result<(), FormatError> {
        self.set_binding_at(self.layout.shift_bindings, slot, binding)
    }

    fn set_binding_at(&mut self, base: usize, slot: usize, binding: ButtonBinding) -> Result<(), FormatError> {
        if slot >= self.layout.binding_slots {
            return Err(FormatError::new(format!("there is no button slot {slot}")));
        }
        let offset = base + BINDING_LEN * slot;
        self.bytes[offset..offset + BINDING_LEN].copy_from_slice(&binding.encode());
        self.seal();
        Ok(())
    }

    /// Sets LED slot `slot`, in both copies of the LED effects.
    pub fn set_led(&mut self, slot: usize, effect: &LedEffect) -> Result<(), FormatError> {
        if !FORMATS_WITH_LEDS.contains(&self.format) || slot >= LED_SLOT_COUNT {
            return Err(FormatError::new(format!(
                "profile format {} has no LED slot {slot}",
                self.format
            )));
        }
        if matches!(effect, LedEffect::Unknown(_)) {
            return Err(FormatError::new("an unknown effect cannot be written"));
        }
        let encoded = effect.encode();
        for base in [LEDS, LEDS_COPY] {
            let offset = base + LED_EFFECT_LEN * slot;
            self.bytes[offset..offset + LED_EFFECT_LEN].copy_from_slice(&encoded);
        }
        self.seal();
        Ok(())
    }

    /// Recomputes the CRC stored in the last two bytes (big-endian).
    fn seal(&mut self) {
        let end = self.bytes.len() - 2;
        let crc = crc16_ccitt(&self.bytes[..end]);
        self.bytes[end..].copy_from_slice(&crc.to_be_bytes());
    }
}

const fn rate_offset(link: Link) -> usize {
    match link {
        Link::Wireless => RATE_WIRELESS,
        Link::Wired => RATE_WIRED,
    }
}

/// 0 and 0xFFFF mark unused slots: they cannot be a resolution.
fn check_dpi(dpi: u16) -> Result<(), FormatError> {
    if dpi == 0 || dpi == 0xFFFF {
        return Err(FormatError::new(format!("{dpi} is not a valid DPI value")));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::logitech_hidpp20::onboard::backup::tests::g502_backup;
    use crate::logitech_hidpp20::onboard::binding::{KeyModifiers, MouseButtons, SpecialAction};
    use crate::logitech_hidpp20::onboard::led_effect::Brightness;
    use crate::logitech_hidpp20::onboard::{Sector, sector_crc_ok};

    pub(crate) fn g502_profile(number: u8) -> Profile {
        let backup = g502_backup();
        let bytes = backup.memory.sector(Sector::writable(number)).expect("profile sector");
        Profile::parse(backup.memory.description.profile_format, bytes.to_vec()).expect("valid profile")
    }

    #[test]
    fn every_real_sector_in_use_has_a_valid_crc() {
        let backup = g502_backup();
        for page in 0..=5 {
            assert!(
                sector_crc_ok(backup.memory.sector(Sector::writable(page)).unwrap()),
                "page {page}"
            );
        }
    }

    #[test]
    fn decodes_a_real_g502_profile() {
        // Profile 3: 500 Hz, one DPI slot (2400), back and G6 on the middle button, G7/G8 on
        // Ctrl+C/Ctrl+V, fixed white lighting.
        let profile = g502_profile(3);
        assert!(profile.crc_ok());
        assert_eq!(profile.report_interval_ms(), 2);
        assert_eq!((profile.default_dpi_slot(), profile.shift_dpi_slot()), (0, 0));
        assert_eq!(profile.dpi_slots(), [Some(2400), None, None, None, None]);
        assert_eq!(profile.binding(0), Some(ButtonBinding::Mouse(MouseButtons::LEFT)));
        assert_eq!(profile.binding(3), Some(ButtonBinding::Mouse(MouseButtons::MIDDLE)));
        assert_eq!(
            profile.binding(7),
            Some(ButtonBinding::Key {
                modifiers: KeyModifiers(KeyModifiers::CTRL),
                usage: 0x19
            })
        );
        assert_eq!(
            profile.binding(8),
            Some(ButtonBinding::Special(SpecialAction::ProfileCycle))
        );
        assert_eq!(profile.binding(11), Some(ButtonBinding::Disabled));
        assert_eq!(profile.shift_binding(0), Some(ButtonBinding::Disabled));
        assert_eq!(profile.binding(16), None);
        assert_eq!(profile.name(), None);
        let white = LedEffect::Fixed {
            color: Rgb::new(0xFF, 0xFF, 0xFF),
        };
        assert_eq!(profile.led(0), Some(white));
        assert_eq!(profile.led(1), Some(white));
        assert_eq!(profile.led(2), None);
    }

    #[test]
    fn names_a_profile_and_takes_the_name_away() {
        let mut profile = g502_profile(2);
        let before = profile.clone();
        profile.set_name("Été 🎮").unwrap();
        assert_eq!(profile.name().as_deref(), Some("Été 🎮"));
        assert!(profile.crc_ok());
        profile.set_name(&"x".repeat(24)).unwrap();
        assert_eq!(profile.name().unwrap().len(), 24);
        assert!(profile.set_name(&"x".repeat(25)).is_err());
        assert!(profile.set_name("a\nb").is_err());
        profile.set_name("").unwrap();
        assert_eq!(profile, before, "zeros again");
    }

    #[test]
    fn a_wired_mouse_without_snapping_refuses_both() {
        let mut profile = g502_profile(2);
        let before = profile.clone();
        assert_eq!((profile.angle_snapping(), profile.sleep()), (None, None));
        assert!(profile.set_angle_snapping(true).is_err());
        let delays = SleepDelays {
            save_power: 60,
            switch_off: 300,
        };
        assert!(profile.set_sleep(delays).is_err());
        assert_eq!(profile, before);

        // One that holds them.
        profile.bytes[FIRST.angle_snapping] = 0;
        profile.bytes[FIRST.save_power..FIRST.switch_off + 2].copy_from_slice(&[0x3C, 0x00, 0x2C, 0x01]);
        assert_eq!(profile.sleep(), Some(delays));
        profile.set_angle_snapping(true).unwrap();
        assert_eq!(profile.angle_snapping(), Some(true));
        let delays = SleepDelays {
            save_power: 120,
            switch_off: 900,
        };
        profile.set_sleep(delays).unwrap();
        assert_eq!(profile.sleep(), Some(delays));
        assert!(profile.crc_ok());
        for (save_power, switch_off) in [(0, 60), (90, 60), (60, 0xFFFF)] {
            assert!(profile.set_sleep(SleepDelays { save_power, switch_off }).is_err());
        }
    }

    #[test]
    fn decodes_every_real_binding_and_effect_without_unknown_bytes() {
        for number in 1..=5 {
            let profile = g502_profile(number);
            for slot in 0..BINDING_SLOTS {
                for binding in [profile.binding(slot), profile.shift_binding(slot)] {
                    assert!(
                        !matches!(binding, Some(ButtonBinding::Unknown(_))),
                        "profile {number}, slot {slot}: {binding:?}"
                    );
                }
            }
            for slot in 0..LED_SLOT_COUNT {
                assert!(
                    !matches!(profile.led(slot), Some(LedEffect::Unknown(_))),
                    "profile {number}"
                );
            }
        }
        let active = g502_profile(2);
        assert_eq!(active.dpi_slots(), [Some(400), Some(800), Some(1600), Some(2400), None]);
        assert_eq!(
            active.default_dpi_slot(),
            2,
            "1600 DPI, the active DPI read from the mouse"
        );
        assert_eq!(
            active.led(0),
            Some(LedEffect::Breathing {
                color: Rgb::new(0x00, 0xDC, 0xFF),
                period_ms: 8000,
                brightness: Brightness::FULL
            })
        );
    }

    #[test]
    fn reads_the_profile_of_a_real_wireless_mouse() {
        #[rustfmt::skip]
        let start = [
            0x01, 0x00, 0x00, 0x20, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF,
            0xFF, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x3C, 0x00, 0x2C, 0x01,
            0x80, 0x01, 0x00, 0x01, 0x80, 0x01, 0x00, 0x02, 0x80, 0x01, 0x00, 0x04, 0x80, 0x01, 0x00, 0x08,
            0x80, 0x02, 0x00, 0x1B, 0x80, 0x01, 0x00, 0x10, 0x90, 0x01, 0xFF, 0xFF, 0x90, 0x02, 0xFF, 0xFF,
            0x90, 0x0A, 0xFF, 0xFF, 0x80, 0x02, 0x00, 0x21, 0x80, 0x02, 0x00, 0x22, 0xFF, 0xFF, 0xFF, 0xFF,
        ];
        #[rustfmt::skip]
        let end = [
            0x0F, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x64, 0x00, 0x00, 0x0F, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x64, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x64, 0x00,
            0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x64, 0x00, 0x00, 0x00, 0x06, 0x51,
        ];
        let mut bytes = vec![0xFF; 255];
        bytes[..start.len()].copy_from_slice(&start);
        bytes[LEDS..].copy_from_slice(&end);
        let profile = Profile::parse(3, bytes).unwrap();
        assert!(profile.crc_ok());
        assert_eq!((profile.angle_snapping(), profile.name()), (Some(false), None));
        let delays = SleepDelays {
            save_power: 60,
            switch_off: 300,
        };
        assert_eq!(profile.sleep(), Some(delays));
    }

    #[test]
    fn reads_names_and_little_endian_dpi() {
        let mut bytes = g502_profile(3).bytes().to_vec();
        bytes[3..7].copy_from_slice(&[0x90, 0x01, 0xFF, 0xFF]); // 400, then an unused slot
        for (i, unit) in "Jeu".encode_utf16().enumerate() {
            bytes[160 + 2 * i..162 + 2 * i].copy_from_slice(&unit.to_le_bytes());
        }
        let profile = Profile::parse(3, bytes).unwrap();
        assert!(!profile.crc_ok());
        assert_eq!(profile.dpi_slots()[..2], [Some(400), None]);
        assert_eq!(profile.name().as_deref(), Some("Jeu"));
    }

    #[test]
    fn refuses_unknown_formats_and_short_sectors() {
        let bytes = g502_profile(3).bytes().to_vec();
        assert!(Profile::parse(9, bytes.clone()).is_err());
        assert!(Profile::parse(2, bytes[..200].to_vec()).is_err());
        let format_1 = Profile::parse(1, bytes).unwrap();
        assert_eq!(format_1.led(0), None);
    }

    /// Offsets where two sectors differ.
    fn changed(before: &Profile, after: &Profile) -> Vec<usize> {
        (0..before.bytes().len())
            .filter(|&i| before.bytes()[i] != after.bytes()[i])
            .collect()
    }

    const CRC: [usize; 2] = [254, 255];

    #[test]
    fn changes_one_dpi_slot_and_the_crc_only() {
        let before = g502_profile(2);
        let mut after = before.clone();
        after.set_dpi(1, 1200).unwrap(); // 800 (20 03) -> 1200 (B0 04), little-endian
        assert!(after.crc_ok());
        assert_eq!(after.dpi_slots(), [Some(400), Some(1200), Some(1600), Some(2400), None]);
        assert_eq!(changed(&before, &after), [&[5, 6][..], &CRC].concat());
        // A fifth slot may be added, a gap may not.
        after.set_dpi(4, 3200).unwrap();
        let mut gap = g502_profile(3);
        assert!(gap.set_dpi(2, 800).is_err());
        assert!(gap.set_dpi(0, 0).is_err());
        assert!(gap.set_dpi(5, 800).is_err());
    }

    #[test]
    fn replaces_all_dpi_slots() {
        let mut profile = g502_profile(2); // default slot 3 (index 2), shift slot 1
        profile.set_dpi_slots(&[800, 3200]).unwrap();
        assert_eq!(profile.dpi_slots(), [Some(800), Some(3200), None, None, None]);
        assert_eq!((profile.default_dpi_slot(), profile.shift_dpi_slot()), (1, 0));
        assert_eq!(&profile.bytes()[7..13], &[0; 6], "unused slots hold 0");
        assert!(profile.crc_ok());
        assert!(profile.set_dpi_slots(&[]).is_err());
        assert!(profile.set_dpi_slots(&[400; 6]).is_err());
        assert!(profile.set_dpi_slots(&[400, 0xFFFF]).is_err());
    }

    #[test]
    fn removing_a_slot_keeps_the_default_and_shift_values() {
        let before = g502_profile(2); // 4 slots in use, default slot index 2, shift slot index 0
        let values: Vec<u16> = before.dpi_slots().iter().flatten().copied().collect();
        let at = |profile: &Profile, slot: u8| profile.dpi_slots()[usize::from(slot)];

        // A slot before the default one: the default keeps its DPI, one slot lower.
        let mut after = before.clone();
        after.remove_dpi_slot(1).unwrap();
        assert_eq!(
            after.dpi_slots()[..3],
            [Some(values[0]), Some(values[2]), Some(values[3])]
        );
        assert_eq!(after.dpi_slots()[3..], [None, None]);
        assert_eq!((after.default_dpi_slot(), after.shift_dpi_slot()), (1, 0));
        assert_eq!(at(&after, after.default_dpi_slot()), Some(values[2]));
        assert!(after.crc_ok());

        // The shift slot itself: it takes the value that follows; the default keeps its own.
        let mut after = before.clone();
        after.remove_dpi_slot(0).unwrap();
        assert_eq!((after.default_dpi_slot(), after.shift_dpi_slot()), (1, 0));
        assert_eq!(at(&after, after.default_dpi_slot()), Some(values[2]));
        assert_eq!(at(&after, after.shift_dpi_slot()), Some(values[1]));

        // A slot after both: nothing moves. The last slot, when it is the default: the new last.
        let mut after = before.clone();
        after.remove_dpi_slot(3).unwrap();
        assert_eq!((after.default_dpi_slot(), after.shift_dpi_slot()), (2, 0));
        after.remove_dpi_slot(2).unwrap();
        assert_eq!((after.default_dpi_slot(), after.shift_dpi_slot()), (1, 0));

        // Not an unused slot, and never the last one left.
        assert!(after.remove_dpi_slot(2).is_err());
        after.remove_dpi_slot(1).unwrap();
        assert!(after.remove_dpi_slot(0).is_err());
        assert_eq!(after.dpi_slots(), [Some(values[0]), None, None, None, None]);
    }

    #[test]
    fn chooses_the_default_and_shift_slots_among_those_in_use() {
        let before = g502_profile(2); // 4 slots in use, default slot index 2, shift slot index 0
        let mut after = before.clone();
        after.set_default_dpi_slot(3).unwrap();
        after.set_shift_dpi_slot(1).unwrap();
        assert_eq!((after.default_dpi_slot(), after.shift_dpi_slot()), (3, 1));
        assert_eq!(changed(&before, &after), [&[1, 2][..], &CRC].concat());
        assert!(after.crc_ok());
        for unused in [4, 5, 200] {
            assert!(after.set_default_dpi_slot(unused).is_err(), "{unused}");
            assert!(after.set_shift_dpi_slot(unused).is_err(), "{unused}");
        }
    }

    #[test]
    fn writes_both_copies_of_an_led_effect() {
        let before = g502_profile(3);
        let mut after = before.clone();
        let red = LedEffect::Fixed {
            color: Rgb::new(0xFF, 0x00, 0x00),
        };
        after.set_led(0, &red).unwrap();
        assert_eq!(after.led(0), Some(red));
        // White FFFFFF -> red FF0000: bytes 2-3 of both copies of slot 0.
        assert_eq!(changed(&before, &after), [&[210, 211, 232, 233][..], &CRC].concat());
        assert!(after.crc_ok());
        assert!(after.set_led(2, &red).is_err());
        assert!(after.set_led(0, &LedEffect::Unknown([0x42; 11])).is_err());
        let mut format_1 = Profile::parse(1, before.bytes().to_vec()).unwrap();
        assert!(format_1.set_led(0, &red).is_err());
    }

    #[test]
    fn changes_bindings_and_report_rate() {
        let before = g502_profile(3);
        let mut after = before.clone();
        after
            .set_binding(7, ButtonBinding::Special(SpecialAction::DpiUp))
            .unwrap();
        assert_eq!(after.binding(7), Some(ButtonBinding::Special(SpecialAction::DpiUp)));
        after
            .set_shift_binding(0, ButtonBinding::Mouse(MouseButtons::LEFT))
            .unwrap();
        after.set_report_interval_ms(1).unwrap();
        assert_eq!(after.report_interval_ms(), 1);
        let offsets = changed(&before, &after);
        assert!(
            offsets
                .iter()
                .all(|&i| i == 0 || (60..64).contains(&i) || (96..100).contains(&i) || i >= 254)
        );
        assert!(after.crc_ok());
        assert!(after.set_binding(16, ButtonBinding::Disabled).is_err());
        assert!(after.set_report_interval_ms(9).is_err());
        assert!(after.set_report_interval_ms(0).is_err());
    }

    #[test]
    fn writing_back_the_same_values_changes_nothing() {
        let before = g502_profile(2);
        let mut after = before.clone();
        after.set_dpi(2, 1600).unwrap();
        after.set_led(1, &before.led(1).unwrap()).unwrap();
        after.set_binding(0, before.binding(0).unwrap()).unwrap();
        after.set_report_interval_ms(before.report_interval_ms()).unwrap();
        assert_eq!(after, before);
    }

    fn superstrike_profile() -> Profile {
        Profile::parse(8, crate::fake::superstrike_profile()).unwrap()
    }

    #[test]
    fn reads_and_changes_the_second_layout() {
        let before = superstrike_profile();
        assert_eq!(
            (
                before.report_rate_hz(Link::Wireless),
                before.report_rate_hz(Link::Wired),
                before.report_interval_ms()
            ),
            (Some(8000), Some(1000), 0)
        );
        assert_eq!(before.dpi_slots(), [Some(800), Some(1200), Some(1600), None, None]);
        assert_eq!(before.dpi_y_slots(), Some(before.dpi_slots()));
        assert_eq!((before.default_dpi_slot(), before.shift_dpi_slot()), (1, 0));
        assert_eq!(before.lift_off(), Some(LiftOff::Medium));
        assert_eq!(before.bunny_hop_ms(), Some(None));
        assert_eq!(before.angle_snapping(), Some(false));
        assert_eq!(before.sleep().map(|delays| delays.switch_off), Some(300));
        assert_eq!(before.binding(1), Some(ButtonBinding::Mouse(MouseButtons::RIGHT)));
        assert_eq!((before.binding(12), before.color(), before.led(0)), (None, None, None));
        let left = AnalogButton {
            click_point: 5,
            rapid_trigger: 2,
            rapid_trigger_on: true,
            haptics: 3,
        };
        assert_eq!(before.analog_button(0), Some(left));
        assert_eq!(
            before.analog_button(1).map(|button| button.rapid_trigger_on),
            Some(false)
        );
        assert_eq!(before.analog_button(2), None);

        let mut after = before.clone();
        after.set_report_rate_hz(Link::Wireless, 2000).unwrap();
        after.set_dpi(0, 900).unwrap();
        after.set_dpi_y(1, 1000).unwrap();
        after.set_lift_off(LiftOff::Low).unwrap();
        after.set_bunny_hop_ms(Some(500)).unwrap();
        after
            .set_analog_button(0, AnalogButton { click_point: 1, ..left })
            .unwrap();
        assert!(after.crc_ok());
        let crc = [253, 254];
        let expected = [&[0, 4, 6, 8, 11, 12, 13, 18, 37, 38][..], &crc].concat();
        assert_eq!(changed(&before, &after), expected);
        assert_eq!(after.dpi_y_slots().unwrap()[..2], [Some(900), Some(1000)]);
        assert_eq!(after.bunny_hop_ms(), Some(Some(500)));

        // Not set together any more: the vertical DPI stays, also once a slot is gone.
        after.set_dpi(1, 1300).unwrap();
        after.remove_dpi_slot(0).unwrap();
        assert_eq!(after.dpi_slots()[..3], [Some(1300), Some(1600), None]);
        assert_eq!(after.dpi_y_slots().unwrap()[..3], [Some(1000), Some(1600), None]);
        assert_eq!(after.default_dpi_slot(), 0);

        assert!(after.set_report_interval_ms(1).is_err());
        assert!(after.set_report_rate_hz(Link::Wired, 750).is_err());
        assert!(after.set_bunny_hop_ms(Some(90)).is_err());
        assert!(after.set_dpi_y(4, 800).is_err());
        assert!(after.set_binding(12, ButtonBinding::Disabled).is_err());
    }

    #[test]
    fn a_format_10_profile_has_a_vertical_dpi_of_its_own() {
        let mut bytes = g502_profile(2).bytes().to_vec();
        for (slot, dpi) in [400_u16, 700, 1600, 2400, 0].into_iter().enumerate() {
            bytes[86 + 2 * slot..88 + 2 * slot].copy_from_slice(&dpi.to_le_bytes());
        }
        let mut profile = Profile::parse(10, bytes).unwrap();
        assert_eq!(profile.dpi_y_slots().unwrap()[1], Some(700));
        assert_eq!((profile.binding_slots(), profile.binding(13)), (13, None));
        profile.set_dpi(0, 500).unwrap();
        assert_eq!(profile.dpi_y_slots().unwrap()[0], Some(500));
        assert!(profile.set_report_rate_hz(Link::Wired, 1000).is_err());
        // The mice Rigsapp knew before have none of it.
        let mut hero = g502_profile(2);
        assert_eq!(
            (hero.dpi_y_slots(), hero.lift_off(), hero.bunny_hop_ms()),
            (None, None, None)
        );
        assert!(hero.set_dpi_y(0, 800).is_err() && hero.set_lift_off(LiftOff::Low).is_err());
        assert!(hero.set_bunny_hop_ms(None).is_err() && hero.analog_button(0).is_none());
    }
}
