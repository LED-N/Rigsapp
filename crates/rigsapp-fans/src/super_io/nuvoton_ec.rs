//! Nuvoton NCT6683, NCT6686 and NCT6687: a small computer of its own drives the fans. It is
//! told that its settings change, given a fan's speed and its "by hand" bit, then told that it
//! is done.

use std::io;

use super::{Chip, Ports, Turning, byte, percent};

const MODES: u16 = 0xA00;
const PHASE: u16 = 0xA01;
const CHANGING: u8 = 0x80;
const DONE: u8 = 0x40;
const SPEED: u16 = 0xA28;
const OUTPUT: u16 = 0x160;
const RPM: u16 = 0x140;

struct Embedded {
    name: &'static str,
    base: u16,
}

/// MSI's boards since 2024 share a number with the older ones and are set another way.
const OTHERS: [&str; 6] = ["B840", "B850", "B860", "X870", "Z890", "H810"];

pub(super) fn name(id: u16, board: &str) -> Option<&'static str> {
    let board = board.to_uppercase();
    match id & 0xFFF0 {
        0xC730 => Some("NCT6683D"),
        0xD440 => Some("NCT6686D"),
        0xD590 if !OTHERS.iter().any(|other| board.contains(other)) => Some("NCT6687D"),
        _ => None,
    }
}

pub(super) fn chip(name: &'static str, base: u16) -> Box<dyn Chip> {
    Box::new(Embedded { name, base })
}

impl Embedded {
    fn point(&self, io: &mut dyn Ports, register: u16) -> io::Result<()> {
        let [page, index] = register.to_be_bytes();
        io.write(self.base + 4, 0xFF)?;
        io.write(self.base + 4, page)?;
        io.write(self.base + 5, index)
    }

    fn put(&self, io: &mut dyn Ports, register: u16, value: u8) -> io::Result<()> {
        self.point(io, register)?;
        io.write(self.base + 6, value)
    }

    fn change(&self, io: &mut dyn Ports, fan: u8, by_hand: bool, speed: u8) -> io::Result<()> {
        let bit = 1 << fan;
        let modes = self.get(io, MODES)?;
        self.put(io, PHASE, CHANGING)?;
        io.pause();
        self.put(io, MODES, if by_hand { modes | bit } else { modes & !bit })?;
        self.put(io, SPEED + u16::from(fan), speed)?;
        self.put(io, PHASE, DONE)?;
        io.pause();
        Ok(())
    }
}

impl Chip for Embedded {
    fn name(&self) -> &'static str {
        self.name
    }

    fn fans(&self) -> u8 {
        8
    }

    fn turning(&self, io: &mut dyn Ports, fan: u8) -> io::Result<Turning> {
        let at = RPM + 2 * u16::from(fan);
        let rpm = u16::from_be_bytes([self.get(io, at)?, self.get(io, at + 1)?]);
        Ok(Turning {
            rpm: (rpm < 16_000).then_some(rpm),
            speed: Some(percent(self.get(io, OUTPUT + u16::from(fan))?)),
        })
    }

    fn board_temperature(&self, _: &str) -> Option<u16> {
        // On the other two, which one is the motherboard's changes with the maker.
        (self.name == "NCT6687D").then_some(0x102)
    }

    fn registers(&self, fan: u8) -> Vec<u16> {
        vec![MODES, SPEED + u16::from(fan)]
    }

    fn get(&self, io: &mut dyn Ports, register: u16) -> io::Result<u8> {
        self.point(io, register)?;
        io.read(self.base + 6)
    }

    fn set(&self, io: &mut dyn Ports, fan: u8, speed: u8, _: &[(u16, u8)]) -> io::Result<()> {
        self.change(io, fan, true, byte(speed))
    }

    fn restore(&self, io: &mut dyn Ports, fan: u8, before: &[(u16, u8)]) -> io::Result<()> {
        // Only this fan's own bit: another one may still be driven.
        let by_hand = before[0].1 >> fan & 1 == 1;
        self.change(io, fan, by_hand, before[1].1)
    }
}
