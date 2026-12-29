//! A simulated SteelSeries Apex Pro TKL Gen 3: it answers from its own state, as the
//! documentation says the keyboard does (see `steelseries_apex`; the reports are read here on
//! their own, not with that module's code).
//!
//! It shows its own lighting until a program takes it (`4B`, then feature reports `40`), and
//! again after `41` or a replug. Likewise, the settings of its keys and what is sent to its
//! screen are in its RAM: a replug loads its profile in use again.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::color::Rgb;
use crate::steelseries_apex::onboard::{IMAGE_LEN, ProfileImage, SCREEN_LEN};
use crate::transport::{Transport, TransportError};

/// See the module's documentation.
#[derive(Debug, Clone)]
pub struct SimulatedApex {
    /// A program drives the lighting.
    pub direct: bool,
    /// The colours sent, by HID usage; empty: the keyboard's own lighting.
    pub keys: BTreeMap<u8, Rgb>,
    /// Colour reports taken so far.
    pub frames_shown: usize,
    /// The keyboard answers no question.
    pub silent: bool,
    /// The next questions answered by an input report that it misses.
    pub missed: usize,
    /// Every report fails, as for a keyboard that was unplugged.
    pub unplugged: bool,
    /// The five profiles of its memory, as bytes.
    pub profiles: Vec<Vec<u8>>,
    /// The profile it loads when plugged in.
    pub in_use: usize,
    /// What its keys do now: a profile, changed by what programs sent.
    pub ram: ProfileImage,
    /// What a program shows on its screen; `None`: its own.
    pub screen: Option<[u8; SCREEN_LEN]>,
    /// Screens taken so far.
    pub screens_shown: usize,
    /// Profiles erased so far.
    pub erased: usize,
    /// This part of the next profile written (from 0) is lost, once.
    pub lose_part: Option<usize>,
    /// A profile is erased and not whole yet.
    writing: bool,
    /// Reports that came meanwhile and are not part of the write.
    pub disturbed: usize,
    /// The next answers read back are those of another command.
    pub stale_answers: usize,
    /// The feature report read back.
    answer: Vec<u8>,
    /// Reports the keyboard does not know, or that Rigsapp must never send.
    pub unknown: Vec<Vec<u8>>,
    inbox: VecDeque<Vec<u8>>,
}

impl SimulatedApex {
    /// A French one (ISO), firmware 1.19.7.
    pub fn tkl_gen3() -> Self {
        let profiles: Vec<ProfileImage> = (1..=5).map(ProfileImage::factory).collect();
        Self {
            direct: false,
            keys: BTreeMap::new(),
            frames_shown: 0,
            silent: false,
            missed: 0,
            unplugged: false,
            ram: profiles[0].clone(),
            profiles: profiles.iter().map(|image| image.as_bytes().to_vec()).collect(),
            in_use: 0,
            screen: None,
            screens_shown: 0,
            erased: 0,
            lose_part: None,
            writing: false,
            disturbed: 0,
            stale_answers: 0,
            answer: Vec::new(),
            unknown: Vec::new(),
            inbox: VecDeque::new(),
        }
    }

    /// Unplugged and plugged back: the keyboard shows its own lighting again.
    pub fn replug(&mut self) {
        self.direct = false;
        self.keys.clear();
        self.inbox.clear();
        self.unplugged = false;
        self.screen = None;
        self.load(self.in_use);
    }

    /// Loads a profile, if it is whole.
    fn load(&mut self, profile: usize) {
        if let Ok(image) = ProfileImage::new(self.profiles[profile].clone()) {
            self.ram = image;
        }
    }

    /// The settings of the keys, kept as the bytes of a profile: `at` is where the documentation
    /// puts them there.
    fn change_ram(&mut self, change: impl FnOnce(&mut Vec<u8>)) {
        let mut bytes = self.ram.as_bytes().to_vec();
        change(&mut bytes);
        self.ram = ProfileImage::sealed(bytes);
    }

    /// The settings `38 xx` of the adjustable keys.
    fn set_keys(&mut self, setting: &[u8], entries: &[u8]) {
        let (len, places): (usize, &[usize]) = match setting {
            [0x61, 0] => (3, &[1084, 1154]),
            [0x61, 2] => (3, &[1306, 1376]),
            [0x62] => (2, &[1446]),
            _ => (2, &[1516]),
        };
        self.change_ram(|bytes| {
            for entry in entries.chunks_exact(len).take(68) {
                let slot = slot_of(entry[0]);
                for (value, at) in entry[1..].iter().zip(places) {
                    bytes[at + slot] = *value;
                }
            }
        });
    }

    /// An input report, zero-padded.
    pub fn say(&mut self, bytes: &[u8]) {
        let mut report = bytes.to_vec();
        report.resize(64, 0);
        self.inbox.push_back(report);
    }

    /// A report came: the answer read back is the one to the last of them, and an answer nobody
    /// has read yet is lost (the worst it may do: seen on a real one, not explained).
    fn takes(&mut self, report: &[u8]) {
        let command = report.get(1).copied().unwrap_or_default();
        self.answer = vec![command, 0];
        self.inbox.clear();
        if self.writing && !matches!(command, 0x02 | 0x03 | 0xB1) {
            self.disturbed += 1;
        }
    }

    fn check(&self) -> Result<(), TransportError> {
        if self.unplugged {
            return Err(TransportError::Disconnected(
                "the simulated keyboard is unplugged".to_owned(),
            ));
        }
        Ok(())
    }
}

impl Transport for SimulatedApex {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == 0x00
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.check()?;
        self.takes(report);
        match report {
            [0x00, 0x4B, ..] if report.len() == 65 => self.direct = true,
            [0x00, 0x41, ..] if report.len() == 65 => {
                self.direct = false;
                self.keys.clear();
            }
            [0x00, 0x90 | 0xF2 | 0xF5, ..] if report.len() == 65 && self.silent => {}
            [0x00, 0x90 | 0xF2 | 0xF5, ..] if report.len() == 65 && self.missed > 0 => self.missed -= 1,
            [0x00, 0x90, 0x00, ..] if report.len() == 65 => self.say(b"\x90\x001.19.7"),
            [0x00, 0xF2, ..] if report.len() == 65 => self.say(&[0xF2, 0x00, 0x01]),
            [0x00, 0xF5, ..] if report.len() == 65 => self.say(&[0xF5, 0x00, 0x06]),
            [0x00, 0x1F, 0x82, ..] => self.screen = None,
            [0x00, 0x35, key, ..] => self.ram.set_fn_key(*key),
            [0x00, 0x38, 0x66, on, ..] => self.change_ram(|bytes| bytes[2700] = *on),
            [0x00, 0x38, 0x67, count, pairs @ ..] if *count <= 10 => self.change_ram(|bytes| {
                bytes[2650..2700].fill(0);
                for pair in pairs.chunks_exact(6).take(usize::from(*count)) {
                    let at = 2650 + 5 * usize::from(pair[0]);
                    bytes[at..at + 5].copy_from_slice(&pair[1..]);
                }
            }),
            [0x00, 0xB2, profile, ..] => {
                self.in_use = usize::from(*profile);
                self.load(self.in_use);
            }
            [0x00, 0x02, 0x01, file @ 0x80..=0x84, ..] => {
                self.profiles[usize::from(file - 0x80)] = vec![0xFF; IMAGE_LEN];
                self.erased += 1;
                self.writing = true;
                self.say(&[0x02, 0x00]);
            }
            [0x00, 0xB1, _, ..] => {
                self.writing = false;
                self.say(&[0xB1, 0x00]);
            }
            _ => self.unknown.push(report.to_vec()),
        }
        Ok(())
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.check()?;
        self.takes(report);
        match report {
            [0x00, 0x40, count, entries @ ..] if report.len() == 645 && *count <= 91 && self.direct => {
                for entry in entries.chunks_exact(4).take(usize::from(*count)) {
                    self.keys.insert(entry[0], Rgb::new(entry[1], entry[2], entry[3]));
                }
                self.frames_shown += 1;
            }
            [0x00, 0x1F, 0x81, screen @ ..] if report.len() == 645 => {
                let mut shown = [0; SCREEN_LEN];
                shown.copy_from_slice(&screen[..SCREEN_LEN]);
                self.screen = Some(shown);
                self.screens_shown += 1;
            }
            [0x00, 0x38, 0x61, 68, layer @ (0 | 2), entries @ ..] => self.set_keys(&[0x61, *layer], entries),
            [0x00, 0x38, setting @ (0x62 | 0x65), 68, entries @ ..] => self.set_keys(&[*setting], entries),
            [0x00, 0x36, layer @ 0..=2, count, entries @ ..] => {
                let at = [80, 580, 1660][usize::from(*layer)];
                self.change_ram(|bytes| {
                    for entry in entries.chunks_exact(6).take(usize::from(*count)) {
                        let at = at + 5 * slot_of(entry[0]);
                        bytes[at..at + 5].copy_from_slice(&entry[1..]);
                    }
                });
            }
            [0x00, 0xB6, layer @ 0..=2, count, entries @ ..] => {
                let at = [80, 580, 1660][usize::from(*layer)];
                self.answer = vec![0xB6, 0, *layer, *count];
                for entry in entries.chunks_exact(6).take(usize::from(*count)) {
                    let at = at + 5 * slot_of(entry[0]);
                    self.answer.push(entry[0]);
                    self.answer.extend(&self.ram.as_bytes()[at..at + 5]);
                }
            }
            [0x00, 0x83, 0x01, file @ 0x80..=0x84, low, high, offset @ ..] => {
                let size = usize::from(u16::from_le_bytes([*low, *high]));
                let offset = usize::from(u16::from_le_bytes([offset[0], offset[1]]));
                self.answer = vec![0x83, 0];
                self.answer
                    .extend(&self.profiles[usize::from(file - 0x80)][offset..offset + size]);
            }
            [0x00, 0x03, 0x01, file @ 0x80..=0x84, low, high, data @ ..] => {
                let size = usize::from(u16::from_le_bytes([*low, *high]));
                let offset = usize::from(u16::from_le_bytes([data[0], data[1]]));
                if self.lose_part.is_some_and(|part| part * 500 == offset) {
                    self.lose_part = None;
                    return Ok(());
                }
                self.profiles[usize::from(file - 0x80)][offset..offset + size].copy_from_slice(&data[4..4 + size]);
            }
            _ => self.unknown.push(report.to_vec()),
        }
        Ok(())
    }

    fn read_feature(&mut self, _report_id: u8) -> Result<Vec<u8>, TransportError> {
        self.check()?;
        let mut answer = if self.stale_answers > 0 {
            self.stale_answers -= 1;
            vec![0x40, 0x00]
        } else {
            self.answer.clone()
        };
        answer.resize(644, 0);
        Ok(answer)
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        self.check()?;
        Ok(self.inbox.pop_front())
    }
}

/// One simulated keyboard with several handles, as the threads and programs that talk to it at
/// the same time have.
#[derive(Clone)]
pub struct SharedApex(Arc<Mutex<SimulatedApex>>);

impl SharedApex {
    pub fn new(keyboard: SimulatedApex) -> Self {
        Self(Arc::new(Mutex::new(keyboard)))
    }

    pub fn get(&self) -> MutexGuard<'_, SimulatedApex> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Transport for SharedApex {
    fn can_write(&self, report_id: u8) -> bool {
        self.get().can_write(report_id)
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.get().write(report)
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.get().send_feature(report)
    }

    fn read_feature(&mut self, report_id: u8) -> Result<Vec<u8>, TransportError> {
        self.get().read_feature(report_id)
    }

    fn read(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        self.get().read(timeout)
    }
}

/// Where a key is in the lists of a profile.
fn slot_of(usage: u8) -> usize {
    crate::steelseries_apex::keys::slot_of(usage).expect("a key this keyboard has")
}
