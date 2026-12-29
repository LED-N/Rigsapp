//! The lights of some MSI motherboards, 2016 to 2019: the board's own and what is plugged into
//! its 12 V headers (JRGB1, JRGB2), one colour for all. The headers of strips whose lights each
//! have a colour (JRAINBOW) are not driven from here.
//!
//! The chip holds eight pictures it goes through, all the same here, with 16 levels for each
//! of red, green and blue. Everything is in its registers, that the motherboard writes again
//! each time the PC starts: nothing is stored. Only the registers of [`REGISTERS`] are ever
//! written, only on the motherboards of [`BOARDS`], and what they held is put back.
//!
//! Written from the documentation of OpenRGB and msi-rgb (facts only, nothing copied).

use std::io;

use super::Ports;
use super::nuvoton::{close, open};

/// The configuration's device for the lights.
const DEVICE: u8 = 0x12;
/// Its three highest bits let the levels below work; without them, everything is at its brightest.
const LEVELS: u8 = 0xE0;
/// Bit 0: dark. Bits 0 to 3: blinks and pulses, by itself.
const EFFECT: u8 = 0xE4;
const RED: u8 = 0xF0;
const RAINBOW: u8 = 0xFD;
/// Bits 5 to 7: no fade between two pictures. Bits 2 to 4: the other way up, for each colour.
/// Bit 1: the headers have power.
const WIRES: u8 = 0xFF;
const WIRES_ON: u8 = 0b1110_0010;
const UPSIDE_DOWN: u8 = 0b0001_1100;

/// All that is ever written, in the order it is put back: the colours before what shows them.
const REGISTERS: [u8; 16] = [
    0xF0, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA, 0xFB, RAINBOW, EFFECT, WIRES, LEVELS,
];

/// Which of its pins the chip gives to the lights, on [`PINS_DEVICE`]: OpenRGB clears bit 3 and
/// sets bit 4 on all these motherboards. Written only when asked for ([`Light::use_pins`]).
const PINS: u8 = 0x2C;
const PINS_DEVICE: u8 = 0x09;
/// Whether [`DEVICE`] is switched on. Never written.
const ACTIVE: u8 = 0x30;

/// MSI's numbers of the motherboards that are known to work this way…
const BOARDS: [&str; 29] = [
    "7A40", "7A34", "7A39", "7A38", "7B79", "7B73", "7B61", "7B54", "7B49", "7B48", "7B45", "7B44", "7A59", "7A57",
    "7A68", "7B40", "7A94", "7B09", "7B06", "7B08", "7A58", "7A62", "7A69", "7A70", "7A72", "7A78", "7A79", "7A37",
    "7D95",
];
/// …and of those where a level of 0 is the brightest.
const BOARDS_UPSIDE_DOWN: [&str; 21] = [
    "7B89", "7B90", "7B19", "7C02", "7B75", "7B22", "7B23", "7B24", "7B27", "7B30", "7B31", "7B51", "7C04", "7C00",
    "7B98", "7C22", "7C24", "7C01", "7C39", "7B86", "7B87",
];

/// Those of [`BOARDS`] where a real one took the colour and showed nothing, its pins given to the
/// lights or not ([`Light::use_pins`]).
const UNMOVED: [&str; 1] = ["7B45"];

/// Whether this motherboard's lights work this way, from its name as Windows has it:
/// "Z370 GAMING PRO CARBON (MS-7B45)".
pub fn is_known(board: &str) -> bool {
    upside_down(board).is_some()
}

/// Whether its lights are known not to change, although others say they work this way.
pub fn is_unmoved(board: &str) -> bool {
    number(board).is_some_and(|number| UNMOVED.contains(&number))
}

fn number(board: &str) -> Option<&str> {
    board.rsplit_once("(MS-")?.1.strip_suffix(')')
}

fn upside_down(board: &str) -> Option<bool> {
    let number = number(board)?;
    if BOARDS.contains(&number) {
        Some(false)
    } else {
        BOARDS_UPSIDE_DOWN.contains(&number).then_some(true)
    }
}

pub(super) struct Light {
    upside_down: bool,
    /// The colour it was given last, once everything else is set.
    given: Option<[u8; 3]>,
}

/// Only reads.
pub(super) fn find(io: &mut dyn Ports, board: &str) -> io::Result<Option<Light>> {
    let Some(upside_down) = upside_down(board) else {
        return Ok(None);
    };
    let id = configured(io, |io| Ok(u16::from_be_bytes([io.config(0x20)?, io.config(0x21)?])))?;
    // NCT6795D and NCT6797D.
    Ok(matches!(id & 0xFFF0, 0xD350 | 0xD450).then_some(Light {
        upside_down,
        given: None,
    }))
}

/// `with` the configuration open, always closed again.
fn configured<R>(io: &mut dyn Ports, with: impl FnOnce(&mut dyn Ports) -> io::Result<R>) -> io::Result<R> {
    open(io)?;
    let done = with(io);
    close(io)?;
    done
}

impl Light {
    /// Every register it may write, as they are now, then [`ACTIVE`], to be looked at.
    pub fn read(&self, io: &mut dyn Ports) -> io::Result<Vec<(u8, u8)>> {
        configured(io, |io| {
            io.set_config(0x07, DEVICE)?;
            let mut held = (REGISTERS.iter())
                .map(|&register| Ok((register, io.config(register)?)))
                .collect::<io::Result<Vec<_>>>()?;
            let active = io.config(ACTIVE)?;
            io.set_config(0x07, PINS_DEVICE)?;
            held.extend([(PINS, io.config(PINS)?), (ACTIVE, active)]);
            Ok(held)
        })
    }

    pub fn show(&mut self, io: &mut dyn Ports, colour: [u8; 3]) -> io::Result<()> {
        // The levels the chip has.
        let colour = colour.map(|part| ((u16::from(part) * 15 + 127) / 255) as u8);
        if self.given == Some(colour) {
            return Ok(());
        }
        let first = self.given.take().is_none();
        configured(io, |io| {
            io.set_config(0x07, DEVICE)?;
            for (place, level) in (RED..).step_by(4).zip(colour) {
                for register in place..place + 4 {
                    io.set_config(register, level << 4 | level)?;
                }
            }
            if first {
                let levels = io.config(LEVELS)?;
                io.set_config(LEVELS, levels | 0xE0)?;
                io.set_config(RAINBOW, 0)?;
                io.set_config(WIRES, WIRES_ON | if self.upside_down { UPSIDE_DOWN } else { 0 })?;
                io.set_config(EFFECT, 0)?;
            }
            Ok(())
        })?;
        self.given = Some(colour);
        Ok(())
    }

    /// Gives the lights their pins. [`Light::restore`] takes them back.
    pub fn use_pins(&self, io: &mut dyn Ports) -> io::Result<()> {
        configured(io, |io| {
            io.set_config(0x07, PINS_DEVICE)?;
            let held = io.config(PINS)?;
            io.set_config(PINS, held & !0x08 | 0x10)
        })
    }

    pub fn restore(&mut self, io: &mut dyn Ports, before: &[(u8, u8)]) -> io::Result<()> {
        let unknown = || io::Error::new(io::ErrorKind::InvalidInput, "not what the lights held");
        let (lights, others) = before.split_at_checked(REGISTERS.len()).ok_or_else(unknown)?;
        let pins = match others {
            // Kept by a helper that did not write them.
            [] => None,
            [(PINS, pins), (ACTIVE, _)] => Some(*pins),
            _ => return Err(unknown()),
        };
        if !lights.iter().map(|(register, _)| *register).eq(REGISTERS) {
            return Err(unknown());
        }
        self.given = None;
        configured(io, |io| {
            io.set_config(0x07, DEVICE)?;
            (lights.iter()).try_for_each(|&(register, value)| io.set_config(register, value))?;
            io.set_config(0x07, PINS_DEVICE)?;
            match pins {
                Some(pins) if io.config(PINS)? != pins => io.set_config(PINS, pins),
                _ => Ok(()),
            }
        })
    }
}
