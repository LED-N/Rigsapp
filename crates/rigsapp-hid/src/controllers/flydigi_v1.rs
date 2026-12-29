//! Flydigi's controllers before the Apex 5: Vader 3, 3 Pro and 4 Pro, Apex 4, Direwolf 2 and 3,
//! by the receiver or the cable, set on "DInput" (as an Xbox controller, Windows gives no channel
//! to them). A profile of 520 bytes and lights of 490, in packets of 10; the start of a profile
//! is the one of the newer controllers.
//!
//! Left out: macros and keys of the keyboard (a button that has one stays as it is), the end of a
//! stick (its unit is not known), the triggers of the Apex 4 that push back, the screens, the
//! other profiles of the controllers that have several.

use std::time::{Duration, Instant};

use super::flydigi::{
    BUTTONS, FRAMES, Lights, SHAPES, STICKS, TRIGGERS, job, motion, trigger_ends, trigger_vibration, turbo, vibration,
};
use super::{SIDES, curve};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::small_makers::field::Field;
use crate::small_makers::{LIGHT, Layout, Link, SmallMouse, silence};
use crate::transport::Transport;

/// The number of the chip's maker: other devices have it too.
pub const CYPRESS: u16 = 0x04B4;
pub const PRODUCT: u16 = 0x2412;
pub const INTERFACE: i32 = 2;
pub const REPORT: u8 = 5;

const PACKET: usize = 10;

const WHO: u8 = 236;
const READ_PROFILE: u8 = 235;
const WRITE_PROFILE: u8 = 234;
const PROFILE_PACKET: u8 = 34;
const READ_LIGHTS: u8 = 229;
const WRITE_LIGHTS: u8 = 231;
const LIGHTS_PACKET: u8 = 51;

const IN_PROFILE: (u32, usize) = (0, 520);
const IN_LIGHTS: (u32, usize) = (0x1000, 490);

/// The only profile asked for: the first.
const FIRST: u8 = 0;

const LIGHTS: Lights = Lights {
    // The last of its 16 lights does not fit in what the controller tells.
    leds: 15,
    off: 0,
    breathing: 2,
    fixed: 5,
    rainbow: 3,
    place: |frame, led| led * FRAMES + frame,
};

pub struct FlydigiV1<T: Transport> {
    transport: T,
    wait: Duration,
}

impl<T: Transport> FlydigiV1<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            wait: Duration::from_millis(1500),
        }
    }

    /// The only messages ever sent.
    fn send(&mut self, message: &[u8]) -> Result<(), Error> {
        if !matches!(
            message,
            [WHO]
                | [READ_PROFILE | READ_LIGHTS, FIRST]
                | [WRITE_PROFILE, _, 160, FIRST]
                | [WRITE_LIGHTS, FIRST, _]
                | [PROFILE_PACKET | LIGHTS_PACKET, _, _, _, _, _, _, _, _, _, _, 160, _]
        ) {
            return Err(Error::Refused(
                "this message is never sent to this controller".to_owned(),
            ));
        }
        let mut report = [0; 14];
        report[0] = REPORT;
        report[1..=message.len()].copy_from_slice(message);
        Ok(self.transport.write(&report)?)
    }

    /// The next answer of one of these kinds.
    fn next(&mut self, kinds: &[u8], until: Instant) -> Result<Option<Vec<u8>>, Error> {
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match self.transport.read(left)? {
                Some(report) if report.len() >= 16 && kinds.contains(&report[15]) => return Ok(Some(report)),
                Some(_) => {}
                None => break,
            }
        }
        Ok(None)
    }

    fn who(&mut self) -> Result<Vec<u8>, Error> {
        for _ in 0..3 {
            self.send(&[WHO])?;
            if let Some(answer) = self.next(&[WHO], Instant::now() + self.wait)? {
                return Ok(answer);
            }
        }
        Err(silence())
    }

    fn read_blob(&mut self, command: u8, len: usize) -> Result<Vec<u8>, Error> {
        for _ in 0..3 {
            self.send(&[command, FIRST])?;
            let until = Instant::now() + self.wait;
            let mut packets: Vec<Option<Vec<u8>>> = vec![None; len / PACKET];
            while packets.contains(&None) {
                let Some(answer) = self.next(&[command], until)? else {
                    break;
                };
                if let Some(packet) = packets.get_mut(usize::from(answer[3])) {
                    *packet = Some(answer[5..5 + PACKET].to_vec());
                }
            }
            if let Some(whole) = packets.into_iter().collect::<Option<Vec<_>>>() {
                return Ok(whole.concat());
            }
        }
        Err(silence())
    }

    /// Each message is confirmed by its place, the first being 0.
    fn confirmed(&mut self, message: &[u8], place: usize) -> Result<(), Error> {
        for _ in 0..3 {
            self.send(message)?;
            let until = Instant::now() + self.wait;
            while let Some(answer) = self.next(&[WRITE_PROFILE, WRITE_LIGHTS, LIGHTS_PACKET], until)? {
                if usize::from(answer[3]) >= place {
                    return Ok(());
                }
            }
        }
        Err(silence())
    }
}

impl<T: Transport + Send> Link for FlydigiV1<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        match (place, len) {
            IN_PROFILE => self.read_blob(READ_PROFILE, len),
            IN_LIGHTS => self.read_blob(READ_LIGHTS, len),
            _ => Err(Error::Refused("unknown place".to_owned())),
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let count = (bytes.len() / PACKET) as u8;
        let (start, packet) = match (place, bytes.len()) {
            IN_PROFILE => (vec![WRITE_PROFILE, count, 160, FIRST], PROFILE_PACKET),
            IN_LIGHTS => (vec![WRITE_LIGHTS, FIRST, count], LIGHTS_PACKET),
            _ => return Err(Error::Refused("unknown place".to_owned())),
        };
        self.confirmed(&start, 0)?;
        for (index, part) in bytes.chunks_exact(PACKET).enumerate() {
            let mut message = vec![packet];
            message.extend(part);
            message.extend([160, index as u8]);
            self.confirmed(&message, index + 1)?;
        }
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let who = self.who()?;
        let raw = who[11];
        // Its voltage, in a unit of its own.
        let percent = u32::from(raw.clamp(98, 114) - 98) * 100 / 16;
        Ok(Some(BatteryStatus {
            feature: 0,
            level: BatteryLevel::Percent(percent as u8),
            charging: if who[13] == 1 {
                Charging::Charging
            } else {
                Charging::Discharging
            },
            raw: [raw, 0, 0, 0],
        }))
    }
}

/// What a model has beside the buttons of an Xbox controller.
struct Model {
    name: &'static str,
    extra: &'static [&'static str],
    trigger_motors: bool,
}

fn model(number: u8) -> Option<Model> {
    let (name, extra, trigger_motors): (_, &'static [&'static str], _) = match number {
        28 => ("Vader 3", &["m1", "m2", "m3", "m4", "c", "z"], false),
        80 | 81 | 88 => ("Vader 3 Pro", &["m1", "m2", "m3", "m4", "c", "z"], true),
        85 | 91 | 105 => ("Vader 4 Pro", &["m1", "m2", "m3", "m4", "c", "z"], true),
        84 | 86 | 87 | 92 | 93 | 102..=104 => ("Apex 4", &["m1", "m2", "m3", "m4"], false),
        82 | 83 | 89 | 90 | 94 => ("Direwolf 2", &["m1", "m2"], false),
        95 | 97 => ("Direwolf 3", &["m1", "m2"], false),
        _ => return None,
    };
    Some(Model {
        name,
        extra,
        trigger_motors,
    })
}

fn fields(model: &Model, has_motion: bool, has_lights: bool) -> Vec<Field> {
    let mut fields = Vec::new();
    for (name, code, own) in BUTTONS {
        if own != super::press::OWN || model.extra.contains(&name) {
            fields.push(job(IN_PROFILE, name, code));
        }
    }
    fields.extend(
        BUTTONS[..12]
            .iter()
            .map(|&(name, code, _)| turbo(IN_PROFILE, name, code)),
    );
    for (side, name) in SIDES.into_iter().enumerate() {
        let at = STICKS + 7 * side;
        fields.push(Field::range(
            format!("{name}-stick-start"),
            IN_PROFILE,
            at + 1,
            (0, 100, 1),
            1,
        ));
        fields.push(Field::new(
            format!("{name}-stick-curve"),
            OptionKind::Choice(vec![curve::STRAIGHT, curve::QUICK, curve::STEADY, curve::OWN]),
            IN_PROFILE,
            move |bytes| match bytes[at] {
                3 => Some(curve::OWN),
                code => SHAPES.iter().find(|shape| shape.1 == code).map(|shape| shape.0),
            },
            move |bytes, value| {
                bytes[at] = 3;
                if value != curve::OWN {
                    let (_, code, [x, y]) = *SHAPES.iter().find(|shape| shape.0 == value)?;
                    bytes[at] = code;
                    bytes[at + 2..at + 6].copy_from_slice(&[x, y, 127, 127]);
                }
                Some(())
            },
        ));
        trigger_ends(&mut fields, IN_PROFILE, name, TRIGGERS + 7 * side);
    }
    vibration(&mut fields, IN_PROFILE);
    if model.trigger_motors {
        trigger_vibration(&mut fields, IN_PROFILE);
    }
    if has_motion {
        motion(&mut fields, IN_PROFILE);
    }
    if has_lights {
        fields.push(Field::light(
            LIGHT,
            &[0, 1, 0x0A, 3],
            IN_LIGHTS,
            |bytes| LIGHTS.effect_of(bytes),
            |bytes, effect| LIGHTS.draw(bytes, effect),
        ));
    }
    fields
}

pub fn connect<T: Transport + Send + 'static>(mut link: FlydigiV1<T>) -> Result<SmallMouse, Error> {
    let who = link.who()?;
    let model =
        model(who[3]).ok_or_else(|| Error::Refused(format!("unknown Flydigi controller, number {}", who[3])))?;
    // A controller without lights says nothing of them, or that it has none.
    let has_lights = link
        .read_blob(READ_LIGHTS, IN_LIGHTS.1)
        .is_ok_and(|lights| lights[7] != 0);
    let layout = Layout {
        maker: "Flydigi",
        name: model.name.to_owned(),
        serial: Some(who[5..9].iter().map(|byte| format!("{byte:02X}")).collect()),
        fields: fields(&model, who[14] != 0, has_lights),
        has_battery: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Rgb;
    use crate::controllers::press;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::onboard::{Brightness, LedEffect};
    use crate::logitech_hidpp20::options::OptionValue;

    struct Pad {
        number: u8,
        profile: Vec<u8>,
        lights: Vec<u8>,
    }

    fn said(kind: u8, index: usize, data: &[u8]) -> Vec<u8> {
        let mut report = vec![0; 32];
        report[0] = 4;
        report[3] = index as u8;
        report[5..5 + data.len()].copy_from_slice(data);
        report[15] = kind;
        report
    }

    fn answer(pad: &mut Pad, report: &[u8]) -> Vec<Vec<u8>> {
        assert_eq!((report[0], report.len()), (REPORT, 14));
        let index = usize::from(report[13]);
        match report[1] {
            WHO => {
                let mut who = said(WHO, pad.number.into(), &[1, 2, 3, 4, 0x20, 0x61, 106, 1, 1, 2]);
                who[15] = WHO;
                // What it plays comes in between.
                vec![vec![4; 32], who]
            }
            command @ (READ_PROFILE | READ_LIGHTS) => {
                let bytes = if command == READ_PROFILE {
                    &pad.profile
                } else {
                    &pad.lights
                };
                bytes
                    .chunks(PACKET)
                    .enumerate()
                    .map(|(index, packet)| said(command, index, packet))
                    .collect()
            }
            WRITE_PROFILE => {
                assert_eq!(report[2..5], [52, 160, 0]);
                vec![said(WRITE_PROFILE, 0, &[])]
            }
            WRITE_LIGHTS => {
                assert_eq!(report[2..4], [0, 49]);
                vec![said(WRITE_LIGHTS, 0, &[])]
            }
            command @ (PROFILE_PACKET | LIGHTS_PACKET) => {
                assert_eq!(report[12], 160);
                let is_profile = command == PROFILE_PACKET;
                let into = if is_profile { &mut pad.profile } else { &mut pad.lights };
                into[index * PACKET..][..PACKET].copy_from_slice(&report[2..12]);
                vec![said(
                    if is_profile { WRITE_PROFILE } else { LIGHTS_PACKET },
                    index + 1,
                    &[],
                )]
            }
            other => panic!("unknown message {other}"),
        }
    }

    fn pad(number: u8) -> (SmallMouse, Answering<Pad>) {
        let mut profile = vec![0xFF; IN_PROFILE.1];
        for side in 0..2 {
            profile[STICKS + 7 * side..][..7].copy_from_slice(&[0, 0, 63, 63, 127, 127, 127]);
            profile[TRIGGERS + 7 * side..][..7].copy_from_slice(&[0, 0, 0, 0, 255, 255, 255]);
        }
        for key in 0..32 {
            profile[14 + 3 * key..16 + 3 * key].fill(0);
        }
        profile[137..145].copy_from_slice(&[0, 12, 0, 15, 25, 25, 0, 0]);
        profile[145..183].fill(0);
        let mut lights = vec![0; IN_LIGHTS.1];
        lights[3..9].copy_from_slice(&[0, 5, 20, 60, 5, 1]);
        let fake = Answering::with_many(
            Pad {
                number,
                profile,
                lights,
            },
            answer,
        );
        (connect(FlydigiV1::new(fake.clone())).unwrap(), fake)
    }

    #[test]
    fn each_setting_is_kept_and_nothing_else_moves() {
        let (mut pad, fake) = pad(80);
        assert_eq!((pad.name(), pad.serial()), ("Vader 3 Pro", Some("01020304")));
        let before = fake.state().profile.clone();
        for (id, value) in [
            ("button-c", press::A),
            ("turbo-a", 1),
            ("left-stick-start", 12),
            ("right-stick-curve", curve::STEADY),
            ("left-trigger-start", 20),
            ("vibration-right", 40),
            ("trigger-vibration-strength", 70),
            ("motion-output", 2),
        ] {
            assert_eq!(pad.set_option(id, value.into()).unwrap().value, value.into(), "{id}");
        }
        assert_eq!(fake.state().profile[183..], before[183..]);
        assert_eq!(pad.battery().unwrap().unwrap().level, BatteryLevel::Percent(50));
        let effect = LedEffect::Breathing {
            color: Rgb::new(10, 200, 50),
            period_ms: 3000,
            brightness: Brightness::percent(80).unwrap(),
        };
        let kept = pad.set_option(LIGHT, OptionValue::Light(effect)).unwrap();
        assert_eq!(kept.value, OptionValue::Light(effect));
        assert_eq!(fake.state().lights[7], 5);
    }

    #[test]
    fn each_model_shows_what_it_has() {
        let has = |number: u8, id: &str| {
            let (mut pad, _) = pad(number);
            let image = pad.read_image().unwrap();
            pad.options(&image).iter().any(|option| option.id == id)
        };
        assert!(has(82, "button-m2") && !has(82, "button-m3"));
        assert!(!has(84, "button-c") && !has(84, "trigger-vibration"));
        assert!(has(85, "trigger-vibration"));
    }

    #[test]
    fn nothing_else_is_sent() {
        let fake = Answering::with_many((), |(), _| Vec::new());
        let mut link = FlydigiV1::new(fake);
        for command in 0..=0xFF {
            let known = [WHO, READ_PROFILE, READ_LIGHTS, PROFILE_PACKET, LIGHTS_PACKET].contains(&command);
            let packet = [command, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 160, 0];
            let sent = [&[command][..], &[command, 0], &packet].map(|message| link.send(message).is_ok());
            assert_eq!(sent.contains(&true), known, "{command}");
        }
    }
}
