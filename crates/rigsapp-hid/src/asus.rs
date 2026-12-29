//! What ASUS' ROG and TUF devices share: each request is answered by a report that starts the
//! same way, or by `FF AA` when it is refused; and the ROG Omni receiver, which gives each device
//! paired with it a report number of its own.
//!
//! Written from the documentation of G-Helper (GPL), OpenMouse (AGPL), OpenRGB (GPL) and
//! libratbag (MIT): facts only, no code. Tried on simulated devices only.

use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::logitech_hidpp20::Error;
use crate::small_makers::silence;
use crate::transport::Transport;

pub const ASUS: u16 = 0x0B05;
/// The ROG Omni receiver, for a mouse and a keyboard.
pub const OMNI: u16 = 0x1ACE;
/// Where the receiver itself listens; its devices are on other collections.
pub const OMNI_PAGE: u16 = 0xFF02;
pub const OMNI_REPORT: u8 = 1;
/// The reports of the keyboard and of the mouse paired with a receiver.
pub const OMNI_KEYBOARD: u8 = 2;
pub const OMNI_MOUSE: u8 = 3;

const ANSWER: Duration = Duration::from_millis(500);
/// Before a refused request is sent once more.
const AGAIN: Duration = Duration::from_millis(40);
const REFUSED: [u8; 2] = [0xFF, 0xAA];

/// One of these devices, by the reports it listens to.
pub struct Channel<T: Transport> {
    transport: T,
    report: u8,
    /// Without the report's number.
    len: usize,
    /// The only requests ever sent: never the firmware, a reset or the pairing.
    allowed: fn(&[u8]) -> bool,
    waits: bool,
}

impl<T: Transport> Channel<T> {
    pub fn new(transport: T, report: u8, allowed: fn(&[u8]) -> bool) -> Self {
        Self {
            transport,
            report,
            len: if report == 0 { 64 } else { 63 },
            allowed,
            waits: true,
        }
    }

    /// For reports of another length, their number not counted.
    #[must_use]
    pub fn of_len(mut self, len: usize) -> Self {
        self.len = len;
        self
    }

    /// Sends this to a device that never answers.
    pub fn tell(&mut self, request: &[u8]) -> Result<(), Error> {
        self.check(request)?;
        let mut sent = vec![self.report];
        sent.extend(request);
        sent.resize(self.len + 1, 0);
        Ok(self.transport.write(&sent)?)
    }

    fn check(&self, request: &[u8]) -> Result<(), Error> {
        if (self.allowed)(request) && request.len() <= self.len {
            Ok(())
        } else {
            Err(Error::Refused("this command is never sent to this device".to_owned()))
        }
    }

    #[cfg(test)]
    pub fn without_waiting(mut self) -> Self {
        self.waits = false;
        self
    }

    /// The answer, which repeats the first `same` bytes of the request. [`Error::Refused`]: the
    /// device does not know it, or sleeps behind its receiver.
    pub fn ask(&mut self, request: &[u8], same: usize) -> Result<Vec<u8>, Error> {
        self.check(request)?;
        exchange(&mut self.transport, (self.report, self.len), request, same, self.waits)
    }

    /// What the receiver says of the devices paired with it: their numbers and reports.
    pub fn paired(&mut self) -> Result<Vec<(u16, u8)>, Error> {
        let answer = exchange(&mut self.transport, (OMNI_REPORT, 63), &[0xA0, 0x00], 1, self.waits)?;
        let count = usize::from(answer.get(2).copied().unwrap_or(0));
        let slots = answer.get(4..).unwrap_or_default().chunks_exact(4).take(count);
        Ok(slots
            .map(|slot| (u16::from_le_bytes([slot[0], slot[1]]), slot[2]))
            .collect())
    }
}

/// Windows gives whole reports, so what the callers look for is always there.
const SHORTEST: usize = 16;

fn exchange(
    transport: &mut impl Transport,
    (report, len): (u8, usize),
    request: &[u8],
    same: usize,
    waits: bool,
) -> Result<Vec<u8>, Error> {
    let mut sent = vec![report];
    sent.extend(request);
    sent.resize(len + 1, 0);
    let mut why = silence();
    for attempt in 0..2 {
        if attempt > 0 && waits {
            sleep(AGAIN);
        }
        while transport.read(Duration::ZERO)?.is_some() {}
        transport.write(&sent)?;
        let end = Instant::now() + ANSWER;
        why = loop {
            let Some(answer) = transport.read(end.saturating_duration_since(Instant::now()))? else {
                break silence();
            };
            // A collection without numbers gives its reports without one.
            let answer = match report {
                0 => answer.as_slice(),
                _ => match answer.split_first() {
                    Some((number, rest)) if *number == report => rest,
                    _ => continue,
                },
            };
            if answer.starts_with(&REFUSED) {
                break Error::Refused("the device refused this request".to_owned());
            }
            if answer.starts_with(&request[..same]) {
                if answer.len() < SHORTEST {
                    break Error::Malformed("answer too short");
                }
                return Ok(answer.to_vec());
            }
        };
    }
    Err(why)
}
