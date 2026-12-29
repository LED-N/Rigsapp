//! Corsair mice, pads and headsets of before Bragi, which Rigsapp leads the same way: they have
//! no property to ask for, so what they are set to is not known until the user says it.
//!
//! The mice and pads take the packets of the older keyboards
//! ([`corsair_nxp`](crate::corsair_nxp)), and answer nothing to these:
//!
//! ```text
//! 07 04 02                            a program leads the device; 07 04 01 gives it back
//! 07 05 02 00 01                      and its lights (03, 04: a stand, a pad)
//! 07 22 nn 01 + nn × (zone, R, G, B)  colours; of a pad: 07 22 14 00 + each (R, G, B)
//! 07 13 D1 00 00 xx xx yy yy R G B    the DPI of its first step
//! 07 13 02 00 01                      the step in use
//! 07 13 03 00 hh                      lift-off; 07 13 04 00 0|1: angle snapping
//! 07 40 nn 00 + nn × (button, how)    how: C0 does its own work, 40 only tells the program
//! ```
//!
//! They tell their buttons on another collection: `03 b1 b2 b3 b4`, a bit per button.
//!
//! The headsets, on the collection of their microphone's lights:
//!
//! ```text
//! C8 01|00                            a program leads the headset, or gives it back
//! C9 64, C9 66                        how it is: 64 .. level state; its firmware
//! CB nn + nn × (light's part, value)  colours
//! CA 05 00|01                         its own voice on or off, then how loud:
//! FF 0B 00 FF 04 0E 01 05 01 04 00 v  (a feature report)
//! ```
//!
//! Nothing of this is stored in the device. The report rate is left out: changing it restarts it.
//! Written from documentation (OpenLinkHub, OpenRGB; no code was copied). Never tried.

use std::time::{Duration, Instant};

use super::events::Heard;
use super::keys::BUTTONS;
use super::models::{Feature, Model, Parts, Role};
use super::{Bragi, Dialect};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::transport::Transport;

const PACKET_LEN: usize = 64;
const HEADSET_LEN: usize = 32;
/// Of the only feature report a headset is sent.
const VOICE_LEN: usize = 64;

const WRITE: u8 = 0x07;
const LEAD: u8 = 0x04;
const LIGHTS: u8 = 0x05;
const SENSOR: u8 = 0x13;
const COLOURS: u8 = 0x22;
const QUICK: u8 = 0x30;
const ROLES: u8 = 0x40;
const OWN: u8 = 0xC0;
const TOLD: u8 = 0x40;
/// The report ID of the buttons.
const PRESSED: u8 = 0x03;
/// Of colours without zones.
const TRIPLES: u8 = 0x14;

pub(super) const HEADSET_REPORTS: [u8; 5] = [MODE, ASK, OWN_VOICE, PAINT, VOICE_LEVEL];
const MODE: u8 = 0xC8;
const ASK: u8 = 0xC9;
const OWN_VOICE: u8 = 0xCA;
const PAINT: u8 = 0xCB;
const VOICE_LEVEL: u8 = 0xFF;
const STATE: u8 = 0x64;
const FIRMWARE: u8 = 0x66;
/// What a light's part is called: red, green, blue of the left, then of the right.
const PARTS: [u8; 6] = [0x1C, 0x16, 0x17, 0x1D, 0x18, 0x19];

/// How a colour is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Paint {
    /// Each with the number of its zone.
    Zones(&'static [u8]),
    /// One after the other.
    Triples,
    /// By the names of [`PARTS`].
    Headset,
}

/// Whether Rigsapp may send this packet, without its report ID when it is 0.
fn allowed(packet: &[u8]) -> bool {
    match *packet {
        [WRITE, LEAD, 1 | 2] | [WRITE, LIGHTS, 2, 0, 1 | 3 | 4] => true,
        [WRITE, SENSOR, 0xD1, 0, 0, _, _, _, _, _, _, _] | [WRITE, SENSOR, 2, 0, 1] => true,
        [WRITE, SENSOR, 3, 0 | 1, 2..=6] | [WRITE, SENSOR, 4, 0, 0 | 1] => true,
        [WRITE, SENSOR, 0x20, 0, 1..=4] | [WRITE, QUICK, 0, 0, 1 | 2] => true,
        [WRITE, COLOURS, count, 1, ref zones @ ..] => zones.len() == usize::from(count) * 4,
        [WRITE, COLOURS, TRIPLES, 0, ref colours @ ..] => colours.len() % 3 == 0,
        [WRITE, ROLES, count, 0, ref roles @ ..] => {
            // The left button always clicks: without it, nothing can be undone.
            roles.len() == usize::from(count) * 2
                && roles
                    .chunks_exact(2)
                    .all(|role| role[1] == OWN || (role[1] == TOLD && role[0] != 1))
        }
        [MODE, 0 | 1] | [ASK, STATE | FIRMWARE] | [OWN_VOICE, 5, 0 | 1, 0, 0] => true,
        [PAINT, count, ref parts @ ..] => parts.len() == usize::from(count) * 2,
        [VOICE_LEVEL, 0x0B, 0, 0xFF, 4, 0x0E, 1, 5, 1, 4, 0, _] => true,
        _ => false,
    }
}

/// The number a button has in the table of roles.
fn index_of(model: &Model, role: Role) -> Option<u8> {
    let Parts::Mouse { buttons, .. } = model.parts else {
        return None;
    };
    let after_side = || buttons.iter().position(|known| *known == role).map(|bit| bit as u8 + 1);
    match role {
        // Its two buttons are the other way round.
        Role::Right if model.has(Feature::MiddleFirst) => Some(3),
        Role::Middle if model.has(Feature::MiddleFirst) => Some(2),
        Role::Left => Some(1),
        Role::Right => Some(2),
        Role::Middle => Some(3),
        _ if buttons.contains(&Role::Side1) => after_side(),
        Role::Back => Some(4),
        Role::Forward => Some(5),
        Role::Dpi | Role::DpiUp => Some(6),
        Role::DpiDown => Some(7),
        Role::Sniper => Some(8),
        Role::Profile | Role::ProfileUp => Some(25),
        Role::ProfileDown => Some(26),
        _ => None,
    }
}

/// The buttons held, or what became of the headset.
pub(super) fn heard(model: &Model, dialect: Dialect, report: &[u8]) -> Option<Heard> {
    if dialect == Dialect::EarlyHeadset {
        return match *report {
            [_, _, 0, state @ (0x33 | 0xB1), ..] => Some(Heard::Presence {
                on: state == 0xB1,
                product_id: None,
            }),
            [STATE, ..] => Some(Heard::Battery),
            _ => None,
        };
    }
    let Parts::Mouse { buttons, .. } = model.parts else {
        return None;
    };
    let &[PRESSED, first, second, third, last, ..] = report else {
        return None;
    };
    let bits = if buttons.contains(&Role::Side1) {
        u32::from_le_bytes([first, second, third, last])
    } else {
        // These also tell how the mouse moves, with the same number.
        let moves = |at: usize| report.get(at).is_some_and(|byte| *byte != 0);
        if moves(5) || moves(7) {
            return None;
        }
        u16::from_le_bytes([first, last]).into()
    };
    let held = (0u32..).zip(buttons).filter(|(bit, _)| bits >> bit & 1 == 1);
    Some(Heard::Held(
        held.filter(|(_, role)| **role != Role::Nothing)
            .map(|(_, role)| BUTTONS + *role as u16)
            .collect(),
    ))
}

/// How loud its own voice is, from the user's 1 to 100: steps of a decibel, 100 as it comes.
fn voice_level(percent: i32) -> u8 {
    let decibels = 20.0 * (f64::from(percent.clamp(1, 100)) / 100.0).log10() + 2.0;
    (255.0 + decibels.round().min(0.0)) as u8
}

impl<T: Transport> Bragi<T> {
    fn send(&mut self, packet: &[u8]) -> Result<(), Error> {
        if !allowed(packet) {
            return Err(Error::Blocked {
                feature_id: packet.get(1).copied().unwrap_or_default().into(),
                function: packet.get(2).copied().unwrap_or_default(),
            });
        }
        let first = packet[0];
        let mut report = if self.dialect == Dialect::EarlyHeadset {
            packet.to_vec()
        } else {
            [&[0], packet].concat()
        };
        if first == VOICE_LEVEL {
            report.resize(VOICE_LEN, 0);
            return Ok(self.transport.send_feature(&report)?);
        }
        let len = if self.dialect == Dialect::EarlyHeadset {
            self.transport.output_len(first).unwrap_or(HEADSET_LEN)
        } else {
            PACKET_LEN + 1
        };
        if report.len() > len {
            return Err(Error::NoUsableReport {
                params_len: packet.len(),
            });
        }
        report.resize(len, 0);
        Ok(self.transport.write(&report)?)
    }

    /// Takes the device in hand (`true`), or gives it back.
    pub(super) fn lead(&mut self, on: bool) -> Result<(), Error> {
        if self.dialect == Dialect::EarlyHeadset {
            self.send(&[MODE, u8::from(on)])
        } else {
            self.send(&[WRITE, LEAD, 1 + u8::from(on)])
        }
    }

    /// Whether a headset by radio is on; the others are there as long as they are plugged in.
    pub(super) fn is_there(&mut self, model: &Model) -> Result<(), Error> {
        if model.has(Feature::Battery) {
            self.headset_state()?;
        }
        Ok(())
    }

    /// The level and the state; an error that tells a silence: the headset is off.
    fn headset_state(&mut self) -> Result<(u8, u8), Error> {
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.send(&[ASK, STATE])?;
        let end = Instant::now() + self.wait;
        let silence = Error::Timeout {
            feature_index: ASK,
            function: STATE,
        };
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.transport.read(left)?.as_deref() {
                None => return Err(silence),
                Some(&[STATE, _, 0, ..]) => return Err(silence),
                // The highest bit: the microphone is up.
                Some(&[STATE, _, level, _, state, ..]) => return Ok((level & 0x7F, state)),
                Some(_) => {}
            }
        }
    }

    pub(super) fn headset_battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let (level, state) = self.headset_state()?;
        Ok((level <= 100).then_some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(level),
            charging: match state {
                4 | 5 => Charging::Charging,
                _ => Charging::Discharging,
            },
            raw: [level, state, 0, 0],
        }))
    }

    pub(super) fn own_voice(&mut self, percent: i32) -> Result<(), Error> {
        self.send(&[OWN_VOICE, 5, u8::from(percent == 0), 0, 0])?;
        if percent > 0 {
            #[rustfmt::skip]
            self.send(&[VOICE_LEVEL, 0x0B, 0, 0xFF, 4, 0x0E, 1, 5, 1, 4, 0, voice_level(percent)])?;
        }
        Ok(())
    }

    /// One step is enough: Rigsapp keeps the others, and changes what this one is.
    pub(super) fn set_first_step(&mut self, dpi: u16) -> Result<(), Error> {
        let [low, high] = dpi.to_le_bytes();
        #[rustfmt::skip]
        self.send(&[WRITE, SENSOR, 0xD1, 0, 0, low, high, low, high, 0xFF, 0xFF, 0xFF])?;
        self.send(&[WRITE, SENSOR, 2, 0, 1])
    }

    pub(super) fn set_angle_snapping(&mut self, on: bool) -> Result<(), Error> {
        self.send(&[WRITE, SENSOR, 4, 0, u8::from(on)])
    }

    pub(super) fn set_lift_off(&mut self, model: &Model, height: u8) -> Result<(), Error> {
        self.send(&[WRITE, SENSOR, 3, 0, height])?;
        if model.has(Feature::LiftOffTwice) {
            self.send(&[WRITE, SENSOR, 3, 1, height])?;
        }
        Ok(())
    }

    pub(super) fn set_quick_clicks(&mut self, model: &Model, on: bool) -> Result<(), Error> {
        if model.has(Feature::ClickSpeeds) {
            // The fastest of four, or the slowest.
            self.send(&[WRITE, SENSOR, 0x20, 0, if on { 1 } else { 4 }])
        } else {
            self.send(&[WRITE, QUICK, 0, 0, 1 + u8::from(on)])
        }
    }

    pub(super) fn assign_roles(&mut self, model: &Model, told: &[u16]) -> Result<(), Error> {
        let Parts::Mouse { buttons, .. } = model.parts else {
            return Ok(());
        };
        let mut roles: Vec<[u8; 2]> = buttons
            .iter()
            .filter(|role| **role != Role::Nothing)
            .filter_map(|&role| {
                let tells = role != Role::Left && told.contains(&(BUTTONS + role as u16));
                Some([index_of(model, role)?, if tells { TOLD } else { OWN }])
            })
            .collect();
        if roles.is_empty() {
            return Ok(());
        }
        roles.sort_unstable();
        let count = u8::try_from(roles.len()).unwrap_or(0);
        self.send(&[&[WRITE, ROLES, count, 0], roles.concat().as_slice()].concat())
    }

    pub(super) fn lead_lights(&mut self, model: &Model) -> Result<bool, Error> {
        match model.leds.paint {
            // Asking for these also wakes the lights.
            Paint::Headset => {
                self.send(&[ASK, STATE])?;
                self.send(&[ASK, FIRMWARE])?;
            }
            Paint::Zones(_) => self.send(&[WRITE, LIGHTS, 2, 0, 1])?,
            // A stand has fewer lights than a pad, and another number.
            Paint::Triples => self.send(&[WRITE, LIGHTS, 2, 0, if model.leds.count == 9 { 3 } else { 4 }])?,
        }
        Ok(true)
    }

    pub(super) fn paint(&mut self, model: &Model, picture: &[u8]) -> Result<(), Error> {
        let colours = picture.chunks_exact(3);
        let packet = match model.leds.paint {
            Paint::Zones(zones) => {
                let count = u8::try_from(zones.len()).unwrap_or(0);
                let mut packet = vec![WRITE, COLOURS, count, 1];
                for (zone, colour) in zones.iter().zip(colours) {
                    packet.push(*zone);
                    packet.extend(colour);
                }
                packet
            }
            Paint::Triples => [&[WRITE, COLOURS, TRIPLES, 0], picture].concat(),
            Paint::Headset => {
                let count = u8::try_from(picture.len()).unwrap_or(0);
                let mut parts = Vec::from([PAINT, count]);
                parts.extend(PARTS.iter().zip(picture).flat_map(|(part, value)| [*part, *value]));
                parts
            }
        };
        self.send(&packet)
    }
}

#[cfg(test)]
mod tests {
    use super::super::models::MODELS;
    use super::super::{DPI, lights};
    use super::*;
    use crate::color::Rgb;
    use crate::fake::FakeTransport;
    use crate::logitech_hidpp20::Light;

    fn led(name: &str) -> (Bragi<FakeTransport>, &'static Model) {
        let model = MODELS.iter().find(|model| model.name == name).unwrap();
        let transport = FakeTransport::recording(&[0, MODE, ASK, OWN_VOICE, PAINT]);
        (Bragi::new(transport, model.dialect, 0), model)
    }

    fn sent(device: &Bragi<FakeTransport>) -> Vec<Vec<u8>> {
        let trimmed = |report: &Vec<u8>| {
            let end = report.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1);
            report[..end].to_vec()
        };
        device.transport().written.iter().map(trimmed).collect()
    }

    fn red_logo() -> Light {
        Light::Colours {
            everywhere: Rgb::new(0, 0, 9),
            keys: vec![(lights::LOGO, Rgb::new(7, 0, 0))],
        }
    }

    #[test]
    fn a_mouse_is_led_set_and_given_back() {
        let (mut mouse, model) = led("IRONCLAW RGB");
        mouse.drive(false).unwrap();
        let options = mouse.read_options(model).unwrap();
        let dpi = options.iter().find(|option| option.id == DPI).unwrap();
        mouse.set_option(model, dpi, 1600.into()).unwrap();
        mouse
            .assign(model, &[BUTTONS + Role::Left as u16, BUTTONS + Role::Back as u16])
            .unwrap();
        assert!(mouse.open_lights(model).unwrap());
        mouse.show(model, &lights::picture(model, &red_logo(), 0)).unwrap();
        mouse.release().unwrap();
        let expected: [&[u8]; 7] = [
            &[0, 7, 4, 2],
            &[0, 7, 0x13, 0xD1, 0, 0, 0x40, 6, 0x40, 6, 255, 255, 255],
            &[0, 7, 0x13, 2, 0, 1],
            &[
                0, 7, 0x40, 7, 0, 1, OWN, 2, OWN, 3, OWN, 4, TOLD, 5, OWN, 6, OWN, 25, OWN,
            ],
            &[0, 7, 5, 2, 0, 1],
            &[0, 7, 0x22, 2, 1, 2, 7, 0, 0, 4, 0, 0, 9],
            &[0, 7, 4, 1],
        ];
        assert_eq!(sent(&mouse), expected);
        assert!(mouse.transport().written.iter().all(|report| report.len() == 65));
    }

    #[test]
    fn each_mouse_has_its_own_numbers() {
        let roles = |name: &str| {
            let (mut mouse, model) = led(name);
            mouse.assign(model, &[]).unwrap();
            let packet = sent(&mouse).remove(0);
            packet[5..].iter().step_by(2).copied().collect::<Vec<u8>>()
        };
        assert_eq!(
            roles("SCIMITAR RGB"),
            (1..=3).chain(6..=7).chain(9..=20).collect::<Vec<u8>>()
        );
        assert_eq!(roles("NIGHTSWORD RGB"), [1, 2, 3, 4, 5, 6, 7, 8, 25, 26]);
        assert_eq!(roles("M65 RGB ELITE"), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(roles("HARPOON RGB PRO"), [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn the_buttons_are_heard() {
        let held = |name: &str, report: &[u8]| {
            let (_, model) = led(name);
            Heard::decode(model, model.dialect, 0, report)
        };
        let of = |roles: &[Role]| Some(Heard::Held(roles.iter().map(|role| BUTTONS + *role as u16).collect()));
        assert_eq!(
            held("IRONCLAW RGB", &[3, 8, 0, 0, 1, 0, 0, 0]),
            of(&[Role::Back, Role::Profile])
        );
        assert_eq!(held("IRONCLAW RGB", &[3, 8, 0, 0, 0, 4, 0, 0]), None, "it moves");
        assert_eq!(
            held("SCIMITAR RGB", &[3, 0x20, 1, 0, 0, 0, 0, 0]),
            of(&[Role::Profile, Role::Side1])
        );
        assert_eq!(held("SCIMITAR RGB", &[3, 0, 0, 8, 0, 0, 0, 0]), of(&[Role::Side12]));
        assert_eq!(held("M65 RGB ELITE", &[3, 0, 0, 0, 0]), of(&[]));
        assert_eq!(held("M65 RGB ELITE", &[1, 0, 0, 0, 0]), None);
    }

    #[test]
    fn a_pad_and_headsets_get_their_colours() {
        let (mut pad, model) = led("MM800 RGB POLARIS");
        pad.open_lights(model).unwrap();
        let colours = lights::picture(
            model,
            &Light::Colours {
                everywhere: Rgb::new(1, 2, 3),
                keys: Vec::new(),
            },
            0,
        );
        pad.show(model, &colours).unwrap();
        assert_eq!(sent(&pad)[0], [0, 7, 5, 2, 0, 4]);
        assert_eq!(
            (&sent(&pad)[1][..5], sent(&pad)[1].len()),
            (&[0, 7, 0x22, 0x14, 0][..], 5 + 45)
        );

        let (mut headset, model) = led("HS80 RGB USB");
        headset.drive(false).unwrap();
        headset.show(model, &[1, 2, 3]).unwrap();
        assert_eq!(sent(&headset), [&[0xC8, 1][..], &[0xCB, 3, 0x1C, 1, 0x16, 2, 0x17, 3]]);
        assert_eq!(
            (voice_level(100), voice_level(50), voice_level(10), voice_level(1)),
            (255, 251, 237, 217)
        );
    }

    #[test]
    fn nothing_that_stays_is_allowed() {
        for packet in [
            &[7, 2, 0, 0][..],         // reset
            &[7, 0x0A, 0, 0, 1],       // report rate
            &[7, 0x13, 0x10, 1, 0],    // stored settings
            &[7, 0x15, 1, 0],          // stored names
            &[7, 0x40, 1, 0, 1, TOLD], // the left button
            &[7, 0x22, 2, 1, 1, 0, 0, 0],
            &[0xCC, 0],
        ] {
            assert!(!allowed(packet), "{packet:02X?}");
        }
    }
}
