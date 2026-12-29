//! Optional, transient motor output only. Layouts checked against the public
//! input/output formats in SDL hidapi and Linux hid-playstation. No LED, audio
//! mixing, microphone, adaptive-trigger, pairing or persistent commands.
use super::Bus;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Wire {
    Ds4Usb,
    Ds4Bt,
    DualSenseUsb,
    DualSenseBt,
}

fn checksum(prefix: u8, data: &[u8]) -> u32 {
    let mut hash = crc32fast::Hasher::new();
    hash.update(&[prefix]);
    hash.update(data);
    hash.finalize()
}

impl Wire {
    /// Require a full input report from the expected physical bus. A simple BT
    /// report remains usable as input but does not enable writes.
    pub(super) fn detect(bus: Bus, pid: u16, report: &[u8]) -> Option<Self> {
        match (bus, pid, *report.first()?, report.len()) {
            (Bus::Usb, 0x05c4 | 0x09cc, 1, 64) => Some(Self::Ds4Usb),
            (Bus::Usb, 0x0ce6 | 0x0df2, 1, 64) => Some(Self::DualSenseUsb),
            (Bus::Bluetooth, pid, id, 78) if checksum(0xa1, &report[..74]).to_le_bytes() == report[74..] => {
                match (pid, id) {
                    (0x05c4 | 0x09cc, 0x11) => Some(Self::Ds4Bt),
                    (0x0ce6 | 0x0df2, 0x31) => Some(Self::DualSenseBt),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    #[cfg(windows)]
    pub(super) fn report_id(self) -> u8 {
        self.report(0, 0)[0]
    }

    fn sizes(self) -> &'static [u16] {
        match self {
            Self::Ds4Usb => &[32],
            Self::DualSenseUsb => &[48, 63],
            Self::Ds4Bt | Self::DualSenseBt => &[78],
        }
    }

    /// The virtual pad encodes the low-frequency motor in the low byte.
    fn report(self, motors: u16, sequence: u8) -> [u8; 78] {
        let [left, right] = motors.to_le_bytes();
        let mut bytes = [0; 78];
        match self {
            Self::Ds4Usb => bytes[..6].copy_from_slice(&[0x05, 1, 0, 0, right, left]),
            Self::Ds4Bt => bytes[..8].copy_from_slice(&[0x11, 0xc0, 0, 1, 0, 0, right, left]),
            Self::DualSenseUsb | Self::DualSenseBt => {
                // Older firmware's compatible vibration mode. Disable emulation
                // again on release, so normal audio haptics can resume.
                let start = if self == Self::DualSenseUsb {
                    bytes[0] = 2;
                    1
                } else {
                    bytes[..3].copy_from_slice(&[0x31, (sequence & 15) << 4, 0x10]);
                    3
                };
                if motors != 0 {
                    bytes[start] = 3;
                    bytes[start + 2] = right / 2;
                    bytes[start + 3] = left / 2;
                }
            }
        }
        if matches!(self, Self::Ds4Bt | Self::DualSenseBt) {
            let trailer = checksum(0xa2, &bytes[..74]);
            bytes[74..].copy_from_slice(&trailer.to_le_bytes());
        }
        bytes
    }
}

#[cfg(windows)]
pub(super) use output::Motors;

#[cfg(windows)]
mod output {
    use super::Wire;
    use crate::hid_file::HidFile;
    use std::{
        io,
        sync::{
            Arc,
            atomic::{AtomicU16, Ordering},
            mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
        },
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    };

    // A single pending wakeup and only the latest motor state. A blocked radio
    // must not stall the input poll or queue obsolete effects after reconnection.
    pub(crate) struct Motors {
        value: Arc<AtomicU16>,
        tx: Option<SyncSender<()>>,
        thread: Option<JoinHandle<()>>,
        refreshed: Instant,
    }

    impl Motors {
        pub(crate) fn start(path: &str, pid: u16, wire: Wire) -> io::Result<Self> {
            let path = path.to_owned();
            let value = Arc::new(AtomicU16::new(0));
            let (tx, rx) = mpsc::sync_channel(1);
            let current = Arc::clone(&value);
            let thread = thread::Builder::new()
                .name("Sony gamepad motors".into())
                .spawn(move || {
                    let _ = run(&path, pid, wire, rx, &current);
                })?;
            Ok(Self {
                value,
                tx: Some(tx),
                thread: Some(thread),
                refreshed: Instant::now(),
            })
        }
        pub(crate) fn stopped(&self) -> bool {
            self.thread.as_ref().is_none_or(JoinHandle::is_finished)
        }
        pub(crate) fn update(&mut self, next: u16) {
            let prior = self.value.swap(next, Ordering::AcqRel);
            if prior != next || (next != 0 && self.refreshed.elapsed() >= Duration::from_millis(250)) {
                if let Some(tx) = &self.tx {
                    let _ = tx.try_send(());
                }
                self.refreshed = Instant::now();
            }
        }
    }

    impl Drop for Motors {
        fn drop(&mut self) {
            self.value.store(0, Ordering::Release);
            self.tx.take();
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn run(path: &str, pid: u16, wire: Wire, rx: Receiver<()>, value: &AtomicU16) -> io::Result<()> {
        if !crate::gamepad::physical(path) {
            return Err(io::Error::other("no physical device"));
        }
        let (mut file, len) = HidFile::gamepad_output(path, (0x054c, pid), wire.sizes())?;
        let mut seq = 0_u8;
        let mut send = |motors| {
            let data = wire.report(motors, seq);
            seq = seq.wrapping_add(1);
            file.write_with_timeout(&data[..len], Duration::from_millis(35))
        };
        let mut last = 0;
        let mut last_write = None::<Instant>;
        loop {
            let signal = if last == 0 {
                rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                rx.recv_timeout(Duration::from_millis(650))
            };
            let next = if signal.is_ok() {
                value.load(Ordering::Acquire)
            } else {
                0
            };
            let elapsed = last_write.map_or(Duration::MAX, |then| then.elapsed());
            if next != last || (next != 0 && elapsed >= Duration::from_secs(2)) {
                // Coalesce rapid changes. Always let a stop through immediately.
                if next != 0 && elapsed < Duration::from_millis(16) {
                    thread::sleep(Duration::from_millis(16) - elapsed);
                }
                let motors = if next == 0 { 0 } else { value.load(Ordering::Acquire) };
                if motors != last || motors != 0 {
                    if let Err(e) = send(motors) {
                        let _ = send(0);
                        return Err(e);
                    }
                    last = motors;
                    last_write = Some(Instant::now());
                }
            }
            if signal == Err(RecvTimeoutError::Disconnected) {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_full_packet_on_the_correct_bus_enables_feedback() {
        let mut usb = [0; 64];
        usb[0] = 1;
        assert_eq!(Wire::detect(Bus::Usb, 0x09cc, &usb), Some(Wire::Ds4Usb));
        assert_eq!(Wire::detect(Bus::Usb, 0x0df2, &usb), Some(Wire::DualSenseUsb));
        assert!(Wire::detect(Bus::Bluetooth, 0x09cc, &usb).is_none());
        assert!(Wire::detect(Bus::Usb, 0x5555, &usb).is_none());
        let mut bt = [0; 78];
        bt[0] = 0x31;
        bt[74..].copy_from_slice(&0x1c9c519d_u32.to_le_bytes());
        assert_eq!(Wire::detect(Bus::Bluetooth, 0x0ce6, &bt), Some(Wire::DualSenseBt));
        assert!(Wire::detect(Bus::Bluetooth, 0x0ce6, &bt[..10]).is_none());
        assert!(Wire::detect(Bus::Bluetooth, 0x05c4, &bt).is_none());
        bt[4] = 1;
        assert!(Wire::detect(Bus::Bluetooth, 0x0ce6, &bt).is_none());
        bt[0] = 0x11;
        bt[4] = 0;
        bt[74..].copy_from_slice(&0x990118ac_u32.to_le_bytes());
        assert_eq!(Wire::detect(Bus::Bluetooth, 0x05c4, &bt), Some(Wire::Ds4Bt));
    }
    #[test]
    fn motor_reports_match_usb_layout_and_independent_bluetooth_crc_vectors() {
        let motors = 0xaa44;
        let ps4 = Wire::Ds4Usb.report(motors, 0);
        assert_eq!(&ps4[..6], &[5, 1, 0, 0, 0xaa, 0x44]);
        assert!(ps4[6..].iter().all(|v| *v == 0));
        let ps5 = Wire::DualSenseUsb.report(motors, 0);
        assert_eq!(&ps5[..5], &[2, 3, 0, 0x55, 0x22]);
        assert!(ps5[5..].iter().all(|v| *v == 0));
        assert_eq!(&Wire::Ds4Bt.report(motors, 0)[74..], &0x33daf4a8_u32.to_le_bytes());
        assert_eq!(
            &Wire::DualSenseBt.report(motors, 15)[74..],
            &0x4b0795bb_u32.to_le_bytes()
        );
        assert_eq!(Wire::DualSenseBt.report(motors, 16)[1], 0);
        assert!(Wire::DualSenseUsb.report(0, 0)[1..].iter().all(|v| *v == 0));
        assert_eq!(Wire::Ds4Usb.sizes(), [32]);
        assert_eq!(Wire::DualSenseUsb.sizes(), [48, 63]);
    }
}
