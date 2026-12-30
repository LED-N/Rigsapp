//! Corsair Hydro Platinum status query. This adapter cannot initialise, change
//! cooling settings or send lighting data. Only the exact H100i interface.
//! Field locations checked against liquidctl's hydro_platinum protocol.

mod board;
mod control;
mod inside;
mod lights;

pub use board::{look_at_helper_light, try_helper_light_pins};
pub use control::{HelperState, Look, Machine, Pc};
pub use inside::{Inside, inside};
pub use lights::{Lamp, Moment, Shown};

use crate::{Error, vendor};
use rigsapp_hid::{
    Transport,
    hid_transport::{CollectionSpec, HidTransport},
    listing::{Collection, HidList, Wanted},
};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Reading {
    pub liquid_c: f32,
    pub rpm: [u16; 3],
    pub duty: [u8; 3],
}

pub fn supported(c: &Collection) -> bool {
    (c.vendor_id, c.product_id, c.usage_page, c.usage, c.interface_number) == (0x1b1c, 0x0c18, 0xff00, 1, 0)
}

fn checksum(payload: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &byte in payload {
        crc ^= byte;
        for _ in 0..8 {
            crc = if crc & 128 == 0 { crc << 1 } else { (crc << 1) ^ 7 };
        }
    }
    crc
}

fn status_request(sequence: u8) -> [u8; 65] {
    // Windows prepends a zero report ID. The device payload is 64 bytes.
    let mut report = [0; 65];
    report[1] = 0x3f;
    report[2] = (1 + sequence % 31) << 3;
    report[3] = 0xff;
    report[64] = checksum(&report[2..64]);
    report
}

fn decode(data: &[u8]) -> Option<Reading> {
    let d = match data {
        [0, rest @ ..] if rest.len() == 64 => rest,
        _ if data.len() == 64 => data,
        _ => return None,
    };
    if checksum(&d[1..]) != 0 || d.iter().all(|v| *v == 0) {
        return None;
    }
    let liquid_c = f32::from(d[8]) + f32::from(d[7]) / 255.;
    let rpm = [14, 21, 28].map(|i| u16::from_le_bytes([d[i + 1], d[i + 2]]));
    let duty = [14, 21, 28].map(|i| ((u16::from(d[i]) * 100 + 127) / 255) as u8);
    if liquid_c > 110.0 || rpm.iter().any(|&v| v > 16000) {
        return None;
    }
    Some(Reading { liquid_c, rpm, duty })
}

fn query(transport: &mut impl Transport, seq: u8) -> Result<Reading, Error> {
    transport.write(&status_request(seq))?;
    let data = transport
        .read(Duration::from_millis(800))?
        .ok_or("cooler did not answer")?;
    decode(&data).ok_or_else(|| "invalid cooler status".into())
}

pub fn read() -> Result<Vec<Reading>, Error> {
    static SEQ: AtomicU8 = AtomicU8::new(0);
    let list = HidList::of([Wanted::product(0x1b1c, 0x0c18)])?;
    if !list.collections().any(supported) {
        return Ok(vec![]);
    }
    if vendor::running_vendor_app(0x1b1c)?.is_some() {
        return Err("iCUE is using the cooler".into());
    }
    let mut readings = Vec::new();
    for group in list.groups() {
        let mut matched = group.collections().filter(|c| supported(c));
        let Some(c) = matched.next() else { continue };
        if matched.next().is_some() {
            continue;
        }
        let _turn = rigsapp_hid::coolers::turn().map_err(|error| Error::from(error.to_string()))?;
        let mut io = HidTransport::open(&[CollectionSpec {
            path: &c.path,
            output_report_ids: &[0],
        }])?;
        readings.push(query(&mut io, SEQ.fetch_add(1, Ordering::Relaxed))?);
    }
    Ok(readings)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_status_requests_and_valid_sensor_frames() {
        assert_eq!(checksum(b"123456789"), 0xf4);
        for sequence in 0..=255 {
            let frame = status_request(sequence);
            assert_eq!(frame[3], 0xff);
            assert_eq!(frame[2] & 7, 0);
            assert!(frame[4..64].iter().all(|v| *v == 0));
            assert_eq!(checksum(&frame[2..]), 0);
        }
        let mut response = [0u8; 65];
        response[9] = 31;
        response[8] = 128;
        response[30..32].copy_from_slice(&2432u16.to_le_bytes());
        response[64] = checksum(&response[2..64]);
        let reading = decode(&response).unwrap();
        assert_eq!(reading.rpm, [0, 0, 2432]);
        assert!((reading.liquid_c - 31.5).abs() < 0.01);
        response[11] ^= 1;
        assert!(decode(&response).is_none());
        assert!(decode(&response[..30]).is_none());
    }
}
