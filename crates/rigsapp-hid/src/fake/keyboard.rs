use std::collections::VecDeque;
use std::time::Duration;

use crate::corsair_nxp::{ID_LEN, KeyColours, LED_COUNT, NAME_LEN, StoredLighting};
use crate::transport::{Transport, TransportError};

const PACKET_LEN: usize = 64;

/// Chunks of a channel: (packet counter, first LED, LED count).
const CHUNKS: [(u8, usize, usize); 3] = [(1, 0, 60), (2, 60, 60), (3, 120, 24)];

/// See the module's documentation.
#[derive(Debug, Clone)]
pub struct SimulatedKeyboard {
    /// What the keyboard keeps in its memory.
    pub stored: StoredLighting,
    /// Brightness of software lighting (0 to 3); `None`: the keyboard shows its stored colours.
    pub brightness: Option<u8>,
    /// The last frame shown.
    pub frame: KeyColours,
    /// Frames shown so far.
    pub frames_shown: usize,
    /// Stored channels written so far (three per write of the colours).
    pub stored_writes: usize,
    /// The keyboard keeps its stored colours whatever is written (a write that does not take).
    pub ignores_stored_writes: bool,
    /// Every packet fails, as for a keyboard that was unplugged.
    pub unplugged: bool,
    /// Firmware version in the identity reply (0x0308 = "3.08").
    pub firmware: u16,
    /// Packets the keyboard does not know: Rigsapp must never send one.
    pub unknown: Vec<Vec<u8>>,
    upload: [u8; LED_COUNT],
    /// The channels of the frame being sent.
    pending: [[u8; LED_COUNT]; 3],
    /// The stored channel (0 to 2) the next bulk reads return.
    prepared: Option<usize>,
    inbox: VecDeque<Vec<u8>>,
}

impl SimulatedKeyboard {
    pub fn k70() -> Self {
        Self {
            stored: StoredLighting {
                profile_id: [0x11; ID_LEN],
                mode_id: [0x22; ID_LEN],
                profile_name: name("HwProfile1"),
                mode_name: name("HwMode1"),
                colours: KeyColours::default(),
            },
            brightness: None,
            frame: KeyColours::default(),
            frames_shown: 0,
            stored_writes: 0,
            ignores_stored_writes: false,
            unplugged: false,
            firmware: 0x0308,
            unknown: Vec::new(),
            upload: [0; LED_COUNT],
            pending: [[0; LED_COUNT]; 3],
            prepared: None,
            inbox: VecDeque::new(),
        }
    }

    /// What the keys show: the stored colours, or the last frame once a program drives the
    /// lighting (brightness aside).
    pub fn shown(&self) -> &KeyColours {
        match self.brightness {
            None => &self.stored.colours,
            Some(_) => &self.frame,
        }
    }

    /// Unplugged and plugged back: the keyboard shows its stored colours again.
    pub fn replug(&mut self) {
        self.brightness = None;
        self.frame = KeyColours::default();
        self.upload = [0; LED_COUNT];
        self.pending = [[0; LED_COUNT]; 3];
        self.prepared = None;
        self.inbox.clear();
        self.unplugged = false;
    }

    fn reply(&mut self, header: &[u8], data: &[u8]) {
        let mut packet = vec![0u8; PACKET_LEN];
        packet[..header.len()].copy_from_slice(header);
        packet[header.len()..header.len() + data.len()].copy_from_slice(data);
        self.inbox.push_back(packet);
    }

    fn identity(&mut self) {
        let mut packet = [0u8; 24];
        packet[0] = 0x0E;
        packet[1] = 0x01;
        packet[8..10].copy_from_slice(&self.firmware.to_le_bytes());
        packet[10..12].copy_from_slice(&0x0014u16.to_le_bytes());
        packet[12..14].copy_from_slice(&0x1B1Cu16.to_le_bytes());
        packet[14..16].copy_from_slice(&0x1B33u16.to_le_bytes());
        // 1 ms polling, a keyboard, ISO.
        packet[16] = 0x01;
        packet[20] = 0xC0;
        packet[23] = 0x01;
        self.reply(&packet, &[]);
    }

    fn handle(&mut self, packet: &[u8]) {
        match packet {
            [0x0E, 0x01, ..] => self.identity(),
            [0x0E, 0x15, 0x01, index @ (0 | 1), ..] => {
                let id = if *index == 0 {
                    self.stored.profile_id
                } else {
                    self.stored.mode_id
                };
                self.reply(&packet[..4], &id);
            }
            [0x0E, 0x16, 0x01, index @ (0 | 1), ..] => {
                let name = if *index == 0 {
                    self.stored.profile_name
                } else {
                    self.stored.mode_name
                };
                self.reply(&packet[..4], &name);
            }
            [0x0E, 0x14, 0x03, 0x01, 0x01, 0x01, channel @ 1..=3, ..] => {
                self.prepared = Some(usize::from(*channel) - 1);
                self.reply(&packet[..4], &[]);
            }
            [0xFF, counter @ 1..=3, length, 0x00, ..] => {
                let (_, first, count) = CHUNKS[usize::from(*counter) - 1];
                let Some(channel) = self.prepared else {
                    self.unknown.push(packet.to_vec());
                    return;
                };
                let count = count.min(usize::from(*length));
                let values = channels(&self.stored.colours)[channel];
                self.reply(&[0x0E, 0xFF, *counter, *length], &values[first..first + count]);
            }
            [0x7F, counter @ 1..=3, length, 0x00, data @ ..] => {
                let (_, first, count) = CHUNKS[usize::from(*counter) - 1];
                let count = count.min(usize::from(*length));
                self.upload[first..first + count].copy_from_slice(&data[..count]);
            }
            [0x07, 0x28, channel @ 1..=3, 0x03, more @ (0x01 | 0x02), ..] => {
                self.pending[usize::from(*channel) - 1] = self.upload;
                if *more == 0x02 {
                    self.frame = KeyColours::from_channels(self.pending);
                    self.frames_shown += 1;
                }
            }
            [0x07, 0x14, 0x03, 0x01, 0x01, 0x01, channel @ 1..=3, ..] => {
                self.stored_writes += 1;
                if !self.ignores_stored_writes {
                    let mut all = channels(&self.stored.colours);
                    all[usize::from(*channel) - 1] = self.upload;
                    self.stored.colours = KeyColours::from_channels(all);
                }
            }
            [0x07, 0x05, 0x02, 0x00, level @ 0..=3, ..] => self.brightness = Some(*level),
            _ => self.unknown.push(packet.to_vec()),
        }
    }
}

/// The three channel buffers of `colours`, red first.
fn channels(colours: &KeyColours) -> [[u8; LED_COUNT]; 3] {
    crate::corsair_nxp::Channel::ALL.map(|channel| *colours.channel(channel))
}

/// A stored name: UTF-16LE, NUL-padded.
fn name(text: &str) -> [u8; NAME_LEN] {
    let mut bytes = [0u8; NAME_LEN];
    for (pair, unit) in bytes.chunks_exact_mut(2).zip(text.encode_utf16()) {
        pair.copy_from_slice(&unit.to_le_bytes());
    }
    bytes
}

impl Transport for SimulatedKeyboard {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == 0x00
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        if self.unplugged {
            return Err(TransportError::Disconnected(
                "the simulated keyboard is unplugged".to_owned(),
            ));
        }
        // The collection has no report IDs: a write starts with 0x00, then the 64-byte packet.
        match report {
            [0x00, packet @ ..] if packet.len() == PACKET_LEN => {
                self.handle(packet);
                Ok(())
            }
            [] => Err(TransportError::EmptyReport),
            [id, ..] => Err(TransportError::NoOutputFor(*id)),
        }
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        if self.unplugged {
            return Err(TransportError::Disconnected(
                "the simulated keyboard is unplugged".to_owned(),
            ));
        }
        Ok(self.inbox.pop_front())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup_file::BackupIdentity;
    use crate::color::Rgb;
    use crate::corsair_nxp::{CorsairNxpDevice, SaveOutcome, StoredBackup, format_version};

    fn backup(lighting: StoredLighting) -> StoredBackup {
        StoredBackup {
            identity: BackupIdentity {
                device: "Corsair K70 LUX RGB".to_owned(),
                vendor_id: 0x1B1C,
                product_id: 0x1B33,
                unit_id: None,
                firmware: None,
                created: "2026-12-04 00:00:00 UTC".to_owned(),
            },
            lighting,
        }
    }

    #[test]
    fn answers_like_the_k70() {
        let mut device = CorsairNxpDevice::without_pauses(SimulatedKeyboard::k70());
        let identity = device.identity().unwrap();
        assert!(identity.is_device(0x1B1C, 0x1B33));
        assert_eq!(format_version(identity.firmware), "3.08");
        let stored = device.read_stored_lighting().unwrap();
        assert_eq!(stored.profile_name_text(), "HwProfile1");
        assert_eq!(stored.mode_name_text(), "HwMode1");
        assert_eq!(stored.colours, KeyColours::default());
        assert!(device.transport().unknown.is_empty());
    }

    #[test]
    fn shows_frames_once_a_program_drives_the_lighting() {
        let mut device = CorsairNxpDevice::without_pauses(SimulatedKeyboard::k70());
        let red = KeyColours::uniform(Rgb::new(0xFF, 0, 0));
        device.set_software_lighting(2).unwrap();
        device.show_colours(&red).unwrap();
        let keyboard = device.transport_mut();
        assert_eq!(keyboard.brightness, Some(2));
        assert_eq!(keyboard.shown(), &red);
        assert_eq!((keyboard.frames_shown, keyboard.stored_writes), (1, 0));
        keyboard.replug();
        assert_eq!(keyboard.shown(), &KeyColours::default());
    }

    #[test]
    fn stores_colours_and_reads_them_back() {
        let mut device = CorsairNxpDevice::without_pauses(SimulatedKeyboard::k70());
        let before = device.read_stored_lighting().unwrap();
        let mut colours = KeyColours::uniform(Rgb::new(0x10, 0x20, 0x30));
        colours.set(143, Rgb::new(1, 2, 3));
        let saved = backup(before);
        assert_eq!(
            device.write_stored_colours(&colours, &saved).unwrap(),
            SaveOutcome::Written
        );
        assert_eq!(
            device.write_stored_colours(&colours, &saved).unwrap(),
            SaveOutcome::Unchanged
        );
        let keyboard = device.transport_mut();
        assert_eq!(keyboard.stored.colours, colours);
        assert_eq!(keyboard.stored_writes, 3);
        // Stored, not shown by a frame: the keyboard shows them on its own.
        assert_eq!((keyboard.frames_shown, keyboard.brightness), (0, None));
        assert!(keyboard.unknown.is_empty());

        keyboard.ignores_stored_writes = true;
        assert!(device.write_stored_colours(&KeyColours::default(), &saved).is_err());
    }
}
