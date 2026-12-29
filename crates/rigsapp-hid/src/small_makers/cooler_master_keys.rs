//! Cooler Master's CK721, CK721 LINE, MK721 and CK351, by their cable or their receiver: they
//! tell their lights. Four profiles, each with an effect in use and what every effect looks like;
//! only the lights of the profile in use are read and written.

use std::thread::sleep;
use std::time::Duration;

use super::cooler_master::COOLER_MASTER;
use super::field::Field;
use super::lamps::EFFECTS;
use super::{Layout, Link, SmallMouse, silence, unknown_place};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

const WRITE: u8 = 1;
const READ: u8 = 2;
const PROFILES: u8 = 4;
const TIMEOUT: Duration = Duration::from_millis(300);

struct Model {
    name: &'static str,
    /// By its cable, then by its receiver.
    products: &'static [u16],
    is_small: bool,
}

const MODELS: [Model; 4] = [
    Model {
        name: "CK721",
        products: &[0x016D, 0x0183],
        is_small: false,
    },
    Model {
        name: "CK721 LINE",
        products: &[0x01EE, 0x01F2],
        is_small: false,
    },
    Model {
        name: "MK721",
        products: &[0x016F, 0x01C3],
        is_small: false,
    },
    Model {
        name: "CK351",
        products: &[0x014F],
        is_small: true,
    },
];

fn model(product: u16) -> Option<(&'static Model, bool)> {
    MODELS.iter().find_map(|model| {
        let at = model.products.iter().position(|&known| known == product)?;
        Some((model, at == 1))
    })
}

pub fn is_known(vendor: u16, product: u16, usage: (u16, u16), interface: i32) -> bool {
    let Some((_, is_far)) = model(product) else {
        return false;
    };
    let its = if is_far { (0xFF0A, 1) } else { (0xFF00, 2) };
    vendor == COOLER_MASTER && usage == its && interface == 3
}

const C: u8 = 1;
const SECOND: u8 = 2;
const S: u8 = 4;
/// Four ways, or two for what turns.
const WAYS: u8 = 8;
const TURNS: u8 = 16;

/// An effect as the page names it ([`EFFECTS`]), its number in most of them, in the CK351, and
/// what it takes.
struct Effect {
    shown: u8,
    raw: [Option<u8>; 2],
    takes: u8,
}

const fn effect(shown: u8, raw: u8, small: Option<u8>, takes: u8) -> Effect {
    Effect {
        shown,
        raw: [Some(raw), small],
        takes,
    }
}

/// One colour for each key, set in the maker's program: it stays there, and can be chosen.
const KEY_BY_KEY: u8 = 50;
const EFFECT_LIST: [Effect; 17] = [
    effect(1, 0, Some(0), C),
    effect(4, 1, Some(7), S | WAYS),
    effect(14, 2, Some(1), C | SECOND | S),
    effect(5, 3, Some(2), C | SECOND | S),
    effect(KEY_BY_KEY, 4, Some(6), 0),
    effect(9, 5, Some(3), C | SECOND | S),
    effect(15, 6, Some(0x0E), C | SECOND | S),
    effect(3, 7, Some(9), S),
    effect(2, 8, Some(4), C | S),
    effect(6, 9, Some(5), C | SECOND | S),
    effect(19, 0x0A, Some(8), C | SECOND | S),
    effect(16, 0x0B, Some(0x0D), C | SECOND | S),
    effect(17, 0x0C, Some(0x0B), C | SECOND | S),
    effect(46, 0x0D, Some(0x0A), S | TURNS),
    effect(21, 0x0E, None, S | TURNS),
    effect(18, 0x0F, Some(0x0C), C | SECOND | S),
    effect(0, 0x13, Some(0x0F), 0),
];

/// The effect in use, then how it looks: brightness, brightness behind, speed and direction, two
/// colours, and a number that stays as it is.
const LEN: usize = 10;
const WHOLE: (u32, usize) = (0, LEN);
const BRIGHTNESS: usize = 1;
const WAY: usize = 3;
const COLOUR: usize = 4;
const COLOUR_2: usize = 7;

struct Keys<T> {
    transport: T,
    is_small: bool,
    is_far: bool,
}

impl<T: Transport> Keys<T> {
    /// Sends a command to one place of the keyboard, in as many reports as it takes.
    fn send(&mut self, command: u8, address: u16, len: usize, data: &[u8]) -> Result<(), Error> {
        let (report, most, pause) = if self.is_far { (33, 20, 20) } else { (65, 62, 3) };
        let [low, high] = address.to_le_bytes();
        let mut whole = vec![low, high, len as u8, 0];
        whole.extend(data);
        let count = whole.len().div_ceil(most) as u8;
        for (index, part) in (0u8..).zip(whole.chunks(most)) {
            let mut packet = vec![0; report];
            packet[1] = command;
            packet[2] = if index == 0 { 0x80 | count } else { index };
            packet[3..3 + part.len()].copy_from_slice(part);
            self.transport.write(&packet)?;
            sleep(Duration::from_millis(pause));
        }
        Ok(())
    }

    fn ask(&mut self, address: u16, len: usize) -> Result<Vec<u8>, Error> {
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.send(READ, address, len, &[])?;
        while let Some(answer) = self.transport.read(TIMEOUT)? {
            let is_right = answer.len() >= 6 + len && answer[0] == READ && answer[2..4] == address.to_le_bytes();
            if is_right {
                return Ok(answer[6..6 + len].to_vec());
            }
        }
        Err(silence())
    }

    /// Where the profile in use starts, and how long a profile and an effect are.
    fn profile(&mut self) -> Result<(u16, u16, u16), Error> {
        let (register, len, effect) = if self.is_small {
            (0x244, 0x91, 9)
        } else {
            (0x324, 0xC9, 10)
        };
        let profile = self.ask(register, 1)?[0];
        if profile >= PROFILES {
            return Err(silence());
        }
        Ok((u16::from(profile) * len, len, effect))
    }

    /// The number after its colours is left alone: 9 bytes for all of them.
    fn look(&mut self, start: u16, effect_len: u16, effect: u8) -> Result<Vec<u8>, Error> {
        let mut look = vec![effect];
        look.extend(self.ask(start + u16::from(effect) * effect_len, LEN - 1)?);
        Ok(look)
    }

    fn knows(&self, effect: u8) -> bool {
        let which = usize::from(self.is_small);
        EFFECT_LIST.iter().any(|known| known.raw[which] == Some(effect))
    }
}

impl<T: Transport + Send> Link for Keys<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        if (place, len) != WHOLE {
            return Err(unknown_place());
        }
        let (start, len, effect_len) = self.profile()?;
        let effect = self.ask(start + len - 1, 1)?[0];
        if self.has_no_look(effect) {
            let mut look = vec![0; LEN];
            look[0] = effect;
            return Ok(look);
        }
        self.look(start, effect_len, effect)
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if (place, bytes.len()) != WHOLE {
            return Err(unknown_place());
        }
        let effect = bytes[0];
        if bytes.len() != LEN || !self.knows(effect) {
            return Err(silence());
        }
        let now = self.read(0, LEN)?;
        let (start, len, effect_len) = self.profile()?;
        if now[0] != effect {
            self.send(WRITE, start + len - 1, 1, &[effect])?;
        }
        // Another effect alone keeps its own look.
        if now[1..] != bytes[1..] && !self.has_no_look(effect) {
            let address = start + u16::from(effect) * effect_len;
            self.send(WRITE, address, LEN - 1, &bytes[1..])?;
        }
        Ok(())
    }
}

impl<T> Keys<T> {
    /// Nothing is written there for them: other settings may follow.
    fn has_no_look(&self, effect: u8) -> bool {
        let which = usize::from(self.is_small);
        !EFFECT_LIST
            .iter()
            .any(|known| known.raw[which] == Some(effect) && known.takes != 0)
    }
}

fn fields(is_small: bool) -> Vec<Field> {
    let which = usize::from(is_small);
    let taking = move |what: u8| {
        move |bytes: &[u8]| {
            let effect = EFFECT_LIST.iter().find(|effect| effect.raw[which] == Some(bytes[0]));
            effect.is_some_and(|effect| effect.takes & what != 0)
        }
    };
    let effects: Vec<(u8, i32)> = EFFECT_LIST
        .iter()
        .filter_map(|effect| Some((effect.raw[which]?, EFFECTS + i32::from(effect.shown))))
        .collect();
    let part = |id: &str, kind: OptionKind, shift: u8, mask: u8, from: i32| {
        Field::new(
            id,
            kind,
            WHOLE,
            move |bytes| Some(i32::from(bytes[WAY] >> shift & mask) + from),
            move |bytes, value| {
                let value = u8::try_from(value - from).ok().filter(|value| *value <= mask)?;
                bytes[WAY] = bytes[WAY] & !(mask << shift) | value << shift;
                Some(())
            },
        )
    };
    let turns_left = Field::new(
        "light-backwards",
        OptionKind::Switch,
        WHOLE,
        // To the left is 0 for what turns.
        |bytes| Some(i32::from(bytes[WAY] & 0x30 == 0)),
        |bytes, left| {
            bytes[WAY] = bytes[WAY] & !0x30 | if left == 0 { 0x10 } else { 0 };
            Some(())
        },
    );
    let speed = OptionKind::Range {
        min: 1,
        max: 5,
        step: 1,
    };
    let direction = OptionKind::Choice(vec![0, 1, 2, 3]);
    let mut colours = vec![Field::colour("effect-colour", WHOLE, COLOUR, |_| {}).only_if(taking(C))];
    // The second one only shows once it is said to be there.
    let behind = Field::colour("effect-colour-2", WHOLE, COLOUR_2, |bytes| {
        bytes[WAY] = bytes[WAY] & !0xC0 | 0x40;
    });
    colours.push(behind.only_if(taking(SECOND)));
    let brightness = Field::range("brightness", WHOLE, BRIGHTNESS, (0, 255, 15), 1)
        .sealed(|bytes| bytes[BRIGHTNESS + 1] = bytes[BRIGHTNESS])
        .only_if(taking(0xFF));
    let mut fields = vec![Field::codes("light-effect", WHOLE, 0, &effects)];
    fields.extend(colours);
    fields.extend([
        brightness,
        part("light-speed", speed, 0, 0x0F, 1).only_if(taking(S)),
        part("light-direction", direction, 4, 3, 0).only_if(taking(WAYS)),
        turns_left.only_if(taking(TURNS)),
    ]);
    fields
}

pub fn connect(transport: impl Transport + Send + 'static, product: u16) -> Result<SmallMouse, Error> {
    let (model, is_far) = model(product).ok_or_else(silence)?;
    let link = Keys {
        transport,
        is_small: model.is_small,
        is_far,
    };
    let layout = Layout {
        maker: "Cooler Master",
        name: model.name.to_owned(),
        fields: fields(model.is_small),
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::color::Rgb;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::onboard::LedEffect;
    use crate::logitech_hidpp20::options::OptionValue;

    struct Board {
        memory: Vec<u8>,
        writes: usize,
    }

    fn answer(board: &mut Board, report: &[u8]) -> Option<Vec<u8>> {
        assert!(report[0] == 0 && report[2] == 0x81, "{report:02X?}");
        let address = usize::from(u16::from_le_bytes([report[3], report[4]]));
        let len = usize::from(report[5]);
        match report[1] {
            READ => {
                let mut answer = vec![0; report.len() - 1];
                answer[..6].copy_from_slice(&[READ, 0x81, report[3], report[4], report[5], 0]);
                answer[6..6 + len].copy_from_slice(&board.memory[address..][..len]);
                Some(answer)
            }
            _ => {
                assert_eq!(report[1], WRITE);
                board.memory[address..][..len].copy_from_slice(&report[7..7 + len]);
                board.writes += 1;
                None
            }
        }
    }

    fn board(is_small: bool) -> Answering<Board> {
        let mut memory = vec![0; 0x400];
        // Its second profile, on a wave to the left at its middle speed.
        let (register, start, len, wave) = if is_small {
            (0x244, 0x91, 9, 7)
        } else {
            (0x324, 0xC9, 10, 1)
        };
        memory[register] = 1;
        memory[2 * start - 1] = wave;
        memory[start + usize::from(wave) * len..][..9].copy_from_slice(&[255, 255, 0x12, 1, 2, 3, 4, 5, 6]);
        Answering::new(Board { memory, writes: 0 }, answer)
    }

    #[test]
    fn its_lights_are_read_then_changed_in_its_profile() {
        for (product, is_small) in [(0x016D, false), (0x0183, false), (0x014F, true)] {
            let fake = board(is_small);
            let mut keys = connect(fake.clone(), product).unwrap();
            let image = keys.read_image().unwrap();
            let options = keys.options(&image);
            let ids = ["light-effect", "light-speed", "light-direction", "brightness"];
            assert_eq!(
                ids.map(|id| number_of(&options, id)),
                [Some(1004), Some(3), Some(1), Some(255)]
            );
            assert!(keys.guesses().is_empty() && keys.given().is_none());

            keys.set_option("light-direction", OptionValue::Number(2)).unwrap();
            keys.set_option("light-effect", OptionValue::Number(1005)).unwrap();
            assert_eq!(fake.state().writes, 2);
            let blue = OptionValue::Light(LedEffect::Fixed {
                color: Rgb::new(0, 0, 255),
            });
            keys.set_option("effect-colour-2", blue).unwrap();
            let (start, len, raw) = if is_small { (0x91, 9, 2) } else { (0xC9, 10, 3) };
            let state = fake.state();
            assert_eq!(state.memory[2 * start - 1], raw);
            assert_eq!(
                state.memory[start + usize::from(raw) * len..][..9],
                [0, 0, 0x40, 0, 0, 0, 0, 0, 255]
            );
        }
    }

    #[test]
    fn all_goes_back_as_it_was() {
        let fake = board(false);
        let mut keys = connect(fake.clone(), 0x016F).unwrap();
        let image = keys.read_image().unwrap();
        keys.set_option("light-speed", OptionValue::Number(5)).unwrap();
        keys.set_option("light-effect", OptionValue::Number(1000)).unwrap();
        keys.put_back(&image).unwrap();
        assert_eq!(keys.read_image().unwrap(), image);
    }

    #[test]
    fn only_on_its_own_channel() {
        assert!(is_known(COOLER_MASTER, 0x016D, (0xFF00, 2), 3));
        assert!(is_known(COOLER_MASTER, 0x0183, (0xFF0A, 1), 3));
        assert!(!is_known(COOLER_MASTER, 0x016D, (0xFF0A, 1), 3));
        assert!(!is_known(COOLER_MASTER, 0x009F, (0xFF00, 2), 3));
    }
}
