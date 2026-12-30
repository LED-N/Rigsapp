//! What the mouse keeps for one profile, as it sends it: values are read and set where they are
//! in its blocks, and the bytes Rigsapp does not understand stay as they are.

use super::{Block, Dialect, Model, REPORT_LEN};
use crate::color::Rgb;

/// Actions the mouse keeps: its buttons first (see the device's file).
pub const SLOTS: usize = 16;
/// The most DPI stages the maker's software offers.
pub const MAX_STAGES: usize = 6;

/// Report rates in Hz, and the mouse's number for each.
const RATE_CODES: [(u16, u8); 7] = [
    (125, 8),
    (250, 4),
    (500, 2),
    (1000, 1),
    (2000, 0x84),
    (4000, 0x82),
    (8000, 0x81),
];
pub const RATES: [u16; 7] = [125, 250, 500, 1000, 2000, 4000, 8000];

/// The longest delay before sleep, in seconds. Rigsapp's own limit: the mouse counts in 16 bits.
pub const MAX_DELAY: u16 = 3600;
pub const MAX_DEBOUNCE: u8 = 10;

/// Where each value is in the settings block of the "block" dialect.
mod at {
    pub const RATE: usize = 9;
    pub const DEBOUNCE: usize = 10;
    pub const FLAGS: usize = 12;
    pub const FLAG_RIPPLE: u8 = 1 << 2;
    pub const LIFT_OFF: usize = 52;
    pub const SNAPPING: usize = 53;
    pub const SLEEP_BLUETOOTH: usize = 40;
    pub const OFF_BLUETOOTH: usize = 42;
    pub const SLEEP_RADIO: usize = 44;
    pub const OFF_RADIO: usize = 46;
}

/// What the Angry Miao Infinity has elsewhere in that block. Its click delay is a number of
/// reports above 1000 Hz, and each connection has its own; "never" is the greatest delay.
mod infinity_at {
    pub const FLAG_RIPPLE: u8 = 1;
    pub const DEBOUNCE_RADIO: usize = 61;
    pub const DEBOUNCE_BLUETOOTH: usize = 62;
    pub const MOTION_SYNC: usize = 63;
    pub const NEVER: u16 = u16::MAX;
}

/// The same for the "single" dialect.
mod single_at {
    pub const DEBOUNCE: usize = 9;
    pub const SLEEP_RADIO: usize = 11;
    pub const SLEEP_BLUETOOTH: usize = 13;
    pub const RATE: usize = 15;
    pub const LIFT_OFF: usize = 16;
    pub const SNAPPING: usize = 17;
    pub const RIPPLE: usize = 18;
    pub const MOTION_SYNC: usize = 19;
}

/// The "single" dialect: where a value is, on how many bytes, and the command that sets it.
pub(super) const SINGLE_SETS: [(usize, usize, u8); 8] = [
    (single_at::DEBOUNCE, 1, 0x04),
    (single_at::SLEEP_RADIO, 2, 0x06),
    (single_at::SLEEP_BLUETOOTH, 2, 0x07),
    (single_at::RATE, 1, 0x08),
    (single_at::LIFT_OFF, 1, 0x11),
    (single_at::SNAPPING, 1, 0x12),
    (single_at::RIPPLE, 1, 0x13),
    (single_at::MOTION_SYNC, 1, 0x14),
];

/// In the DPI block of both dialects.
const DPI_ACTIVE: usize = 2;
const DPI_COUNT: usize = 3;
const DPI_X: usize = 8;
const DPI_Y: usize = 24;
const DPI_COLOUR: usize = 40;

/// When the mouse, left alone, rests; each connection has its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delay {
    /// By the receiver: it dozes.
    Radio,
    /// Then sleeps deeply.
    RadioOff,
    Bluetooth,
    BluetoothOff,
}

impl Delay {
    pub const ALL: [Self; 4] = [Self::Radio, Self::RadioOff, Self::Bluetooth, Self::BluetoothOff];
}

/// A DPI stage, and the colour the mouse shows for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stage {
    pub dpi: u16,
    /// Another DPI up and down, if it has one.
    pub vertical: Option<u16>,
    pub colour: Rgb,
}

impl Stage {
    pub fn new(dpi: u16, colour: Rgb) -> Self {
        Self {
            dpi,
            vertical: None,
            colour,
        }
    }
}

/// What a button does, as the mouse keeps it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Action(pub [u8; 4]);

const CONTROL: u8 = 0xE0;

impl Action {
    pub const DISABLED: Self = Self([0; 4]);
    /// The next DPI stage, the first after the last.
    pub const DPI_CYCLE: Self = Self([0x14, 0, 0, 0]);
    pub const DPI_UP: Self = Self([0x14, 0, 1, 0]);
    pub const PROFILE_CYCLE: Self = Self([0x08, 0, 3, 0]);

    /// The maker's software writes it in two ways.
    pub fn is_disabled(self) -> bool {
        matches!(self.0, [0, 0, 0 | 3, 0])
    }

    /// A mouse button: 0 left, 1 right, 2 wheel, 3 back, 4 forward.
    pub fn mouse(button: u8) -> Option<Self> {
        (button < 5).then_some(Self([0x01, 0, 0xF0 + button, 0]))
    }

    pub fn mouse_button(self) -> Option<u8> {
        match self.0 {
            [0x01, 0, code @ 0xF0..=0xF4, 0] => Some(code - 0xF0),
            _ => None,
        }
    }

    /// A key (HID usage) and the modifiers held with it (HID bits).
    pub fn key(usage: u8, modifiers: u8) -> Self {
        // A modifier key says its own bit twice: once is enough.
        let own = if usage >= CONTROL { 1 << (usage & 7) } else { 0 };
        let modifiers = modifiers & !own;
        if modifiers.is_power_of_two() {
            // Two keys, as the maker's software writes Ctrl+C.
            let first = CONTROL + u8::try_from(modifiers.trailing_zeros()).unwrap_or(0);
            Self([0, 0, first, usage])
        } else {
            Self([0, modifiers, usage, 0])
        }
    }

    /// The key and modifiers of [`Self::key`], a modifier key with its own bit.
    pub fn as_key(self) -> Option<(u8, u8)> {
        let bit = |usage: u8| 1_u8 << (usage & 7);
        let modifier = |usage: u8| (CONTROL..=0xE7).contains(&usage);
        match self.0 {
            [0, _, 0, _] => None,
            [0, modifiers, usage, 0] if modifier(usage) => Some((usage, modifiers | bit(usage))),
            [0, modifiers, usage, 0] => Some((usage, modifiers)),
            [0, modifiers, first, usage] if modifier(first) => {
                let own = if modifier(usage) { bit(usage) } else { 0 };
                Some((usage, modifiers | bit(first) | own))
            }
            _ => None,
        }
    }

    /// A media key (HID consumer usage).
    pub fn media(usage: u16) -> Self {
        let [low, high] = usage.to_le_bytes();
        Self([0x03, 0, low, high])
    }

    pub fn as_media(self) -> Option<u16> {
        match self.0 {
            [0x03, 0, low, high] if (low, high) != (0, 0) => Some(u16::from_le_bytes([low, high])),
            _ => None,
        }
    }

    /// The macro in this place of the mouse's memory.
    pub fn play_macro(index: u8, mode: u8) -> Self {
        Self([0x09, mode, index, 0])
    }

    pub fn macro_index(self) -> Option<u8> {
        (self.0[0] == 0x09).then_some(self.0[2])
    }
}

/// One profile of a mouse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    model: Model,
    profile: u8,
    options: Block,
    dpi: Block,
    actions: [Action; SLOTS],
}

impl Config {
    /// From what the mouse answered; refused when it does not look like settings.
    pub(super) fn new(
        model: Model,
        profile: u8,
        options: Block,
        dpi: Block,
        actions: [Action; SLOTS],
    ) -> Result<Self, String> {
        let config = Self {
            model,
            profile,
            options,
            dpi,
            actions,
        };
        let count = usize::from(dpi[DPI_COUNT]);
        if !(1..=8).contains(&count) || usize::from(dpi[DPI_ACTIVE]) >= count {
            return Err(format!(
                "the mouse describes its DPI stages in an unknown way ({count})"
            ));
        }
        if config.used_stages().next().is_none() {
            return Err("the mouse gives no DPI stage".to_owned());
        }
        if profile >= model.profiles {
            return Err(format!(
                "the mouse says it uses profile {}, which it has not",
                profile + 1
            ));
        }
        if config.rate().is_none() {
            return Err("the mouse gives its report rate in an unknown way".to_owned());
        }
        Ok(config)
    }

    pub fn model(&self) -> Model {
        self.model
    }

    pub fn dialect(&self) -> Dialect {
        self.model.dialect
    }

    /// From 0.
    pub fn profile(&self) -> u8 {
        self.profile
    }

    pub fn options(&self) -> &Block {
        &self.options
    }

    pub fn dpi(&self) -> &Block {
        &self.dpi
    }

    pub fn actions(&self) -> &[Action; SLOTS] {
        &self.actions
    }

    pub fn set_action(&mut self, slot: usize, action: Action) -> Result<(), String> {
        *self.actions.get_mut(slot).ok_or("there is no such button")? = action;
        Ok(())
    }

    fn at(&self, block: usize, single: usize) -> usize {
        match self.model.dialect {
            Dialect::Block => block,
            Dialect::Single => single,
        }
    }

    /// In Hz.
    pub fn rate(&self) -> Option<u16> {
        let code = self.options[self.at(at::RATE, single_at::RATE)];
        RATE_CODES.iter().find(|known| known.1 == code).map(|known| known.0)
    }

    pub fn set_rate(&mut self, hertz: u16) -> Result<(), String> {
        let code = RATE_CODES.iter().find(|known| known.0 == hertz);
        let place = self.at(at::RATE, single_at::RATE);
        let debounce = self.debounce();
        self.options[place] = code.ok_or_else(|| format!("{hertz} Hz is not supported"))?.1;
        if self.model.infinity {
            self.set_debounce(debounce)?;
        }
        Ok(())
    }

    /// Reports in a millisecond, for the click delay of the Infinity.
    fn reports_per_ms(&self) -> u8 {
        let rate = self.rate().unwrap_or(1000);
        u8::try_from(rate / 1000).unwrap_or(1).max(1)
    }

    /// How long a button is ignored after it moved, in ms.
    pub fn debounce(&self) -> u8 {
        let raw = self.options[self.at(at::DEBOUNCE, single_at::DEBOUNCE)];
        if self.model.infinity {
            raw.div_ceil(self.reports_per_ms()).min(MAX_DEBOUNCE)
        } else {
            raw
        }
    }

    pub fn min_debounce(&self) -> u8 {
        // The other dialect takes 0 for "no change".
        u8::from(self.model.dialect == Dialect::Single)
    }

    pub fn set_debounce(&mut self, ms: u8) -> Result<(), String> {
        if !(self.min_debounce()..=MAX_DEBOUNCE).contains(&ms) {
            return Err(format!("{ms} ms is not {} to {MAX_DEBOUNCE} ms", self.min_debounce()));
        }
        let place = self.at(at::DEBOUNCE, single_at::DEBOUNCE);
        self.options[place] = ms;
        if self.model.infinity {
            // As its software does: 10 ms are 79 reports at 8000 Hz.
            let reports = match self.reports_per_ms() {
                few @ 1..=2 => ms * few,
                many => (ms * many).saturating_sub(1),
            };
            self.options[place] = reports;
            self.options[infinity_at::DEBOUNCE_RADIO] = reports;
            self.options[infinity_at::DEBOUNCE_BLUETOOTH] = ms;
        }
        Ok(())
    }

    /// How high the mouse is lifted before its sensor stops, in tenths of a millimetre; 0 when it
    /// says something else.
    pub fn lift_off(&self) -> u8 {
        let number = self.options[self.at(at::LIFT_OFF, single_at::LIFT_OFF)];
        self.lift_offs().get(usize::from(number)).copied().unwrap_or(0)
    }

    /// The distances it takes.
    pub fn lift_offs(&self) -> &'static [u8] {
        self.model.lift_offs
    }

    pub fn set_lift_off(&mut self, tenths: u8) -> Result<(), String> {
        let number = self.lift_offs().iter().position(|known| *known == tenths);
        let number = number.and_then(|number| u8::try_from(number).ok());
        let place = self.at(at::LIFT_OFF, single_at::LIFT_OFF);
        self.options[place] = number.ok_or_else(|| format!("{tenths} tenths of a mm is not a height of its own"))?;
        Ok(())
    }

    pub fn snapping(&self) -> bool {
        self.options[self.at(at::SNAPPING, single_at::SNAPPING)] != 0
    }

    pub fn set_snapping(&mut self, on: bool) {
        let place = self.at(at::SNAPPING, single_at::SNAPPING);
        self.options[place] = u8::from(on);
    }

    fn ripple_flag(&self) -> u8 {
        if self.model.infinity {
            infinity_at::FLAG_RIPPLE
        } else {
            at::FLAG_RIPPLE
        }
    }

    pub fn ripple(&self) -> bool {
        match self.model.dialect {
            Dialect::Block => self.options[at::FLAGS] & self.ripple_flag() != 0,
            Dialect::Single => self.options[single_at::RIPPLE] != 0,
        }
    }

    pub fn set_ripple(&mut self, on: bool) {
        match self.model.dialect {
            Dialect::Block if on => self.options[at::FLAGS] |= self.ripple_flag(),
            Dialect::Block => self.options[at::FLAGS] &= !self.ripple_flag(),
            Dialect::Single => self.options[single_at::RIPPLE] = u8::from(on),
        }
    }

    /// `None`: this circuit has no such setting.
    pub fn motion_sync(&self) -> Option<bool> {
        self.motion_sync_at().map(|at| self.options[at] != 0)
    }

    fn motion_sync_at(&self) -> Option<usize> {
        match self.model {
            Model { infinity: true, .. } => Some(infinity_at::MOTION_SYNC),
            Model {
                dialect: Dialect::Single,
                ..
            } => Some(single_at::MOTION_SYNC),
            _ => None,
        }
    }

    pub fn set_motion_sync(&mut self, on: bool) -> Result<(), String> {
        let at = self.motion_sync_at().ok_or("this mouse has no motion sync setting")?;
        self.options[at] = u8::from(on);
        Ok(())
    }

    fn delay_at(&self, delay: Delay) -> Option<usize> {
        if self.model.infinity && matches!(delay, Delay::RadioOff | Delay::BluetoothOff) {
            return None;
        }
        match (self.model.dialect, delay) {
            (Dialect::Block, Delay::Radio) => Some(at::SLEEP_RADIO),
            (Dialect::Block, Delay::RadioOff) => Some(at::OFF_RADIO),
            (Dialect::Block, Delay::Bluetooth) => Some(at::SLEEP_BLUETOOTH),
            (Dialect::Block, Delay::BluetoothOff) => Some(at::OFF_BLUETOOTH),
            (Dialect::Single, Delay::Radio) => Some(single_at::SLEEP_RADIO),
            (Dialect::Single, Delay::Bluetooth) => Some(single_at::SLEEP_BLUETOOTH),
            (Dialect::Single, Delay::RadioOff | Delay::BluetoothOff) => None,
        }
    }

    /// In seconds, 0 for never; `None`: this circuit has no such setting.
    pub fn delay(&self, delay: Delay) -> Option<u16> {
        let seconds = pair(&self.options, self.delay_at(delay)?);
        let never = self.model.infinity && seconds == infinity_at::NEVER;
        Some(if never { 0 } else { seconds })
    }

    pub fn set_delay(&mut self, delay: Delay, seconds: u16) -> Result<(), String> {
        let at = self.delay_at(delay).ok_or("this mouse has no such delay")?;
        if seconds > MAX_DELAY {
            return Err(format!("{seconds} s is more than {MAX_DELAY} s"));
        }
        let never = self.model.infinity && seconds == 0;
        let kept = if never { infinity_at::NEVER } else { seconds };
        self.options[at..at + 2].copy_from_slice(&kept.to_le_bytes());
        Ok(())
    }

    /// The DPI stage in use (from 0).
    pub fn active_stage(&self) -> usize {
        let active = usize::from(self.dpi[DPI_ACTIVE]);
        self.used_stages().position(|stage| stage == active).unwrap_or(0)
    }

    /// Whether the mouse says how many stages it could have, those not in use at 0: some of a
    /// model do, others say how many are in use.
    fn has_empty_stages(&self) -> bool {
        let mut stages = 0..usize::from(self.dpi[DPI_COUNT]).min(8);
        self.model.empty_stages || stages.any(|stage| pair(&self.dpi, DPI_X + stage * 2) == 0)
    }

    /// Where the stages in use are kept.
    fn used_stages(&self) -> impl Iterator<Item = usize> {
        (0..usize::from(self.dpi[DPI_COUNT])).filter(|stage| pair(&self.dpi, DPI_X + stage * 2) != 0)
    }

    pub fn stages(&self) -> Vec<Stage> {
        self.used_stages()
            .map(|stage| {
                let dpi = pair(&self.dpi, DPI_X + stage * 2);
                let vertical = pair(&self.dpi, DPI_Y + stage * 2);
                let colour = DPI_COLOUR + stage * 3;
                Stage {
                    dpi,
                    vertical: (vertical != dpi).then_some(vertical),
                    colour: Rgb::new(self.dpi[colour], self.dpi[colour + 1], self.dpi[colour + 2]),
                }
            })
            .collect()
    }

    /// The colour kept for a stage, in use or not: what one more stage shows.
    pub fn stage_colour(&self, stage: usize) -> Option<Rgb> {
        let bytes = self.dpi.get(DPI_COLOUR + stage * 3..DPI_COLOUR + stage * 3 + 3)?;
        Some(Rgb::new(bytes[0], bytes[1], bytes[2]))
    }

    /// All the stages (1 to [`MAX_STAGES`]) and the one in use.
    pub fn set_stages(&mut self, stages: &[Stage], active: usize) -> Result<(), String> {
        // Eight are kept if the mouse came with more than Rigsapp sets.
        let most = MAX_STAGES.max(usize::from(self.dpi[DPI_COUNT])).min(8);
        if stages.is_empty() || stages.len() > most || active >= stages.len() {
            return Err(format!("a mouse has 1 to {most} DPI stages, one of them in use"));
        }
        let small = |value: usize| u8::try_from(value).unwrap_or(0);
        self.dpi[DPI_ACTIVE] = small(active);
        if self.has_empty_stages() {
            if stages.len() > usize::from(self.dpi[DPI_COUNT]) {
                return Err(format!("this mouse has {} DPI stages at most", self.dpi[DPI_COUNT]));
            }
            for stage in stages.len()..usize::from(self.dpi[DPI_COUNT]) {
                self.dpi[DPI_X + stage * 2..][..2].fill(0);
                self.dpi[DPI_Y + stage * 2..][..2].fill(0);
            }
        } else {
            self.dpi[DPI_COUNT] = small(stages.len());
        }
        for (index, stage) in stages.iter().enumerate() {
            let vertical = stage.vertical.unwrap_or(stage.dpi);
            self.dpi[DPI_X + index * 2..][..2].copy_from_slice(&stage.dpi.to_le_bytes());
            self.dpi[DPI_Y + index * 2..][..2].copy_from_slice(&vertical.to_le_bytes());
            let Rgb { red, green, blue } = stage.colour;
            self.dpi[DPI_COLOUR + index * 3..][..3].copy_from_slice(&[red, green, blue]);
        }
        Ok(())
    }

    /// The settings of `other`, but for the DPI stage in use when it still exists: the mouse's
    /// button chose it since.
    pub fn take_settings(&mut self, other: &Self) {
        let active = self.dpi[DPI_ACTIVE];
        self.options = other.options;
        self.dpi = other.dpi;
        self.actions = other.actions;
        let used = self.used_stages().any(|stage| stage == usize::from(active));
        if used {
            self.dpi[DPI_ACTIVE] = active;
        }
    }

    /// The settings block as the maker's software sends it back: two bytes are always the same.
    pub(super) fn options_to_write(&self) -> Block {
        let mut options = self.options;
        if self.model.infinity {
            return options;
        }
        options[17] = 0xFF;
        options[18] = 0x08;
        options
    }

    /// The "single" commands (and their length) for the values that differ from `before`.
    pub(super) fn single_sets(&self, before: &Self) -> Vec<([u8; 3], usize)> {
        SINGLE_SETS
            .iter()
            .filter(|(at, length, _)| self.options[*at..at + length] != before.options[*at..at + length])
            .map(|&(at, length, command)| {
                let mut arguments = [command, 0, 0];
                arguments[1..=length].copy_from_slice(&self.options[at..at + length]);
                (arguments, length + 1)
            })
            .collect()
    }

    /// Whether the mouse, read again, kept these settings; otherwise which it did not. Only
    /// what Rigsapp sets is looked at: the mouse may change the rest by itself.
    pub(super) fn check_kept(&self, read: &Self) -> Result<(), &'static str> {
        let same = |what, same: bool| if same { Ok(()) } else { Err(what) };
        same("the report rate", self.rate() == read.rate())?;
        same("the click delay", self.debounce() == read.debounce())?;
        same("the lift-off distance", self.lift_off() == read.lift_off())?;
        same("angle snapping", self.snapping() == read.snapping())?;
        same("ripple control", self.ripple() == read.ripple())?;
        same("motion sync", self.motion_sync() == read.motion_sync())?;
        for delay in Delay::ALL {
            same("a sleep delay", self.delay(delay) == read.delay(delay))?;
        }
        same("the DPI stages", self.stages() == read.stages())?;
        same("the buttons", self.actions == read.actions)
    }
}

fn pair(block: &[u8; REPORT_LEN], at: usize) -> u16 {
    u16::from_le_bytes([block[at], block[at + 1]])
}
