//! ROCCAT's Kone Pro Air, by its cable or its receiver. A message is 64 bytes: what to do, the
//! command, the length, the block. A write is answered with a status. The settings read are the
//! ones of the profile in use; they are kept in two blocks, the sensor and the lights.

use std::thread::sleep;
use std::time::Duration;

use super::field::{Field, code_of, value_of};
use super::{DPI_ACTIVE, DPI_STEP, DPI_STEPS, Layout, Link, PROFILE, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const ROCCAT: u16 = 0x1E7D;
const RECEIVER: u16 = 0x2C8E;
const CABLE: u16 = 0x2C92;

pub fn is_known(vendor: u16, product: u16, usage: (u16, u16)) -> bool {
    vendor == ROCCAT && matches!((product, usage), (RECEIVER, (0xFF00, 1)) | (CABLE, (0xFF13, 1)))
}

const REPORT_LEN: usize = 64;
const TIMEOUT: Duration = Duration::from_millis(500);

const READ: u8 = 0x90;
const WRITE: u8 = 0x10;
/// The commands it is sent: the first four and the battery are read, the last four written.
const INFO: u8 = 0x00;
const LIGHTING: u8 = 0x01;
const TABLE: u8 = 0x11;
const BATTERY: u8 = 0x0A;
const SWITCH: u8 = 0x03;
const BLOCK: u8 = 0x50;
const KEY: [u8; 4] = [0x18, 0x25, 0x51, 0x32];

/// Where the block starts in a message.
const DATA: usize = 4;
const INFO_LEN: u8 = 0x26;
/// What the receiver answers for a mouse that sleeps: longer than what it says.
const ASLEEP_LEN: u8 = 0x39;
const ASLEEP: u8 = 0x0D;

const SENSOR: u32 = 0;
const SENSOR_LEN: usize = 20;
const LIGHTS: u32 = 1;
const LIGHTS_LEN: usize = 11;
/// The profile in use, from 1, then which ones there are.
const PROFILES: u32 = 2;
const COUNT: usize = 5;
const ENTRY_LEN: usize = 5;

pub struct KoneProAir<T: Transport> {
    transport: T,
    is_ready: bool,
    settle: Duration,
}

impl<T: Transport> KoneProAir<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            is_ready: false,
            settle: Duration::from_millis(50),
        }
    }

    fn exchange(&mut self, what: u8, command: u8, part: u8, data: &[u8]) -> Result<Vec<u8>, Error> {
        if !self.is_ready {
            // It refuses the first question, whatever it is.
            self.once(READ, INFO, 0, &[])?;
            self.is_ready = true;
        }
        for _ in 0..2 {
            if let Some(answer) = self.once(what, command, part, data)? {
                return Ok(answer);
            }
        }
        Err(silence())
    }

    fn once(&mut self, what: u8, command: u8, part: u8, data: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        while self.transport.read(Duration::ZERO)?.is_some() {}
        let mut report = [0; 1 + REPORT_LEN];
        report[1..5].copy_from_slice(&[what, command, data.len() as u8, part]);
        report[5..5 + data.len()].copy_from_slice(data);
        self.transport.write(&report)?;
        while let Some(answer) = self.transport.read(TIMEOUT)? {
            if answer.len() >= DATA + 3 && answer[..2] == [what, command] {
                return Ok(Some(answer));
            }
        }
        Ok(None)
    }

    fn read_block(&mut self, command: u8, data: &[u8], len: u8) -> Result<Vec<u8>, Error> {
        let answer = self.exchange(READ, command, 0, data)?;
        if answer[2] == len && answer.len() >= DATA + usize::from(len) {
            return Ok(answer[DATA..DATA + usize::from(len)].to_vec());
        }
        if command == INFO && answer[2] == ASLEEP_LEN {
            return Err(silence());
        }
        Err(refusal(&answer))
    }

    fn command(&mut self, command: u8, part: u8, data: &[u8]) -> Result<(), Error> {
        let answer = self.exchange(WRITE, command, part, data)?;
        sleep(self.settle);
        if answer[2] == 3 && answer[DATA..DATA + 2] == [0xEC, 0xAC] {
            return Ok(());
        }
        Err(refusal(&answer))
    }

    /// The block of the sensor, which says first whose profile it is; its last byte is further.
    fn sensor(&mut self) -> Result<Vec<u8>, Error> {
        let info = self.read_block(INFO, &KEY, INFO_LEN)?;
        let mut sensor = info[6..6 + SENSOR_LEN - 1].to_vec();
        sensor.push(info[37]);
        if !(1..=COUNT as u8).contains(&sensor[0]) {
            return Err(Error::Malformed("an unknown profile is in use"));
        }
        Ok(sensor)
    }

    fn table(&mut self) -> Result<Vec<u8>, Error> {
        self.read_block(TABLE, &[], (COUNT * ENTRY_LEN) as u8)
    }

    /// The maker's program writes them in this order: the sensor's block names the profile.
    fn put(&mut self, sensor: &[u8], lights: Option<&[u8]>) -> Result<(), Error> {
        let table = self.table()?;
        let profile = sensor[0];
        let mut entry = vec![profile];
        entry.extend(&table[ENTRY_LEN * usize::from(profile - 1)..][..ENTRY_LEN]);
        self.command(TABLE, 0, &entry)?;
        let mut sensor = sensor.to_vec();
        sensor[FLAGS] &= 0x7F;
        self.command(BLOCK, 0, &sensor)?;
        match lights {
            Some(lights) => self.command(BLOCK, 1, lights),
            None => Ok(()),
        }
    }
}

fn refusal(answer: &[u8]) -> Error {
    match answer[DATA..DATA + 3] {
        [0xEC, 0xFA, ASLEEP] => silence(),
        [0xEC, 0xFA, code] => Error::Refused(format!("the mouse says no (error {code:02X})")),
        _ => Error::Malformed("an answer of the mouse is not the one expected"),
    }
}

impl<T: Transport + Send> Link for KoneProAir<T> {
    fn read(&mut self, place: u32, _len: usize) -> Result<Vec<u8>, Error> {
        match place {
            SENSOR => self.sensor().map(|mut sensor| {
                sensor[FLAGS] &= 0x7F;
                sensor
            }),
            LIGHTS => self.read_block(LIGHTING, &[], LIGHTS_LEN as u8),
            _ => {
                let mut profiles = vec![self.sensor()?[0]];
                profiles.extend(self.table()?.chunks(ENTRY_LEN).map(|entry| entry[0]));
                Ok(profiles)
            }
        }
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let now = self.sensor()?;
        let wrong = || Error::Refused("this is not one of its blocks".to_owned());
        match (place, bytes.len()) {
            (SENSOR, SENSOR_LEN) if bytes[0] == now[0] => self.put(bytes, None),
            (LIGHTS, LIGHTS_LEN) => self.put(&now, Some(bytes)),
            (PROFILES, _) if (1..=COUNT as u8).contains(&bytes[0]) => self.command(SWITCH, 0, &bytes[..1]),
            _ => Err(wrong()),
        }
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        let answer = self.exchange(READ, BATTERY, 0, &[])?;
        let [has_cable, _, is_charging, .., percent] = answer[DATA..DATA + 7] else {
            return Err(Error::Malformed("the battery's answer is too short"));
        };
        if answer[DATA..DATA + 2] == [0xEC, 0xFA] {
            return Err(refusal(&answer));
        }
        Ok(Some(BatteryStatus {
            feature: 0,
            level: match percent {
                1..=100 => BatteryLevel::Percent(percent),
                _ => BatteryLevel::Unknown,
            },
            charging: match (is_charging, has_cable) {
                (0, 0) => Charging::Discharging,
                (0, _) => Charging::Full,
                _ => Charging::Charging,
            },
            raw: [has_cable, is_charging, percent, 0],
        }))
    }
}

pub fn connect<T: Transport + Send + 'static>(mut link: KoneProAir<T>) -> Result<SmallMouse, Error> {
    let profiles = link.read(PROFILES, 1 + COUNT)?;
    let layout = Layout {
        maker: "ROCCAT",
        name: "Kone Pro Air".to_owned(),
        fields: fields(&profiles),
        has_battery: true,
        steps_together: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

// In the sensor's block.
const RATE: usize = 1;
const SNAPPING: usize = 2;
const ACTIVE: usize = 3;
const STEPS: usize = 4;
const LIFT_OFF: usize = 14;
/// A bit for each step, which the maker clears with the step.
const STEP_FLAGS: usize = 15;
const FLAGS: usize = 16;
const DEBOUNCE: usize = 19;

// In the lights' block.
const EFFECT: usize = 0;
const BRIGHTNESS: usize = 3;
const PACE: usize = 4;
const LEFT: usize = 5;
const RIGHT: usize = 8;

/// DPI is counted in fifties.
pub(super) const UNIT: i32 = 50;
pub(super) const DPI: OptionKind = OptionKind::Range {
    min: UNIT,
    max: 19000,
    step: UNIT,
};

/// How the page counts ROCCAT's effects.
pub(super) mod effect {
    pub const OFF: i32 = 900;
    pub const STEADY: i32 = 901;
    pub const BREATHING: i32 = 902;
    pub const BLINKING: i32 = 903;
    pub const HEARTBEAT: i32 = 904;
    pub const WAVE: i32 = 905;
    pub const AIMO: i32 = 906;
    pub const BATTERY: i32 = 907;
}

const EFFECTS: [(u8, i32); 8] = [
    (0, effect::OFF),
    (1, effect::STEADY),
    (2, effect::BREATHING),
    (5, effect::HEARTBEAT),
    (6, effect::WAVE),
    (8, effect::BLINKING),
    (9, effect::AIMO),
    (0x0A, effect::BATTERY),
];

const SENSOR_BLOCK: (u32, usize) = (SENSOR, SENSOR_LEN);
const LIGHTS_BLOCK: (u32, usize) = (LIGHTS, LIGHTS_LEN);

fn step(bytes: &[u8], index: usize) -> i32 {
    let at = STEPS + 2 * index;
    UNIT * i32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]))
}

fn set_step(bytes: &mut [u8], index: usize, dpi: i32) -> Option<()> {
    let at = STEPS + 2 * index;
    bytes[at..at + 2].copy_from_slice(&u16::try_from(dpi / UNIT).ok()?.to_le_bytes());
    Some(())
}

/// How many are on, when they are the first ones: the maker's program can also leave holes.
fn steps(bytes: &[u8]) -> Option<usize> {
    let on: Vec<bool> = (0..COUNT).map(|index| step(bytes, index) > 0).collect();
    let count = on.iter().take_while(|on| **on).count();
    (count > 0 && !on[count..].contains(&true)).then_some(count)
}

fn fields(profiles: &[u8]) -> Vec<Field> {
    let used: Vec<(u8, i32)> = (1..=COUNT as u8)
        .filter(|profile| profiles[usize::from(*profile)] != 0 || profiles[0] == *profile)
        .map(|profile| (profile, profile.into()))
        .collect();
    let mut fields = Vec::new();
    if used.len() > 1 {
        fields.push(Field::codes(PROFILE, (PROFILES, 1 + COUNT), 0, &used));
    }
    fields.push(Field::new(
        DPI_STEPS,
        OptionKind::Range {
            min: 1,
            max: COUNT as i32,
            step: 1,
        },
        SENSOR_BLOCK,
        |bytes| steps(bytes).map(|count| count as i32),
        |bytes, wanted| {
            let wanted = usize::try_from(wanted).ok()?;
            let last = step(bytes, steps(bytes)? - 1);
            for index in 0..COUNT {
                if index >= wanted {
                    set_step(bytes, index, 0)?;
                    bytes[STEP_FLAGS] &= !(1 << index);
                } else if step(bytes, index) == 0 {
                    set_step(bytes, index, last)?;
                }
            }
            Some(())
        },
    ));
    fields.push(Field::new(
        DPI_ACTIVE,
        OptionKind::Choice((1..=COUNT as i32).collect()),
        SENSOR_BLOCK,
        |bytes| Some(i32::from(bytes[ACTIVE]) + 1),
        |bytes, active| {
            let index = usize::try_from(active - 1).ok()?;
            bytes[ACTIVE] = (step(bytes, index) > 0).then_some(index as u8)?;
            Some(())
        },
    ));
    fields.extend((0..COUNT).map(|index| {
        Field::new(
            format!("{DPI_STEP}{}", index + 1),
            DPI,
            SENSOR_BLOCK,
            move |bytes| Some(step(bytes, index)).filter(|dpi| *dpi > 0),
            move |bytes, dpi| set_step(bytes, index, dpi),
        )
    }));
    fields.extend([
        Field::codes(
            "report-rate",
            SENSOR_BLOCK,
            RATE,
            &[(3, 125), (2, 250), (1, 500), (0, 1000)],
        ),
        // The third is what the user measured on their own mat.
        Field::codes("lift-off", SENSOR_BLOCK, LIFT_OFF, &[(6, 1), (7, 3)]),
        Field::switch("angle-snapping", SENSOR_BLOCK, SNAPPING),
        Field::range("key-debounce", SENSOR_BLOCK, DEBOUNCE, (0, 10, 1), 1),
    ]);
    fields.extend(lights());
    fields
}

fn shows(effects: &'static [i32]) -> impl Fn(&[u8]) -> bool {
    move |bytes| value_of(&EFFECTS, bytes[EFFECT]).is_some_and(|effect| effects.contains(&effect))
}

fn lights() -> Vec<Field> {
    const COLOURED: &[i32] = &[effect::STEADY, effect::BREATHING, effect::BLINKING, effect::HEARTBEAT];
    const MOVING: &[i32] = &[effect::BREATHING, effect::BLINKING, effect::HEARTBEAT, effect::WAVE];
    const LIT: &[i32] = &[
        effect::STEADY,
        effect::BREATHING,
        effect::BLINKING,
        effect::HEARTBEAT,
        effect::WAVE,
    ];
    vec![
        Field::new(
            "light-effect",
            OptionKind::Choice(EFFECTS.iter().map(|(_, effect)| *effect).collect()),
            LIGHTS_BLOCK,
            |bytes| value_of(&EFFECTS, bytes[EFFECT]),
            |bytes, effect| {
                bytes[EFFECT] = code_of(&EFFECTS, effect)?;
                if LIT.contains(&effect) {
                    light_up(bytes);
                }
                Some(())
            },
        ),
        Field::colour("left-light", LIGHTS_BLOCK, LEFT, |_| {}).only_if(shows(COLOURED)),
        Field::colour("right-light", LIGHTS_BLOCK, RIGHT, |_| {}).only_if(shows(COLOURED)),
        Field::range("brightness", LIGHTS_BLOCK, BRIGHTNESS, (0, 100, 5), 1).only_if(shows(LIT)),
        Field::new(
            "light-speed",
            OptionKind::Range {
                min: 0,
                max: 100,
                step: 10,
            },
            LIGHTS_BLOCK,
            |bytes| {
                (1..=11)
                    .contains(&bytes[PACE])
                    .then(|| 10 * (i32::from(bytes[PACE]) - 1))
            },
            |bytes, percent| {
                bytes[PACE] = (percent / 10 + 1) as u8;
                Some(())
            },
        )
        .only_if(shows(MOVING)),
    ]
}

/// The two last effects leave nothing behind: what comes after them would be dark.
fn light_up(bytes: &mut [u8]) {
    if bytes[BRIGHTNESS] == 0 {
        bytes[BRIGHTNESS] = 100;
    }
    if !(1..=11).contains(&bytes[PACE]) {
        bytes[PACE] = 6;
    }
    if bytes[LEFT..RIGHT + 3] == [0; 6] {
        bytes[LEFT..RIGHT + 3].fill(0xFF);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{is_silence, number_of};
    use super::*;
    use crate::color::Rgb;
    use crate::fake::Answering;
    use crate::logitech_hidpp20::onboard::LedEffect;
    use crate::logitech_hidpp20::options::OptionValue;

    struct Mouse {
        is_awake: bool,
        is_ready: bool,
        active: u8,
        table: [u8; 25],
        sensors: Vec<Vec<u8>>,
        lights: Vec<Vec<u8>>,
        /// The profile of the last sensor block.
        named: usize,
        writes: usize,
    }

    fn answer(mouse: &mut Mouse, report: &[u8]) -> Option<Vec<u8>> {
        assert_eq!((report.len(), report[0]), (1 + REPORT_LEN, 0));
        let request = &report[1..];
        let data = &request[DATA..];
        let mut answer = vec![0; REPORT_LEN];
        answer[..2].copy_from_slice(&request[..2]);
        let mut say = |len: u8, bytes: &[u8]| {
            answer[2] = len;
            answer[DATA..DATA + bytes.len()].copy_from_slice(bytes);
        };
        if !mouse.is_ready {
            mouse.is_ready = true;
            assert_eq!(request[..5], [READ, INFO, 0, 0, 0]);
            say(3, &[0xEC, 0xFA, 3]);
            return Some(answer);
        }
        if !mouse.is_awake {
            say(3, &[0xEC, 0xFA, ASLEEP]);
            return Some(answer);
        }
        let at = usize::from(mouse.active - 1);
        match (request[0], request[1]) {
            (READ, INFO) => {
                assert_eq!(data[..4], KEY);
                let mut info = [0; INFO_LEN as usize];
                info[6..25].copy_from_slice(&mouse.sensors[at][..19]);
                info[37] = mouse.sensors[at][19];
                say(INFO_LEN, &info);
            }
            (READ, LIGHTING) => say(11, &mouse.lights[at]),
            (READ, TABLE) => say(25, &mouse.table),
            (READ, BATTERY) => say(4, &[0, 0, 0, 0, 0, 0, 81]),
            (WRITE, what) => {
                mouse.writes += 1;
                match (what, request[3]) {
                    (TABLE, 0) => assert_eq!(data[1..6], mouse.table[5 * usize::from(data[0] - 1)..][..5]),
                    (BLOCK, 0) => {
                        mouse.named = usize::from(data[0] - 1);
                        mouse.sensors[mouse.named] = data[..SENSOR_LEN].to_vec();
                    }
                    (BLOCK, 1) => mouse.lights[mouse.named] = data[..LIGHTS_LEN].to_vec(),
                    (SWITCH, 0) => mouse.active = data[0],
                    other => panic!("{other:?} is never sent"),
                }
                say(3, &[0xEC, 0xAC]);
            }
            other => panic!("{other:?} is never sent"),
        }
        Some(answer)
    }

    fn mouse() -> Answering<Mouse> {
        let mut table = [0; 25];
        table[0] = 1;
        table[5] = 1;
        let sensor = |profile| {
            let mut sensor = vec![profile, 0, 0, 1, 8, 0, 16, 0, 32, 0, 0, 0, 0, 0, 6, 7, 0x80, 0, 0, 3];
            sensor.truncate(SENSOR_LEN);
            sensor
        };
        Answering::new(
            Mouse {
                is_awake: true,
                is_ready: false,
                active: 1,
                table,
                sensors: (1..=5).map(sensor).collect(),
                lights: vec![vec![9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]; 5],
                named: 0,
                writes: 0,
            },
            answer,
        )
    }

    fn open(fake: &Answering<Mouse>) -> Result<SmallMouse, Error> {
        let mut link = KoneProAir::new(fake.clone());
        link.settle = Duration::ZERO;
        connect(link)
    }

    #[test]
    fn the_mouse_is_read_and_changed() {
        let fake = mouse();
        let mut mouse = open(&fake).unwrap();
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(81));
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("profile", 1),
            ("dpi-steps", 3),
            ("dpi-active", 2),
            ("dpi-step-3", 1600),
            ("report-rate", 1000),
            ("lift-off", 1),
            ("key-debounce", 3),
            ("light-effect", effect::AIMO),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        assert!(!options.iter().any(|option| option.id == "left-light"));

        mouse.set_option("profile", 2.into()).unwrap();
        mouse.set_option("dpi-steps", 4.into()).unwrap();
        mouse.set_option("dpi-step-4", 19000.into()).unwrap();
        mouse.set_option("light-effect", effect::STEADY.into()).unwrap();
        let color = Rgb::new(1, 2, 3);
        let fixed = OptionValue::Light(LedEffect::Fixed { color });
        mouse.set_option("right-light", fixed).unwrap();
        let state = fake.state();
        assert_eq!(state.sensors[1][4..14], [8, 0, 16, 0, 32, 0, 0x7C, 1, 0, 0]);
        assert_eq!(state.lights[1], [1, 0, 0, 100, 6, 0xFF, 0xFF, 0xFF, 1, 2, 3]);
        // The first profile is as it was.
        assert_eq!((state.sensors[0][FLAGS], state.lights[0][0]), (0x80, 9));
        assert_eq!(state.writes, 1 + 2 * 2 + 2 * 3);
    }

    #[test]
    fn an_unused_step_is_not_put_in_use() {
        let fake = mouse();
        let mut mouse = open(&fake).unwrap();
        assert!(mouse.set_option("dpi-active", 5.into()).is_err());
        assert!(mouse.set_option("profile", 4.into()).is_err());
        assert_eq!(fake.state().writes, 0);
    }

    #[test]
    fn a_mouse_asleep_is_a_silence() {
        let fake = mouse();
        fake.state().is_awake = false;
        assert!(is_silence(&open(&fake).err().unwrap()));
    }
}
