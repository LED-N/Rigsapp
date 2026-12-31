//! Older Corsair keyboards other than the K70 LUX RGB (K55, K65, K68, K70 RGB and MK.2, K95,
//! STRAFE): the same packets, but Rigsapp only shows colours on them. Their memory was not
//! read on a real one, so nothing is stored there.
//!
//! Some of them ([`Board::is_led`]) light up only once a program leads them, which also hands it
//! their keys. They are given back at once, one by one:
//!
//! ```text
//! 07 04 02                          a program leads the keyboard; 07 04 01 gives it back
//! 07 05 02 00 bb                    software lighting at brightness bb
//! 07 05 08 00 01                    needed before the keys' roles
//! 07 40 1E 00 + 30 × (key, C0)      these keys do their own work, as without any program
//! 07 25 00 00 + 3 × (R, G, B)       the three zones of a K55
//! ```
//!
//! Written from the protocol documentation (OpenRGB; no code was copied). Never tried.

use std::time::Duration;

use super::stored::CHUNKS;
use super::{Access, CorsairNxpDevice, Error, FRAME_PACKET_GAP, MAX_BRIGHTNESS, MODE_SETTLE, PACKET_LEN, REPORT_ID};
use super::{NXP_INTERFACE, NXP_REPLY_INTERFACE, NXP_REPLY_USAGE, NXP_USAGE, NXP_USAGE_PAGE};
use super::{PhysicalLayout, command, describe, field, format_version, pad, zeros};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::key_colours::{Channel, KeyColours, LED_COUNT};
use crate::listing::HidList;
use crate::transport::{Transport, TransportError};

/// How long to wait for the firmware: a keyboard that does not tell it is lit all the same.
const PATIENCE: Duration = Duration::from_millis(300);

/// The index, which no key has, that carries the one colour of a K95 PLATINUM's light bar.
const LIGHT_BAR: u8 = 0x0B;
/// LEDs of that bar, after those of the keys.
const LIGHT_BAR_LEDS: usize = 24;

/// The key left of Enter has another LED on a US board: both take its colour.
const ISO_LEFT_OF_ENTER: u8 = 0x72;
const ANSI_LEFT_OF_ENTER: u8 = 0x66;

const KEY_IDS_PER_PACKET: usize = 30;
const KEY_ID_PACKETS: usize = 4;
/// Its own work.
const OWN_ROLE: u8 = 0xC0;

/// Key numbers no key has, by shape: a keyboard is only told of keys it knows.
const NO_KEY_ANSI: &[u8] = &[0x31, 0x3F, 0x41, 0x42, 0x51, 0x53, 0x55, 0x6F, 0x7E, 0x7F, 0x80, 0x81];
const NO_KEY_ISO: &[u8] = &[0x3F, 0x41, 0x42, 0x50, 0x53, 0x55, 0x6F, 0x78, 0x7E, 0x7F, 0x80, 0x81];
const NO_KEY_ISO_MK2: &[u8] = &[
    0x3F, 0x41, 0x42, 0x50, 0x53, 0x55, 0x6F, 0x78, 0x79, 0x7A, 0x7B, 0x7C, 0x7D, 0x7E, 0x7F, 0x80, 0x81,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lights {
    /// A colour per key.
    Keys,
    /// The same, and a light bar.
    KeysAndBar,
    /// Three zones.
    Zones,
}

/// What a model takes.
#[derive(Debug, PartialEq, Eq)]
pub struct Board {
    pub product_id: u16,
    lights: Lights,
    /// Lights up only while a program leads it.
    led: bool,
    /// Its shape as an MK.2, which has fewer key numbers.
    mk2: bool,
}

const fn board(product_id: u16) -> Board {
    Board {
        product_id,
        lights: Lights::Keys,
        led: false,
        mk2: false,
    }
}

const fn led(product_id: u16, lights: Lights) -> Board {
    Board {
        lights,
        led: true,
        ..board(product_id)
    }
}

const fn mk2(product_id: u16) -> Board {
    Board {
        mk2: true,
        ..led(product_id, Lights::Keys)
    }
}

const BOARDS: &[Board] = &[
    board(0x1B11),                   // K95 RGB
    board(0x1B13),                   // K70 RGB
    board(0x1B17),                   // K65 RGB
    board(0x1B20),                   // STRAFE RGB
    board(0x1B37),                   // K65 LUX RGB
    board(0x1B39),                   // K65 RGB RAPIDFIRE
    led(0x1B2D, Lights::KeysAndBar), // K95 RGB PLATINUM
    led(0x1B82, Lights::KeysAndBar), // K95 RGB PLATINUM SE
    led(0x1B3D, Lights::Zones),      // K55 RGB
    led(0x1B4F, Lights::Keys),       // K68 RGB
    mk2(0x1B38),                     // K70 RGB RAPIDFIRE
    mk2(0x1B48),                     // STRAFE RGB MK.2
    mk2(0x1B49),                     // K70 RGB MK.2
    mk2(0x1B55),                     // K70 RGB MK.2 Low Profile
    mk2(0x1B6B),                     // K70 RGB MK.2 SE
];

impl Board {
    pub fn all() -> &'static [Self] {
        BOARDS
    }

    pub fn of(product_id: u16) -> Option<&'static Self> {
        BOARDS.iter().find(|board| board.product_id == product_id)
    }

    /// It lights up only while a program leads it, and can be given back.
    pub fn is_led(&self) -> bool {
        self.led
    }

    /// The HID usage the key at `led` types, as a US keyboard names it.
    pub fn usage_of(&self, led: u8) -> Option<u8> {
        if self.lights == Lights::Zones {
            return None;
        }
        usage_of(led)
    }

    /// The numbers of its keys, in order.
    fn key_ids(&self, layout: Option<PhysicalLayout>) -> impl Iterator<Item = u8> + use<> {
        let missing = match layout {
            Some(PhysicalLayout::Iso) if self.mk2 => NO_KEY_ISO_MK2,
            Some(PhysicalLayout::Iso) => NO_KEY_ISO,
            _ => NO_KEY_ANSI,
        };
        (0..=u8::MAX)
            .filter(|id| !missing.contains(id))
            .take(KEY_IDS_PER_PACKET * KEY_ID_PACKETS)
    }
}

/// The same for a keyboard with a light under each key, whichever it is.
pub fn usage_of(led: u8) -> Option<u8> {
    USAGES.iter().find(|(known, _)| *known == led).map(|(_, usage)| *usage)
}

/// LED index, HID usage.
const USAGES: &[(u8, u8)] = &[
    (0x00, 0x29),
    (0x01, 0x35),
    (0x02, 0x2B),
    (0x03, 0x39),
    (0x04, 0xE1),
    (0x05, 0xE0),
    (0x06, 0x45),
    (0x07, 0x2E),
    (0x09, 0x5F),
    (0x0C, 0x3A),
    (0x0D, 0x1E),
    (0x0E, 0x14),
    (0x0F, 0x04),
    (0x10, 0x64),
    (0x11, 0xE3),
    (0x12, 0x46),
    (0x15, 0x60),
    (0x18, 0x3B),
    (0x19, 0x1F),
    (0x1A, 0x1A),
    (0x1B, 0x16),
    (0x1C, 0x1D),
    (0x1D, 0xE2),
    (0x1E, 0x47),
    (0x1F, 0x2A),
    (0x21, 0x61),
    (0x24, 0x3C),
    (0x25, 0x20),
    (0x26, 0x08),
    (0x27, 0x07),
    (0x28, 0x1B),
    (0x2A, 0x48),
    (0x2B, 0x4C),
    (0x30, 0x3D),
    (0x31, 0x21),
    (0x32, 0x15),
    (0x33, 0x09),
    (0x34, 0x06),
    (0x35, 0x2C),
    (0x36, 0x49),
    (0x37, 0x4D),
    (0x39, 0x5C),
    (0x3C, 0x3E),
    (0x3D, 0x22),
    (0x3E, 0x17),
    (0x3F, 0x0A),
    (0x40, 0x19),
    (0x42, 0x4A),
    (0x43, 0x4E),
    (0x45, 0x5D),
    (0x48, 0x3F),
    (0x49, 0x23),
    (0x4A, 0x1C),
    (0x4B, 0x0B),
    (0x4C, 0x05),
    (0x4E, 0x4B),
    (0x4F, 0xE5),
    (0x50, 0x53),
    (0x51, 0x5E),
    (0x54, 0x40),
    (0x55, 0x24),
    (0x56, 0x18),
    (0x57, 0x0D),
    (0x58, 0x11),
    (0x59, 0xE6),
    (0x5A, 0x30),
    (0x5B, 0xE4),
    (0x5C, 0x54),
    (0x5D, 0x59),
    (0x60, 0x41),
    (0x61, 0x25),
    (0x62, 0x0C),
    (0x63, 0x0E),
    (0x64, 0x10),
    (0x65, 0xE7),
    (0x67, 0x52),
    (0x68, 0x55),
    (0x69, 0x5A),
    (0x6C, 0x42),
    (0x6D, 0x26),
    (0x6E, 0x12),
    (0x6F, 0x0F),
    (0x70, 0x36),
    (0x71, 0x65),
    (0x72, 0x32),
    (0x73, 0x50),
    (0x74, 0x56),
    (0x75, 0x5B),
    (0x78, 0x43),
    (0x79, 0x27),
    (0x7A, 0x13),
    (0x7B, 0x33),
    (0x7C, 0x37),
    (0x7E, 0x28),
    (0x7F, 0x51),
    (0x80, 0x57),
    (0x81, 0x62),
    (0x84, 0x44),
    (0x85, 0x2D),
    (0x86, 0x2F),
    (0x87, 0x34),
    (0x88, 0x38),
    (0x8B, 0x4F),
    (0x8C, 0x58),
    (0x8D, 0x63),
];

/// Whether Rigsapp may send this packet to these keyboards: colours, who leads, and keys given
/// back their own work. A key can never be taken from Windows this way.
fn allowed(packet: &[u8; PACKET_LEN]) -> bool {
    use command::{STREAM, WRITE};
    match packet.as_slice() {
        [WRITE, field::LEADER, 0x01 | 0x02, rest @ ..] => zeros(rest),
        [WRITE, field::LIGHTING, 0x08, 0x00, 0x01, rest @ ..] => zeros(rest),
        [WRITE, field::KEY_ROLES, 0x1E, 0x00, roles @ ..] => roles.chunks_exact(2).all(|role| role[1] == OWN_ROLE),
        [WRITE, field::ZONES, 0x00, 0x00, rest @ ..] => zeros(&rest[9..]),
        // The third part of a channel, light bar included.
        [STREAM, 0x03, 0x30, 0x00, rest @ ..] => zeros(&rest[0x30..]),
        _ => matches!(super::classify(packet), Some(Access::Volatile | Access::Stream)),
    }
}

/// One of these keyboards, reached through any [`Transport`].
pub struct LiveKeyboard<T: Transport> {
    nxp: CorsairNxpDevice<T>,
    board: &'static Board,
    /// Asked once: what it says of itself, if anything.
    told: Option<Option<super::Identity>>,
    /// Rigsapp leads it since it was opened.
    leading: bool,
}

impl<T: Transport> LiveKeyboard<T> {
    pub fn new(board: &'static Board, transport: T) -> Self {
        let mut nxp = CorsairNxpDevice::new(transport);
        nxp.set_timeout(PATIENCE);
        Self {
            nxp,
            board,
            told: None,
            leading: false,
        }
    }

    /// A keyboard that is never paused for: for a test double.
    #[cfg(any(test, feature = "fake"))]
    #[must_use]
    pub fn without_pauses(mut self) -> Self {
        self.nxp.paced = false;
        self
    }

    pub fn board(&self) -> &'static Board {
        self.board
    }

    pub fn transport(&self) -> &T {
        self.nxp.transport()
    }

    /// "3.08"; `None`: it does not say.
    pub fn firmware(&mut self) -> Result<Option<String>, Error> {
        Ok(self.identity()?.map(|identity| format_version(identity.firmware)))
    }

    pub fn layout(&mut self) -> Result<Option<PhysicalLayout>, Error> {
        Ok(self.identity()?.map(|identity| identity.layout))
    }

    fn identity(&mut self) -> Result<Option<super::Identity>, Error> {
        if let Some(told) = self.told {
            return Ok(told);
        }
        let told = match self.nxp.identity() {
            Ok(identity) => Some(identity),
            Err(Error::Timeout(_) | Error::Malformed(_)) => None,
            Err(error) => return Err(error),
        };
        self.told = Some(told);
        Ok(told)
    }

    /// Shows `colours` at `brightness` (0 off to 3 full), in RAM only.
    pub fn show(&mut self, colours: &KeyColours, brightness: u8) -> Result<(), Error> {
        let brightness = brightness.min(MAX_BRIGHTNESS);
        if self.identity()?.is_some() {
            // Refuses a bootloader, and a firmware with other colours.
            self.nxp.drivable_identity()?;
        }
        if self.board.led && !self.leading {
            self.send(&[command::WRITE, field::LEADER, 0x02])?;
        }
        self.send(&[command::WRITE, field::LIGHTING, 0x02, 0x00, brightness])?;
        if !self.leading {
            self.nxp.pause(MODE_SETTLE);
            if self.board.led {
                self.give_the_keys_back()?;
            }
            self.leading = true;
        }
        match self.board.lights {
            Lights::Zones => self.show_zones(colours),
            Lights::Keys => self.show_keys(colours, &[]),
            Lights::KeysAndBar => {
                let bar = colours.get(LIGHT_BAR).unwrap_or_default();
                self.show_keys(colours, &bar.to_bytes())
            }
        }
    }

    /// Gives the keyboard its own lighting back. `false`: only a replug does.
    pub fn release(&mut self) -> Result<bool, Error> {
        if self.board.led {
            self.send(&[command::WRITE, field::LEADER, 0x01])?;
            self.leading = false;
        }
        Ok(self.board.led)
    }

    fn give_the_keys_back(&mut self) -> Result<(), Error> {
        self.send(&[command::WRITE, field::LIGHTING, 0x08, 0x00, 0x01])?;
        let layout = self.layout()?;
        let ids: Vec<u8> = self.board.key_ids(layout).collect();
        for ids in ids.chunks_exact(KEY_IDS_PER_PACKET) {
            let mut packet = vec![command::WRITE, field::KEY_ROLES, 0x1E, 0x00];
            packet.extend(ids.iter().flat_map(|&id| [id, OWN_ROLE]));
            self.send(&packet)?;
            self.nxp.pause(FRAME_PACKET_GAP);
        }
        Ok(())
    }

    fn show_zones(&mut self, colours: &KeyColours) -> Result<(), Error> {
        let mut packet = vec![command::WRITE, field::ZONES, 0x00, 0x00];
        packet.extend((0..3).flat_map(|zone| colours.get(zone).unwrap_or_default().to_bytes()));
        self.send(&packet)
    }

    /// `bar`: the red, green and blue of the light bar; empty: there is none.
    fn show_keys(&mut self, colours: &KeyColours, bar: &[u8]) -> Result<(), Error> {
        let mut colours = colours.clone();
        colours.set(ANSI_LEFT_OF_ENTER, colours.get(ISO_LEFT_OF_ENTER).unwrap_or_default());
        for (index, channel) in Channel::ALL.into_iter().enumerate() {
            let values: &[u8; LED_COUNT] = colours.channel(channel);
            for (counter, first, count) in CHUNKS {
                let mut data = values[first..first + count].to_vec();
                if let (3, Some(&value)) = (counter, bar.get(index)) {
                    data.extend([value; LIGHT_BAR_LEDS]);
                }
                let length = u8::try_from(data.len()).unwrap_or(60);
                let mut packet = vec![command::STREAM, counter, length, 0x00];
                packet.extend(data);
                self.send(&packet)?;
                self.nxp.pause(FRAME_PACKET_GAP);
            }
            let more = if channel == Channel::Blue { 0x02 } else { 0x01 };
            self.send(&[command::WRITE, field::FRAME_COMMIT, channel.number(), 0x03, more])?;
            self.nxp.pause(FRAME_PACKET_GAP);
        }
        Ok(())
    }

    fn send(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let packet = pad(bytes);
        if !allowed(&packet) {
            return Err(Error::Blocked(describe(&packet)));
        }
        let mut report = [0u8; PACKET_LEN + 1];
        report[0] = REPORT_ID;
        report[1..].copy_from_slice(&packet);
        self.nxp.transport_mut().write(&report)?;
        Ok(())
    }
}

/// Where one of these keyboards is reached.
#[derive(Debug, Clone)]
pub struct LiveEndpoint {
    pub serial: Option<String>,
    pub path: String,
    /// Where it answers; not every model is known to have it.
    pub reply_path: Option<String>,
}

impl LiveEndpoint {
    pub fn open(&self) -> Result<HidTransport, TransportError> {
        let mut collections = vec![CollectionSpec {
            path: &self.path,
            output_report_ids: &[REPORT_ID],
        }];
        collections.extend(self.reply_path.as_deref().map(|path| CollectionSpec {
            path,
            output_report_ids: &[],
        }));
        HidTransport::open(&collections)
    }
}

pub fn find_endpoints(list: &HidList, vendor_id: u16, product_id: u16) -> Vec<LiveEndpoint> {
    let ours = |usage, interface| {
        list.collections().filter(move |info| {
            (info.vendor_id, info.product_id, info.usage_page) == (vendor_id, product_id, NXP_USAGE_PAGE)
                && (info.usage, info.interface_number) == (usage, interface)
        })
    };
    ours(NXP_USAGE, NXP_INTERFACE)
        .map(|command| LiveEndpoint {
            serial: command.serial.clone(),
            path: command.path.clone(),
            reply_path: ours(NXP_REPLY_USAGE, NXP_REPLY_INTERFACE)
                .find(|reply| reply.device == command.device)
                .map(|reply| reply.path.clone()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::color::Rgb;
    use crate::fake::FakeTransport;

    fn sent(product_id: u16, script: impl FnOnce(&mut LiveKeyboard<FakeTransport>)) -> Vec<Vec<u8>> {
        let mut transport = keyboard();
        expect_identity(&mut transport);
        let identity = device(transport).identity().unwrap();

        let transport = FakeTransport::recording(&[REPORT_ID]);
        let mut device = LiveKeyboard::new(Board::of(product_id).unwrap(), transport).without_pauses();
        device.nxp.identity = Some(identity);
        script(&mut device);
        device
            .transport()
            .written
            .iter()
            .map(|report| report[1..].to_vec())
            .collect()
    }

    #[test]
    fn a_plain_board_only_gets_colours() {
        let red = KeyColours::uniform(Rgb::new(0xFF, 0, 0));
        let packets = sent(0x1B13, |device| {
            device.show(&red, 9).unwrap();
            assert!(!device.release().unwrap(), "only a replug");
        });
        assert_eq!(packets.len(), 1 + 3 * 4);
        assert_eq!(packets[0][..5], [0x07, 0x05, 0x02, 0x00, 0x03]);
        assert_eq!(packets[3][..5], [0x7F, 0x03, 0x18, 0x00, 0xFF]);
        assert_eq!(packets[12][..5], [0x07, 0x28, 0x03, 0x03, 0x02]);
    }

    #[test]
    fn a_led_board_has_every_key_given_back_once() {
        let packets = sent(0x1B49, |device| {
            device.show(&KeyColours::default(), 3).unwrap();
            device.show(&KeyColours::default(), 1).unwrap();
            assert!(device.release().unwrap());
        });
        assert_eq!(packets[0][..4], [0x07, 0x04, 0x02, 0x00]);
        assert_eq!(packets[2][..5], [0x07, 0x05, 0x08, 0x00, 0x01]);
        let roles: Vec<u8> = packets[3..7].iter().flat_map(|packet| packet[4..].to_vec()).collect();
        let keys: Vec<u8> = roles.chunks_exact(2).map(|role| role[0]).collect();
        assert!(roles.chunks_exact(2).all(|role| role[1] == 0xC0));
        assert_eq!(keys.len(), 120);
        // An ISO MK.2: the last number before the hole, and the first after it.
        assert!(keys.contains(&0x77) && !keys.contains(&0x78) && keys.contains(&0x82));
        assert_eq!(packets.iter().filter(|packet| packet[..2] == [0x07, 0x40]).count(), 4);
        assert_eq!(packets.last().unwrap()[..4], [0x07, 0x04, 0x01, 0x00]);
    }

    #[test]
    fn the_light_bar_and_the_zones_get_their_colours() {
        let mut colours = KeyColours::default();
        colours.set(LIGHT_BAR, Rgb::new(1, 2, 3));
        let bar = sent(0x1B2D, |device| device.show(&colours, 3).unwrap());
        let third: Vec<_> = bar.iter().filter(|packet| packet[..3] == [0x7F, 0x03, 0x30]).collect();
        assert_eq!(third.len(), 3);
        assert_eq!((third[0][4 + 24], third[1][4 + 47], third[2][4 + 24]), (1, 2, 3));

        let mut colours = KeyColours::default();
        colours.set(1, Rgb::new(4, 5, 6));
        let zones = sent(0x1B3D, |device| device.show(&colours, 3).unwrap());
        assert_eq!(zones.last().unwrap()[..11], [0x07, 0x25, 0, 0, 0, 0, 0, 4, 5, 6, 0]);
    }

    #[test]
    fn a_silent_keyboard_is_lit_all_the_same() {
        let transport = FakeTransport::recording(&[REPORT_ID]);
        let mut device = LiveKeyboard::new(Board::of(0x1B17).unwrap(), transport).without_pauses();
        device.nxp.set_timeout(Duration::ZERO);
        assert_eq!(device.firmware().unwrap(), None);
        device.show(&KeyColours::default(), 3).unwrap();
    }

    #[test]
    fn no_key_can_be_taken_and_nothing_stored() {
        let packets: &[&[u8]] = &[
            &[0x07, 0x40, 0x1E, 0x00, 0x05, 0x40],
            &[0x07, 0x02, 0x01],
            &[0x07, 0x0A, 0x00, 0x00, 0x01],
            &[0x07, 0x0C, 0xF0, 0x01],
            &[0x07, 0x14, 0x03, 0x01, 0x01, 0x01, 0x01],
            &[0x07, 0x17, 0x05],
            &[0x07, 0x04, 0x03],
            &[0x0E, 0x01],
        ];
        for packet in packets {
            assert!(!allowed(&pad(packet)), "{}", describe(packet));
        }
    }

    #[test]
    fn every_led_types_one_key() {
        for (at, (led, usage)) in USAGES.iter().enumerate() {
            assert!(USAGES[..at].iter().all(|(other, typed)| other != led && typed != usage));
        }
        let board = Board::of(0x1B49).unwrap();
        assert_eq!(board.usage_of(0x0E), Some(0x14), "Q on a US keyboard");
        assert_eq!(Board::of(0x1B3D).unwrap().usage_of(0x0E), None);
    }
}
