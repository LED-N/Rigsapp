//! A frame shared by several makers (Pwnage, the first MCHOSE A5, Glorious's wireless mice): a
//! 64-byte feature report, `[0, 0, target, length, page, command, data…]`. A command reads with
//! its high bit set, and the mouse answers with the same frame, its state first.

use std::thread::sleep;
use std::time::Duration;

use super::{is_silence, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::transport::Transport;

const FRAME: usize = 64;
pub(super) const READS: u8 = 0x80;
const DONE: u8 = 0xA1;
const ASLEEP: u8 = 2;
/// The same, from the ones that answer through their receiver.
const FAR_ASLEEP: u8 = 0xA4;
/// The mouse, not its receiver.
const MOUSE: u8 = 2;
/// Where the data starts.
pub(super) const DATA: usize = 6;
const BATTERY: u8 = 3;

/// A place: the page and the command that writes.
pub(super) const fn paged(page: u8, command: u8) -> u32 {
    (page as u32) << 8 | command as u32
}

/// The page and the command of a place.
pub(super) const fn split(place: u32) -> (u8, u8) {
    let [.., page, command] = place.to_be_bytes();
    (page, command)
}

pub struct Frames<T: Transport> {
    transport: T,
    /// Between two looks at the answer.
    pub(super) settle: Duration,
}

impl<T: Transport> Frames<T> {
    pub fn new(transport: T, settle: Duration) -> Self {
        Self { transport, settle }
    }

    /// The answer, whole. `length` is what the frame says of its data.
    pub(super) fn ask(&mut self, page: u8, command: u8, length: u8, data: &[u8]) -> Result<Vec<u8>, Error> {
        let mut last = silence();
        for _ in 0..4 {
            match self.ask_once(page, command, length, data) {
                Ok(Some(answer)) => return Ok(answer),
                Ok(None) => last = Error::Refused(format!("the mouse refuses command {page}, {command}")),
                Err(error) if is_silence(&error) => last = error,
                Err(error) => return Err(error),
            }
        }
        Err(last)
    }

    /// `None`: the mouse refuses.
    pub(super) fn ask_once(
        &mut self,
        page: u8,
        command: u8,
        length: u8,
        data: &[u8],
    ) -> Result<Option<Vec<u8>>, Error> {
        let mut report = [0; 1 + FRAME];
        report[3..7].copy_from_slice(&[MOUSE, length, page, command]);
        report[1 + DATA..1 + DATA + data.len()].copy_from_slice(data);
        self.transport.send_feature(&report)?;
        for _ in 0..15 {
            sleep(self.settle);
            let mut answer = self.transport.read_feature(0)?;
            if answer.len() > FRAME {
                answer.remove(0);
            }
            if answer.len() < FRAME || answer[4..6] != [page, command] {
                continue;
            }
            match answer[0] {
                DONE => return Ok(Some(answer)),
                ASLEEP | FAR_ASLEEP => return Err(silence()),
                code if code > DONE => return Ok(None),
                _ => {}
            }
        }
        Err(silence())
    }

    pub(super) fn battery(&mut self) -> Result<BatteryStatus, Error> {
        let answer = self.ask(0, BATTERY | READS, 2, &[])?;
        let (charging, percent) = (answer[DATA], answer[DATA + 1]);
        Ok(BatteryStatus {
            feature: 0,
            level: if percent <= 100 {
                BatteryLevel::Percent(percent)
            } else {
                BatteryLevel::Unknown
            },
            charging: if charging == 1 {
                Charging::Charging
            } else {
                Charging::Discharging
            },
            raw: [charging, percent, 0, 0],
        })
    }
}

#[cfg(test)]
pub(super) mod held {
    //! A mouse that keeps what it is given at each place, after the profile when it has one.

    use std::collections::BTreeMap;

    use super::{DATA, DONE, READS};

    #[derive(Default)]
    pub struct Held {
        pub places: BTreeMap<(u8, u8), Vec<u8>>,
        /// These have no profile before their data.
        pub bare: Vec<(u8, u8)>,
        /// The length and the first bytes of every frame that changed something.
        pub written: Vec<Vec<u8>>,
    }

    pub fn answer(held: &mut Held, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), &report[..4]), (65, &[0, 0, 0, 2][..]));
        let mut reply = report[1..].to_vec();
        let key = (reply[4], reply[5] & !READS);
        let Some(bytes) = held.places.get_mut(&key) else {
            // It does not know this command.
            reply[0] = 0xA2;
            return Some(reply);
        };
        let start = DATA + usize::from(!held.bare.contains(&key));
        let there = start..start + bytes.len();
        if reply[5] & READS == 0 {
            bytes.copy_from_slice(&reply[there]);
            held.written.push(reply[3..12].to_vec());
        } else {
            reply[there].copy_from_slice(bytes);
        }
        reply[0] = DONE;
        Some(reply)
    }
}
