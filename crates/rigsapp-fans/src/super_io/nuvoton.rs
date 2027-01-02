//! Nuvoton NCT6779 to NCT6799: banks of registers behind two ports, a mode and a speed per fan.
//! Mode 0 is "by hand"; the others are the motherboard's curves.

use std::io;

use super::{Chip, Ports, Turning, base, byte, nuvoton_ec, percent, plausible};

/// The configuration's device for the fans and temperatures.
const MONITOR: u8 = 0x0B;
const BANK: u8 = 0x4E;
const MODE: [u16; 7] = [0x102, 0x202, 0x302, 0x802, 0x902, 0xA02, 0xB02];
const SPEED: [u16; 7] = [0x109, 0x209, 0x309, 0x809, 0x909, 0xA09, 0xB09];
/// How fast it is really asked to turn, whoever asks.
const OUTPUT: [u16; 7] = [0x001, 0x003, 0x011, 0x013, 0x015, 0x017, 0x029];
const OUTPUT_LATER: [u16; 7] = [0x001, 0x003, 0x011, 0x013, 0x015, 0xA09, 0xB09];
const RPM: [u16; 7] = [0x4C0, 0x4C2, 0x4C4, 0x4C6, 0x4C8, 0x4CA, 0x4CE];

struct Nuvoton {
    name: &'static str,
    fans: u8,
    output: &'static [u16; 7],
    base: u16,
    /// Since the NCT6791, the ports must be unlocked again after sleep.
    locks: bool,
}

pub(super) fn find(io: &mut dyn Ports, _: bool, board: &str) -> io::Result<Option<Box<dyn Chip>>> {
    open(io)?;
    let found = identify(io, board);
    close(io)?;
    found
}

pub(super) fn open(io: &mut dyn Ports) -> io::Result<()> {
    io.knock(0x87)?;
    io.knock(0x87)
}

pub(super) fn close(io: &mut dyn Ports) -> io::Result<()> {
    io.knock(0xAA)
}

fn identify(io: &mut dyn Ports, board: &str) -> io::Result<Option<Box<dyn Chip>>> {
    let id = u16::from_be_bytes([io.config(0x20)?, io.config(0x21)?]);
    if let Some(name) = nuvoton_ec::name(id, board) {
        io.find_ranges()?;
        let base = base(io, MONITOR)?;
        return Ok(plausible(base).then(|| nuvoton_ec::chip(name, base)));
    }
    let (name, fans, later) = match id & 0xFFF8 {
        0xC560 => ("NCT6779D", 5, false),
        0xC800 => ("NCT6791D", 6, false),
        0xC910 => ("NCT6792D", 6, false),
        0xD120 => ("NCT6793D", 6, false),
        0xD350 => ("NCT6795D", 6, false),
        0xD420 => ("NCT6796D", 6, false),
        0xD450 => ("NCT6797D", 7, true),
        0xD428 => ("NCT6798D", 7, true),
        0xD800 => ("NCT6799D", 7, true),
        _ => return Ok(None),
    };
    io.find_ranges()?;
    let base = base(io, MONITOR)?;
    if !plausible(base) {
        return Ok(None);
    }
    let chip = Nuvoton {
        name,
        fans,
        output: if later { &OUTPUT_LATER } else { &OUTPUT },
        base,
        locks: id & 0xFFF8 != 0xC560,
    };
    if chip.locks {
        unlock(io)?;
    }
    // Nuvoton's own signature, in two halves.
    let vendor = [chip.get(io, 0x804F)?, chip.get(io, 0x004F)?];
    Ok((vendor == [0x5C, 0xA3]).then(|| Box::new(chip) as Box<dyn Chip>))
}

/// With the configuration open.
fn unlock(io: &mut dyn Ports) -> io::Result<()> {
    let options = io.config(0x28)?;
    if options & 0x10 != 0 {
        io.set_config(0x28, options & !0x10)?;
    }
    Ok(())
}

impl Nuvoton {
    fn point(&self, io: &mut dyn Ports, register: u16) -> io::Result<()> {
        let [bank, index] = register.to_be_bytes();
        io.write(self.base + 5, BANK)?;
        io.write(self.base + 6, bank)?;
        io.write(self.base + 5, index)
    }

    fn put(&self, io: &mut dyn Ports, register: u16, value: u8) -> io::Result<()> {
        self.point(io, register)?;
        io.write(self.base + 6, value)
    }
}

impl Chip for Nuvoton {
    fn name(&self) -> &'static str {
        self.name
    }

    fn fans(&self) -> u8 {
        self.fans
    }

    fn turning(&self, io: &mut dyn Ports, fan: u8) -> io::Result<Turning> {
        let fan = usize::from(fan);
        let rpm = u16::from_be_bytes([self.get(io, RPM[fan])?, self.get(io, RPM[fan] + 1)?]);
        Ok(Turning {
            rpm: (rpm < 16_000).then_some(rpm),
            speed: Some(percent(self.get(io, self.output[fan])?)),
        })
    }

    fn board_temperature(&self, _: &str) -> Option<u16> {
        // "SYSTIN", whatever the fans follow.
        Some(0x490)
    }

    fn registers(&self, fan: u8) -> Vec<u16> {
        vec![MODE[usize::from(fan)], SPEED[usize::from(fan)]]
    }

    fn get(&self, io: &mut dyn Ports, register: u16) -> io::Result<u8> {
        self.point(io, register)?;
        io.read(self.base + 6)
    }

    fn set(&self, io: &mut dyn Ports, fan: u8, speed: u8, _: &[(u16, u8)]) -> io::Result<()> {
        let fan = usize::from(fan);
        self.put(io, MODE[fan], 0)?;
        self.put(io, SPEED[fan], byte(speed))
    }

    fn restore(&self, io: &mut dyn Ports, _: u8, before: &[(u16, u8)]) -> io::Result<()> {
        for &(register, value) in before {
            self.put(io, register, value)?;
        }
        Ok(())
    }

    fn wake(&self, io: &mut dyn Ports) -> io::Result<()> {
        if self.locks {
            open(io)?;
            let unlocked = unlock(io);
            close(io)?;
            unlocked?;
        }
        Ok(())
    }
}
