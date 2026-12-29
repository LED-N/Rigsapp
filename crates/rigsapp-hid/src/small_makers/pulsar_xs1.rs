//! Pulsar's mice on the XS-1 chip (X2A v3, X3 M) and the receivers of some CrazyLight: one feature
//! report per setting, sealed by the sum of its bytes. Rigsapp knows neither how to change their
//! report rate nor their buttons: nobody described it.

use std::thread::sleep;
use std::time::Duration;

use super::field::Field;
use super::{Layout, Link, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const USAGE: (u16, u16) = (0xFFFF, 1);
const MODELS: [(u16, &str); 6] = [
    (0x3404, "X2A v3"),
    (0x3409, "X3"),
    (0x3410, "X3"),
    (0x5402, "X3 M"),
    (0x5403, "X3"),
    (0x5406, "CrazyLight"),
];

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == super::compx::PULSAR && MODELS.iter().any(|(known, _)| *known == product)
}

const LEN: usize = 64;
/// Where the value of a setting starts, in what is asked and in what is answered.
const VALUE: usize = 7;
const READS: u8 = 0x80;

/// The page, the command and how many bytes it says it has. Then what comes before the value.
const fn place(page: u8, command: u8, size: u8, more: u8) -> u32 {
    u32::from_be_bytes([more, page, command, size])
}
const DPI: u32 = place(5, 2, 5, 0);
const MOTION: u32 = place(7, 5, 2, 0);
const RIPPLE: u32 = place(7, 3, 2, 0);
const SNAP: u32 = place(7, 4, 2, 0);
const LIFT: u32 = place(7, 2, 3, 2);
const DEBOUNCE: u32 = place(4, 3, 3, 0);
/// All that is ever written.
const WRITTEN: [u32; 6] = [DPI, MOTION, RIPPLE, SNAP, LIFT, DEBOUNCE];
const BATTERY: [u8; 3] = [8, 0x81, 1];

pub struct Xs1<T: Transport> {
    transport: T,
    settle: Duration,
}

impl<T: Transport> Xs1<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            settle: Duration::from_millis(25),
        }
    }

    fn send(&mut self, payload: &[u8]) -> Result<(), Error> {
        let mut report = [0; 1 + LEN];
        let frame = &mut report[1..];
        frame[1..=payload.len()].copy_from_slice(payload);
        let sum = sum(&frame[..LEN - 2]);
        frame[LEN - 2..].copy_from_slice(&sum.to_le_bytes());
        self.transport.send_feature(&report)?;
        sleep(self.settle);
        Ok(())
    }

    fn ask(&mut self, command: [u8; 3]) -> Result<Vec<u8>, Error> {
        self.send(&command)?;
        for _ in 0..5 {
            let mut answer = self.transport.read_feature(0)?;
            if answer.len() > LEN {
                answer.remove(0);
            }
            if answer.len() == LEN && answer[1..3] == command[..2] {
                return Ok(answer);
            }
            sleep(self.settle);
        }
        Err(silence())
    }
}

fn sum(bytes: &[u8]) -> u16 {
    bytes.iter().map(|byte| u16::from(*byte)).sum()
}

impl<T: Transport + Send> Link for Xs1<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        let [more, page, command, size] = place.to_be_bytes();
        let answer = self.ask([page, command | READS, size])?;
        let from = VALUE + usize::from(more != 0);
        Ok(answer[from..from + len].to_vec())
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        if !WRITTEN.contains(&place) {
            return Err(Error::Refused("this command is never sent to this mouse".to_owned()));
        }
        let [more, page, command, size] = place.to_be_bytes();
        let mut payload = vec![page, command, size, 0, 0, 1];
        if more != 0 {
            payload.push(more);
        }
        payload.extend(bytes);
        self.send(&payload)
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let percent = self.ask(BATTERY)?[6];
        Ok((percent <= 100).then_some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(percent),
            // It does not say more.
            charging: Charging::Discharging,
            raw: [percent, 0, 0, 0],
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: Xs1<T>, product: u16) -> Result<SmallMouse, Error> {
    let (_, name) = MODELS
        .iter()
        .find(|(known, _)| *known == product)
        .ok_or_else(|| Error::Refused(format!("an unknown Pulsar model, {product:04X}")))?;
    link.battery()?;
    let mut fields = vec![Field::new(
        super::DPI,
        OptionKind::Range {
            min: 50,
            max: 26_000,
            step: 10,
        },
        (DPI, 4),
        |bytes| Some(u16::from_le_bytes([bytes[0], bytes[1]]).into()).filter(|dpi| *dpi > 0),
        |bytes, dpi| {
            let dpi = u16::try_from(dpi).ok()?.to_le_bytes();
            bytes[..2].copy_from_slice(&dpi);
            bytes[2..].copy_from_slice(&dpi);
            Some(())
        },
    )];
    fields.push(Field::codes("lift-off-mm", (LIFT, 1), 0, &[(7, 7), (10, 10), (20, 20)]));
    fields.push(Field::switch("motion-sync", (MOTION, 1), 0));
    fields.push(Field::switch("angle-snapping", (SNAP, 1), 0));
    fields.push(Field::switch("ripple-control", (RIPPLE, 1), 0));
    fields.push(Field::range("debounce", (DEBOUNCE, 1), 0, (0, 15, 1), 1));
    let layout = Layout {
        maker: "Pulsar",
        name: (*name).to_owned(),
        fields,
        has_battery: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

#[cfg(test)]
mod tests {
    use super::super::number_of;
    use super::*;
    use crate::fake::Answering;
    use std::collections::HashMap;

    fn answer(mouse: &mut HashMap<[u8; 2], Vec<u8>>, report: &[u8]) -> Option<Vec<u8>> {
        let frame = &report[1..];
        assert_eq!((report[0], frame.len()), (0, LEN));
        assert_eq!(frame[62..], sum(&frame[..62]).to_le_bytes());
        let key = [frame[1], frame[2] & !READS];
        if frame[2] & READS == 0 {
            assert_eq!(frame[4..7], [0, 0, 1]);
            let len = mouse[&key].len();
            mouse.insert(key, frame[VALUE..VALUE + len].to_vec());
            return None;
        }
        let mut reply = vec![0; LEN];
        reply[1..3].copy_from_slice(&frame[1..3]);
        let from = if key == [8, 1] { 6 } else { VALUE };
        reply[from..from + mouse[&key].len()].copy_from_slice(&mouse[&key]);
        Some(reply)
    }

    #[test]
    fn an_xs1_mouse_is_read_and_changed() {
        let state = [
            ([8, 1], vec![73]),
            ([5, 2], vec![0x20, 3, 0x20, 3]),
            ([7, 5], vec![1]),
            ([7, 3], vec![0]),
            ([7, 4], vec![0]),
            ([7, 2], vec![2, 10]),
            ([4, 3], vec![2]),
        ];
        let fake = Answering::new(HashMap::from(state), answer);
        let mut link = Xs1::new(fake.clone());
        link.settle = Duration::ZERO;
        let mut mouse = connect(link, 0x3404).unwrap();
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(73));
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [("dpi", 800), ("lift-off-mm", 10), ("motion-sync", 1), ("debounce", 2)] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        mouse.set_option("dpi", 1600.into()).unwrap();
        mouse.set_option("lift-off-mm", 7.into()).unwrap();
        mouse.set_option("debounce", 4.into()).unwrap();
        let state = fake.state();
        assert_eq!(state[&[5, 2]], [0x40, 6, 0x40, 6]);
        assert_eq!(
            (state[&[7, 2]].as_slice(), state[&[4, 3]].as_slice()),
            (&[2, 7][..], &[4][..])
        );
    }
}
