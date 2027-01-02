//! Simulated motherboards: ports in front of a chip's registers.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::*;

/// What is at one place: its number, its base and how its registers are reached.
struct Place {
    id: u16,
    base: u16,
    kind: Way,
    registers: BTreeMap<u16, u8>,
    locked: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Way {
    Banked,
    Paged,
    Flat,
}

/// One of the two places.
#[derive(Default)]
struct Socket {
    second: bool,
    chip: Option<Place>,
    knocked: Vec<u8>,
    open: bool,
    device: u8,
    bank: u8,
    index: u8,
    ranges: Vec<u16>,
    /// The configuration of the lights' device.
    light: BTreeMap<u8, u8>,
    writes: Vec<(u16, u8)>,
}

#[derive(Clone, Default)]
struct Pc([Rc<RefCell<Socket>>; 2]);

impl Pc {
    fn with(place: usize, id: u16, kind: Way, registers: &[(u16, u8)]) -> Self {
        let pc = Self::default();
        pc.0[1].borrow_mut().second = true;
        pc.0[place].borrow_mut().chip = Some(Place {
            id,
            base: 0x290,
            kind,
            registers: registers.iter().copied().collect(),
            locked: kind == Way::Banked && id != 0xC562,
        });
        pc
    }

    fn find(&self, board: &str) -> Board<Rc<RefCell<Socket>>> {
        Board::find(self.0.clone(), board).unwrap()
    }

    fn registers(&self) -> BTreeMap<u16, u8> {
        let all = self
            .0
            .iter()
            .filter_map(|socket| Some(socket.borrow().chip.as_ref()?.registers.clone()));
        all.reduce(|a, _| a).unwrap()
    }

    fn untouched(&self) -> bool {
        self.0.iter().all(|socket| socket.borrow().writes.is_empty())
    }
}

impl Socket {
    fn at(&self) -> u16 {
        u16::from_be_bytes([self.bank, self.index])
    }
}

impl Ports for Rc<RefCell<Socket>> {
    fn knock(&mut self, byte: u8) -> io::Result<()> {
        self.borrow_mut().knock(byte)
    }

    fn config(&mut self, register: u8) -> io::Result<u8> {
        self.borrow_mut().config(register)
    }

    fn set_config(&mut self, register: u8, value: u8) -> io::Result<()> {
        self.borrow_mut().set_config(register, value)
    }

    fn find_ranges(&mut self) -> io::Result<()> {
        self.borrow_mut().find_ranges()
    }

    fn read(&mut self, port: u16) -> io::Result<u8> {
        self.borrow_mut().read(port)
    }

    fn write(&mut self, port: u16, value: u8) -> io::Result<()> {
        self.borrow_mut().write(port, value)
    }

    fn pause(&mut self) {}
}

impl Socket {
    fn knock(&mut self, byte: u8) -> io::Result<()> {
        if byte == 0xAA && self.open {
            self.open = false;
            self.knocked.clear();
            return Ok(());
        }
        self.knocked.push(byte);
        let ite = self.chip.as_ref().is_some_and(|place| place.kind == Way::Flat);
        let word: &[u8] = match (ite, self.second) {
            (false, _) => &[0x87, 0x87],
            (true, false) => &[0x87, 0x01, 0x55, 0x55],
            (true, _) => &[0x87, 0x01, 0x55, 0xAA],
        };
        self.open |= self.knocked.ends_with(word);
        Ok(())
    }

    fn config(&mut self, register: u8) -> io::Result<u8> {
        let Some(place) = self.chip.as_ref().filter(|_| self.open) else {
            return Ok(0xFF);
        };
        let monitor = if place.kind == Way::Flat { 0x04 } else { 0x0B };
        Ok(match register {
            0x20 => place.id.to_be_bytes()[0],
            0x21 => place.id.to_be_bytes()[1],
            0x28 => u8::from(place.locked) << 4,
            // Everywhere the same one.
            0x2C => self.light.get(&register).copied().unwrap_or(0x0D),
            0xE0.. if self.device == 0x12 => self.light.get(&register).copied().unwrap_or(0x5A),
            0x60 if self.device == monitor => place.base.to_be_bytes()[0],
            0x61 if self.device == monitor => place.base.to_be_bytes()[1],
            _ => 0,
        })
    }

    fn set_config(&mut self, register: u8, value: u8) -> io::Result<()> {
        if self.open {
            match register {
                0x02 => self.open = false,
                0x07 => self.device = value,
                0x28 => self.chip.as_mut().unwrap().locked = value & 0x10 != 0,
                0x2C | 0xE0.. if register == 0x2C || self.device == 0x12 => {
                    self.light.insert(register, value);
                }
                other => panic!("configuration {other:02X}"),
            }
        }
        Ok(())
    }

    fn find_ranges(&mut self) -> io::Result<()> {
        assert!(self.open);
        self.ranges = self.chip.iter().map(|place| place.base).collect();
        Ok(())
    }

    fn read(&mut self, port: u16) -> io::Result<u8> {
        let at = self.at();
        let Some(place) = &self.chip else { return Ok(0xFF) };
        assert_eq!((port, self.ranges.contains(&place.base)), (place.base + 6, true));
        if place.locked {
            return Ok(0xFF);
        }
        let register = if place.kind == Way::Flat { at & 0xFF } else { at };
        Ok(place.registers.get(&register).copied().unwrap_or(0))
    }

    fn write(&mut self, port: u16, value: u8) -> io::Result<()> {
        let at = self.at();
        let Some(place) = &mut self.chip else { return Ok(()) };
        match (port - place.base, place.kind) {
            (4, Way::Paged) => self.bank = value,
            (5, _) => self.index = value,
            (6, Way::Banked) if self.index == 0x4E => self.bank = value,
            (6, kind) => {
                let register = if kind == Way::Flat { at & 0xFF } else { at };
                place.registers.insert(register, value);
                self.writes.push((register, value));
            }
            other => panic!("port {}", other.0),
        }
        Ok(())
    }
}

fn round(pc: &Pc, board: &str, fan: u8, set: &[(u16, u8)], turning: Turning) {
    let mut found = pc.find(board);
    assert!(!found.is_empty());
    assert!(pc.untouched(), "looking changes nothing");
    assert_eq!(found.turning(0, fan).unwrap(), turning);
    let before = found.save(0, fan).unwrap();
    let all = pc.registers();
    found.set(0, 60, &before).unwrap();
    for (register, value) in set {
        assert_eq!(pc.registers()[register], *value, "{register:X}");
    }
    found.restore(&before).unwrap();
    assert_eq!(pc.registers(), all);
    let foreign = Saved {
        registers: vec![(0x4E, 0), (0x109, 0)],
        ..before
    };
    assert!(found.restore(&foreign).is_err(), "never another register");
}

#[test]
fn a_nuvoton_fan_is_set_and_given_back() {
    let registers = [
        (0x804F, 0x5C),
        (0x004F, 0xA3),
        (0x202, 0x40),
        (0x209, 0x7F),
        (0x003, 128),
        (0x4C2, 0x04),
        (0x4C3, 0xB0),
    ];
    let turning = Turning {
        rpm: Some(1200),
        speed: Some(50),
    };
    round(
        &Pc::with(0, 0xD42B, Way::Banked, &registers),
        "",
        1,
        &[(0x202, 0), (0x209, 153)],
        turning,
    );
}

#[test]
fn an_msi_fan_is_set_in_one_phase() {
    let registers = [
        (0xA00, 0b100),
        (0xA2A, 90),
        (0xA2B, 70),
        (0x163, 77),
        (0x146, 0x03),
        (0x147, 0x20),
        (0xA01, 0x40),
    ];
    let turning = Turning {
        rpm: Some(800),
        speed: Some(30),
    };
    let pc = || Pc::with(1, 0xD592, Way::Paged, &registers);
    round(
        &pc(),
        "MAG B550 TOMAHAWK (MS-7C91)",
        3,
        &[(0xA00, 0b1100), (0xA2B, 153)],
        turning,
    );
    assert!(pc().find("MAG X870 TOMAHAWK WIFI").is_empty());
}

#[test]
fn an_ite_fan_is_set_and_given_back() {
    let registers = [
        (0x58, 0x90),
        (0x00, 0x11),
        (0x13, 0x70),
        (0x16, 0x82),
        (0x6B, 100),
        (0x0E, 0x44),
        (0x19, 0x02),
    ];
    let turning = Turning {
        rpm: Some(1163),
        speed: Some(39),
    };
    let set = [(0x16, 0x02), (0x6B, 153), (0x13, 0x72)];
    round(&Pc::with(0, 0x8628, Way::Flat, &registers), "", 1, &set, turning);
    let exact = [(0x16, 0x7F), (0x6B, 153)];
    round(&Pc::with(0, 0x8689, Way::Flat, &registers), "", 1, &exact, turning);
}

#[test]
fn the_motherboard_says_how_warm_it_is() {
    let warm = |id, kind, registers: &[(u16, u8)], maker: &str| {
        let pc = Pc::with(0, id, kind, registers);
        let celsius = pc.find("").temperature(maker);
        assert!(pc.untouched(), "looking changes nothing");
        celsius
    };
    let nuvoton = |value| [(0x804F, 0x5C), (0x004F, 0xA3), (0x490, value)];
    assert_eq!(warm(0xD42B, Way::Banked, &nuvoton(38), ""), Some(38.0));
    assert_eq!(
        warm(0xD42B, Way::Banked, &nuvoton(0x80), ""),
        None,
        "nothing plugged in"
    );
    assert_eq!(warm(0xD592, Way::Paged, &[(0x102, 41)], ""), Some(41.0));
    assert_eq!(warm(0xC732, Way::Paged, &[(0x102, 41)], ""), None);
    let ite = [(0x58, 0x90), (0x00, 0x11), (0x29, 36)];
    assert_eq!(
        warm(0x8689, Way::Flat, &ite, "Gigabyte Technology Co., Ltd."),
        Some(36.0)
    );
    assert_eq!(warm(0x8689, Way::Flat, &ite, "ASRock"), None);
}

#[test]
fn an_unknown_chip_is_left_alone() {
    for (id, kind) in [(0x1234, Way::Banked), (0x8705, Way::Flat)] {
        let pc = Pc::with(0, id, kind, &[]);
        assert!(pc.find("").is_empty() && pc.untouched());
    }
    let mut board = Pc::with(1, 0x8733, Way::Flat, &[(0x58, 0x90), (0x00, 0x10)]).find("");
    assert!(!board.settable(0));
    let before = board.save(0, 0).unwrap();
    assert!(board.set(0, 60, &before).is_err());
}

#[test]
fn the_lights_of_an_msi_board_take_a_colour_and_come_back() {
    let monitor = [(0x804F, 0x5C), (0x004F, 0xA3)];
    let lit = |id, name: &str| {
        let pc = Pc::with(1, id, Way::Banked, &monitor);
        let board = pc.find(name);
        assert!(pc.0[1].borrow().light.is_empty(), "looking changes nothing");
        (pc, board)
    };
    let (pc, mut board) = lit(0xD352, "B350 TOMAHAWK (MS-7A34)");
    let before = board.read_light().unwrap();
    board.show([255, 128, 0]).unwrap();
    let register = |register| pc.0[1].borrow().light[&register];
    assert_eq!(
        [0xF0, 0xF3, 0xF4, 0xF7, 0xF8, 0xFB].map(register),
        [0xFF, 0xFF, 0x88, 0x88, 0, 0]
    );
    // What was there in the low bits of the levels stays.
    assert_eq!([0xE0, 0xE4, 0xFD, 0xFF].map(register), [0xFA, 0, 0, 0xE2]);
    pc.0[1].borrow_mut().light.insert(0xFF, 0x11);
    board.show([255, 129, 0]).unwrap();
    board.show([0, 0, 0]).unwrap();
    assert_eq!(
        [0xF0, 0xFF].map(register),
        [0, 0x11],
        "only the colour changes afterwards"
    );
    assert!(!pc.0[1].borrow().open);
    board.restore_light(&before).unwrap();
    let own = || {
        pc.0[1]
            .borrow()
            .light
            .iter()
            .all(|(&at, &value)| at == 0x2C || value == 0x5A)
    };
    assert!(
        own() && !pc.0[1].borrow().light.contains_key(&0x2C),
        "the pins only when asked"
    );
    board.show([1, 2, 3]).unwrap();
    board.use_light_pins().unwrap();
    assert_eq!(register(0x2C), 0x15);
    board.restore_light(&before).unwrap();
    assert!(own() && register(0x2C) == 0x0D);
    assert!(board.restore_light(&before[1..]).is_err(), "never another register");
    let mut other = before.clone();
    other[16].0 = 0x2D;
    assert!(board.restore_light(&other).is_err());
    board.restore_light(&before[..16]).unwrap();
    board.show([0, 0, 0]).unwrap();
    assert_eq!(register(0xFF), 0xE2, "all of it again once given back");

    let (upside_down, mut board) = lit(0xD450, "B450 TOMAHAWK (MS-7C02)");
    board.show([1, 2, 3]).unwrap();
    assert_eq!(upside_down.0[1].borrow().light[&0xFF], 0xFE);

    for (id, name) in [
        (0xD352, "Z370-A PRO (MS-7B47)"),
        (0xD352, "7A34"),
        // Its lights have a chip of their own.
        (0xD352, "Z370 GAMING PRO CARBON (MS-7B45)"),
        (0xD42B, "B350 TOMAHAWK (MS-7A34)"),
    ] {
        let (_, mut board) = lit(id, name);
        assert!(!board.has_light() && board.show([9, 9, 9]).is_err(), "{name}");
    }
}
