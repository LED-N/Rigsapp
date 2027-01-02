//! ITE IT8613 to IT8772: registers behind two ports. A fan's control register holds, in its
//! highest bit, whether the chip's own curve drives it; its speed is in another one.

use std::io;

use super::{Chip, Ports, Turning, base, byte, percent, plausible};

const MONITOR: u8 = 0x04;
/// Which of the first three fans are driven at all.
const MAIN: u16 = 0x13;
const BY_ITSELF: u8 = 0x80;
const CONTROL: [u8; 6] = [0x15, 0x16, 0x17, 0x7F, 0xA7, 0xAF];
const CONTROL_OTHER: [u8; 6] = [0x15, 0x16, 0x17, 0x1E, 0x1F, 0x92];
const SPEED: [u8; 6] = [0x63, 0x6B, 0x73, 0x7B, 0xA3, 0xAB];
const COUNT: [(u8, u8); 6] = [
    (0x0D, 0x18),
    (0x0E, 0x19),
    (0x0F, 0x1A),
    (0x80, 0x81),
    (0x82, 0x83),
    (0x4C, 0x4D),
];
const COUNT_OTHER_SIXTH: (u8, u8) = (0x93, 0x94);

struct Ite {
    name: &'static str,
    fans: u8,
    base: u16,
    control: &'static [u8; 6],
    /// These have pages of registers: the first one is asked for.
    pages: bool,
    /// Its control register wants one exact value for "by hand".
    exact: bool,
    settable: bool,
}

pub(super) fn find(io: &mut dyn Ports, first: bool, _: &str) -> io::Result<Option<Box<dyn Chip>>> {
    for byte in [0x87, 0x01, 0x55, if first { 0x55 } else { 0xAA }] {
        io.knock(byte)?;
    }
    let found = identify(io, first);
    // At the second place, closing would also close the first one's.
    if first {
        io.set_config(0x02, 0x02)?;
    }
    found
}

fn identify(io: &mut dyn Ports, first: bool) -> io::Result<Option<Box<dyn Chip>>> {
    let id = u16::from_be_bytes([io.config(0x20)?, io.config(0x21)?]);
    let (name, fans) = match id {
        0x8613 => ("IT8613E", 4),
        0x8620 => ("IT8620E", 5),
        0x8625 => ("IT8625E", 6),
        0x8628 => ("IT8628E", 6),
        0x8655 => ("IT8655E", 3),
        0x8665 => ("IT8665E", 6),
        0x8686 => ("IT8686E", 5),
        0x8688 => ("IT8688E", 5),
        0x8689 => ("IT8689E", 6),
        0x8696 => ("IT8696E", 6),
        0x8721 => ("IT8721F", 3),
        0x8728 => ("IT8728F", 3),
        0x8772 => ("IT8772E", 3),
        0x8733 => ("IT8792E", 3),
        0x8695 => ("IT87952E", 3),
        _ => return Ok(None),
    };
    io.find_ranges()?;
    let base = base(io, MONITOR)?;
    if !plausible(base) {
        return Ok(None);
    }
    let chip = Ite {
        name,
        fans,
        base,
        control: if matches!(id, 0x8625 | 0x8665) {
            &CONTROL_OTHER
        } else {
            &CONTROL
        },
        pages: matches!(id, 0x8655 | 0x8665),
        exact: id == 0x8689,
        // The second chip of Gigabyte's boards is driven by a third one: only shown.
        settable: first && !matches!(id, 0x8733 | 0x8695),
    };
    chip.first_page(io)?;
    let vendor = chip.get(io, 0x58)?;
    let runs = chip.pages || chip.get(io, 0x00)? & 0x10 != 0;
    Ok((matches!(vendor, 0x90 | 0x7F) && runs).then(|| Box::new(chip) as Box<dyn Chip>))
}

impl Ite {
    fn put(&self, io: &mut dyn Ports, register: u16, value: u8) -> io::Result<()> {
        io.write(self.base + 5, register as u8)?;
        io.write(self.base + 6, value)
    }

    fn first_page(&self, io: &mut dyn Ports) -> io::Result<()> {
        if self.pages {
            let page = self.get(io, 0x06)?;
            if page & 0x60 != 0 {
                self.put(io, 0x06, page & !0x60)?;
            }
        }
        Ok(())
    }

    fn main_bit(&self, io: &mut dyn Ports, fan: u8, on: bool) -> io::Result<()> {
        let main = self.get(io, MAIN)?;
        let wanted = if on { main | 1 << fan } else { main & !(1 << fan) };
        if main != wanted {
            self.put(io, MAIN, wanted)?;
        }
        Ok(())
    }
}

impl Chip for Ite {
    fn name(&self) -> &'static str {
        self.name
    }

    fn fans(&self) -> u8 {
        self.fans
    }

    fn settable(&self) -> bool {
        self.settable
    }

    fn board_temperature(&self, maker: &str) -> Option<u16> {
        // Each maker wires them its own way: known on Gigabyte's, on the chip that has the fans.
        (self.settable && maker.to_lowercase().starts_with("gigabyte")).then_some(0x29)
    }

    fn turning(&self, io: &mut dyn Ports, fan: u8) -> io::Result<Turning> {
        self.first_page(io)?;
        let fan = usize::from(fan);
        let other = self.control[5] == CONTROL_OTHER[5] && fan == 5;
        let (low, high) = if other { COUNT_OTHER_SIXTH } else { COUNT[fan] };
        let count = u32::from(self.get(io, u16::from(high))?) << 8 | u32::from(self.get(io, u16::from(low))?);
        let rpm = match count {
            ..=0x3F => None,
            0xFFFF => Some(0),
            _ => Some((675_000 / count) as u16),
        };
        Ok(Turning {
            rpm,
            speed: Some(percent(self.get(io, u16::from(SPEED[fan]))?)),
        })
    }

    fn registers(&self, fan: u8) -> Vec<u16> {
        let own = [self.control[usize::from(fan)], SPEED[usize::from(fan)]].map(u16::from);
        let mut registers = own.to_vec();
        if fan < 3 {
            registers.push(MAIN);
        }
        registers
    }

    fn get(&self, io: &mut dyn Ports, register: u16) -> io::Result<u8> {
        io.write(self.base + 5, register as u8)?;
        io.read(self.base + 6)
    }

    fn set(&self, io: &mut dyn Ports, fan: u8, speed: u8, before: &[(u16, u8)]) -> io::Result<()> {
        self.first_page(io)?;
        if fan < 3 {
            self.main_bit(io, fan, true)?;
        }
        let by_hand = if self.exact { 0x7F } else { before[0].1 & !BY_ITSELF };
        self.put(io, before[0].0, by_hand)?;
        self.put(io, before[1].0, byte(speed))
    }

    fn restore(&self, io: &mut dyn Ports, fan: u8, before: &[(u16, u8)]) -> io::Result<()> {
        self.first_page(io)?;
        self.put(io, before[0].0, before[0].1)?;
        if let Some((_, main)) = before.get(2) {
            self.main_bit(io, fan, main >> fan & 1 == 1)?;
        }
        self.put(io, before[1].0, before[1].1)
    }
}
