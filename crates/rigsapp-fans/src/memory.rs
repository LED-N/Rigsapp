//! The memory's own thermometers, on the motherboard's small bus. Only reads: the modules'
//! settings are beside them, and nothing here can write.
//!
//! DDR4 modules that have one answer at 0x18 to 0x1F (JEDEC's TSE2004); every DDR5 module has
//! one in its hub, at 0x50 to 0x57 (SPD5118).

use std::io;

pub trait Bus {
    /// The byte, or the two bytes (the first one is the low one), a chip has in a register.
    fn byte(&mut self, address: u8, register: u8) -> io::Result<u8>;
    fn word(&mut self, address: u8, register: u8) -> io::Result<u16>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chip {
    Ddr4(u8),
    Ddr5(u8),
}

pub struct Memory<B> {
    bus: B,
    chips: Vec<Chip>,
}

impl<B: Bus> Memory<B> {
    /// `None`: no module has a thermometer.
    pub fn find(mut bus: B) -> Option<Self> {
        let mut chips = Vec::new();
        for slot in 0..8 {
            let hub = 0x50 + slot;
            // What it is, as the chip says: a hub with a thermometer.
            if matches!(bus.byte(hub, 0x00), Ok(0x51)) && matches!(bus.byte(hub, 0x01), Ok(0x18)) {
                chips.push(Chip::Ddr5(hub));
            }
            let alone = 0x18 + slot;
            let maker = bus.word(alone, 0x06);
            if maker.is_ok_and(|maker| maker != 0 && maker != 0xFFFF) {
                chips.push(Chip::Ddr4(alone));
            }
        }
        let mut memory = Self { bus, chips };
        memory.chips = std::mem::take(&mut memory.chips)
            .into_iter()
            .filter(|chip| memory.read(*chip).is_some())
            .collect();
        (!memory.chips.is_empty()).then_some(memory)
    }

    /// The hottest module.
    pub fn temperature(&mut self) -> Option<f32> {
        let chips = self.chips.clone();
        chips.into_iter().filter_map(|chip| self.read(chip)).reduce(f32::max)
    }

    fn read(&mut self, chip: Chip) -> Option<f32> {
        let sixteenths = match chip {
            // The high byte comes first; three alarms, a sign, then sixteenths of a degree.
            Chip::Ddr4(address) => signed(self.bus.word(address, 0x05).ok()?.swap_bytes()),
            Chip::Ddr5(address) => signed(self.bus.word(address, 0x31).ok()?),
        };
        let celsius = f32::from(sixteenths) / 16.0;
        (1.0..=110.0).contains(&celsius).then_some(celsius)
    }
}

/// The thirteen low bits, the highest of which is the sign.
fn signed(word: u16) -> i16 {
    (word << 3) as i16 >> 3
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    struct Simulated(BTreeMap<(u8, u8), u16>);

    impl Bus for Simulated {
        fn byte(&mut self, address: u8, register: u8) -> io::Result<u8> {
            self.word(address, register).map(|word| word as u8)
        }

        fn word(&mut self, address: u8, register: u8) -> io::Result<u16> {
            (self.0.get(&(address, register)).copied()).ok_or_else(|| io::ErrorKind::NotFound.into())
        }
    }

    fn memory(registers: &[((u8, u8), u16)]) -> Option<Memory<Simulated>> {
        Memory::find(Simulated(registers.iter().copied().collect()))
    }

    #[test]
    fn the_hottest_module_is_told() {
        // 41.5 °C and 38 °C, an alarm raised; then a settings chip, which is no thermometer.
        let mut ddr4 = memory(&[
            ((0x18, 0x06), 0x1B00),
            ((0x18, 0x05), 0xC298u16.swap_bytes()),
            ((0x1A, 0x06), 0x1B00),
            ((0x1A, 0x05), 0xC260u16.swap_bytes()),
            ((0x50, 0x00), 0x23),
            ((0x50, 0x01), 0x12),
        ])
        .unwrap();
        assert_eq!(ddr4.temperature(), Some(41.5));
        assert_eq!(ddr4.chips, [Chip::Ddr4(0x18), Chip::Ddr4(0x1A)]);
        let mut ddr5 = memory(&[((0x51, 0x00), 0x51), ((0x51, 0x01), 0x18), ((0x51, 0x31), 0x02AC)]).unwrap();
        assert_eq!(ddr5.temperature(), Some(42.75));
    }

    #[test]
    fn a_module_without_a_thermometer_says_nothing() {
        assert!(memory(&[]).is_none());
        assert!(memory(&[((0x50, 0x00), 0x23), ((0x50, 0x01), 0x12)]).is_none());
        // Nothing is that cold: the chip is not what it seems.
        assert!(memory(&[((0x18, 0x06), 0x1B00), ((0x18, 0x05), 0x00C0)]).is_none());
        assert_eq!(signed(0x1FF0), -16);
    }
}
