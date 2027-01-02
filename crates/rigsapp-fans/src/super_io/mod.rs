//! The motherboard's own chip ("Super I/O"), which drives the fans plugged into it: found at
//! one of two ports, it says what it is, then its fans are a few registers each.
//!
//! What is written is always one fan's registers, listed by [`Chip::registers`], and the values
//! they had are kept first ([`Saved`]) to put them back as they were.
//!
//! Known chips: Nuvoton NCT6779 to NCT6799 (ASUS, ASRock, Gigabyte, MSI), NCT6683, NCT6686 and
//! NCT6687 (MSI and others), ITE IT8613 to IT8772 (Gigabyte, ASRock, ASUS…). Left out: Fintek,
//! older Nuvoton and ITE chips, and MSI's boards since 2024 (an NCT6687 set another way).
//!
//! On some MSI motherboards, the same chip has the lights ([`msi_light`]).

mod ite;
pub mod msi_light;
mod nuvoton;
mod nuvoton_ec;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use std::io;

/// The slowest a motherboard's fan is asked to turn: many stop altogether below.
pub const LEAST: u8 = 30;

/// The ports of one of the two places a chip can be at, reached through the driver.
pub trait Ports {
    /// A byte to the place's own port: the words that open its configuration.
    fn knock(&mut self, byte: u8) -> io::Result<()>;
    fn config(&mut self, register: u8) -> io::Result<u8>;
    fn set_config(&mut self, register: u8, value: u8) -> io::Result<()>;
    /// Lets the chip's own port ranges be used, with the configuration open.
    fn find_ranges(&mut self) -> io::Result<()>;
    fn read(&mut self, port: u16) -> io::Result<u8>;
    fn write(&mut self, port: u16, value: u8) -> io::Result<()>;
    /// The time the chip needs between two steps.
    fn pause(&mut self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Turning {
    pub rpm: Option<u16>,
    pub speed: Option<u8>,
}

/// A fan's registers as they were before Rigsapp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub chip: String,
    pub fan: u8,
    pub registers: Vec<(u16, u8)>,
}

/// One family of chips. Registers have the chip's own numbers.
trait Chip {
    fn name(&self) -> &'static str;
    fn fans(&self) -> u8;
    fn settable(&self) -> bool {
        true
    }
    fn turning(&self, io: &mut dyn Ports, fan: u8) -> io::Result<Turning>;
    /// Where the motherboard's own temperature is, on the chips that say which one it is.
    fn board_temperature(&self, maker: &str) -> Option<u16> {
        let _ = maker;
        None
    }
    /// The registers that [`Chip::set`] changes, in the order they are put back.
    fn registers(&self, fan: u8) -> Vec<u16>;
    fn get(&self, io: &mut dyn Ports, register: u16) -> io::Result<u8>;
    fn set(&self, io: &mut dyn Ports, fan: u8, speed: u8, before: &[(u16, u8)]) -> io::Result<()>;
    fn restore(&self, io: &mut dyn Ports, fan: u8, before: &[(u16, u8)]) -> io::Result<()>;
    /// Before the first use, and after the PC slept.
    fn wake(&self, io: &mut dyn Ports) -> io::Result<()> {
        let _ = io;
        Ok(())
    }
}

/// The chips of a motherboard, each with its ports.
pub struct Board<P> {
    chips: Vec<(P, Box<dyn Chip>)>,
    /// The chip that has the motherboard's lights, and them.
    light: Option<(usize, msi_light::Light)>,
}

impl<P: Ports> Board<P> {
    /// Looks at the first and the second place. `board`: the motherboard's name, as Windows
    /// has it.
    pub fn find(places: impl IntoIterator<Item = P>, board: &str) -> io::Result<Self> {
        let mut chips = Vec::new();
        let mut light = None;
        for (place, mut ports) in places.into_iter().enumerate() {
            for find in [nuvoton::find, ite::find] {
                if let Some(chip) = find(&mut ports, place == 0, board)? {
                    if light.is_none() {
                        light = msi_light::find(&mut ports, board)?.map(|light| (chips.len(), light));
                    }
                    chips.push((ports, chip));
                    break;
                }
            }
        }
        Ok(Self { chips, light })
    }

    pub fn is_empty(&self) -> bool {
        self.chips.is_empty()
    }

    /// Each fan's place: chip and number from 0.
    pub fn fans(&self) -> Vec<(usize, u8)> {
        let fans = |(index, (_, chip)): (usize, &(P, Box<dyn Chip>))| (0..chip.fans()).map(move |fan| (index, fan));
        self.chips.iter().enumerate().flat_map(fans).collect()
    }

    pub fn name(&self, chip: usize) -> &'static str {
        self.chips.get(chip).map_or("", |(_, chip)| chip.name())
    }

    pub fn settable(&self, chip: usize) -> bool {
        self.chips.get(chip).is_some_and(|(_, chip)| chip.settable())
    }

    fn chip(&mut self, index: usize) -> io::Result<(&mut P, &dyn Chip)> {
        let missing = || io::Error::new(io::ErrorKind::NotFound, "no such chip");
        let place = self.chips.get_mut(index).ok_or_else(missing)?;
        Ok((&mut place.0, place.1.as_ref()))
    }

    pub fn turning(&mut self, chip: usize, fan: u8) -> io::Result<Turning> {
        let (ports, chip) = self.chip(chip)?;
        chip.turning(ports, fan)
    }

    /// The motherboard's own temperature, in degrees. `maker`: who made the motherboard, as
    /// Windows has it.
    pub fn temperature(&mut self, maker: &str) -> Option<f32> {
        self.chips.iter_mut().find_map(|(ports, chip)| {
            let value = chip.get(ports, chip.board_temperature(maker)?).ok()?;
            // Nothing plugged in reads as far too cold or too hot.
            (5..=110).contains(&value).then(|| f32::from(value))
        })
    }

    pub fn wake(&mut self) -> io::Result<()> {
        self.chips.iter_mut().try_for_each(|(ports, chip)| chip.wake(ports))
    }

    pub fn has_light(&self) -> bool {
        self.light.is_some()
    }

    fn light(&mut self) -> io::Result<(&mut P, &mut msi_light::Light)> {
        let missing = || io::Error::new(io::ErrorKind::NotFound, "no light here");
        let (chip, light) = self.light.as_mut().ok_or_else(missing)?;
        Ok((&mut self.chips.get_mut(*chip).ok_or_else(missing)?.0, light))
    }

    /// What its registers hold: to keep before the first [`Board::show`].
    pub fn read_light(&mut self) -> io::Result<Vec<(u8, u8)>> {
        let (ports, light) = self.light()?;
        light.read(ports)
    }

    /// One colour on everything it lights.
    pub fn show(&mut self, colour: [u8; 3]) -> io::Result<()> {
        let (ports, light) = self.light()?;
        light.show(ports, colour)
    }

    /// Gives the lights their pins on the chip, until [`Board::restore_light`].
    pub fn use_light_pins(&mut self) -> io::Result<()> {
        let (ports, light) = self.light()?;
        light.use_pins(ports)
    }

    pub fn restore_light(&mut self, before: &[(u8, u8)]) -> io::Result<()> {
        let (ports, light) = self.light()?;
        light.restore(ports, before)
    }

    /// What to keep before the first [`Board::set`].
    pub fn save(&mut self, chip: usize, fan: u8) -> io::Result<Saved> {
        let (ports, chip) = self.chip(chip)?;
        let mut registers = Vec::new();
        for register in chip.registers(fan) {
            registers.push((register, chip.get(ports, register)?));
        }
        Ok(Saved {
            chip: chip.name().to_owned(),
            fan,
            registers,
        })
    }

    pub fn set(&mut self, chip: usize, speed: u8, before: &Saved) -> io::Result<()> {
        let (ports, chip) = self.chip(chip)?;
        if !chip.settable() || !fits(chip, before) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "this fan cannot be set"));
        }
        chip.set(ports, before.fan, speed.clamp(LEAST, 100), &before.registers)
    }

    pub fn restore(&mut self, before: &Saved) -> io::Result<()> {
        for (ports, chip) in &mut self.chips {
            if chip.settable() && fits(chip.as_ref(), before) {
                return chip.restore(ports, before.fan, &before.registers);
            }
        }
        Err(io::Error::new(io::ErrorKind::NotFound, "another motherboard"))
    }
}

fn fits(chip: &dyn Chip, before: &Saved) -> bool {
    before.chip == chip.name()
        && before.fan < chip.fans()
        && before
            .registers
            .iter()
            .map(|(register, _)| *register)
            .eq(chip.registers(before.fan))
}

/// Percent to the chip's 0 to 255, and back.
fn byte(speed: u8) -> u8 {
    ((u16::from(speed.min(100)) * 255 + 50) / 100) as u8
}

fn percent(byte: u8) -> u8 {
    ((u16::from(byte) * 100 + 127) / 255) as u8
}

/// A chip's base address, as its configuration has it.
fn base(io: &mut dyn Ports, device: u8) -> io::Result<u16> {
    io.set_config(0x07, device)?;
    Ok(u16::from_be_bytes([io.config(0x60)?, io.config(0x61)?]) & 0xFFF8)
}

fn plausible(base: u16) -> bool {
    (0x100..0xFFF0).contains(&base)
}
