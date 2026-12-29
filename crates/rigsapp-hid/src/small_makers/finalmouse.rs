//! Finalmouse's mice: `[2 + length, 0x80 | command, length, data…]`. Asked for everything, the
//! mouse answers with a burst of reports, one per setting.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::field::Field;
use super::{DPI, Layout, Link, PROFILE, SmallMouse, silence};
use crate::battery::{BatteryLevel, BatteryStatus, Charging};
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::OptionKind;
use crate::transport::Transport;

pub const FINALMOUSE: u16 = 0x361D;
const ULTRALIGHT_X: u16 = 0x0100;
const STARLIGHT_X: [u16; 4] = [0x0300, 0x0301, 0x0310, 0x0311];
const LEN: usize = 63;

/// The report that carries the commands.
pub fn reports(product: u16) -> &'static [u8] {
    if product == ULTRALIGHT_X { &[4] } else { &[1] }
}

/// The report of the answers.
fn answers(product: u16) -> u8 {
    if product == ULTRALIGHT_X { 5 } else { 2 }
}

pub fn is_known(vendor: u16, product: u16) -> bool {
    vendor == FINALMOUSE && (product == ULTRALIGHT_X || STARLIGHT_X.contains(&product))
}

mod command {
    pub const DPI: u8 = 16;
    pub const RATE: u8 = 17;
    pub const MOTION_SYNC: u8 = 18;
    pub const RECEIVER_LIGHT: u8 = 20;
    pub const LIFT: u8 = 21;
    pub const SENSOR_LIFT: u8 = 25;
    pub const BRIGHTNESS: u8 = 26;
    pub const CLICKS: u8 = 31;
    pub const DEPTHS: u8 = 53;
    pub const COLOUR: u8 = 54;
    pub const PROFILE: u8 = 57;
    pub const EVERYTHING: u8 = 96;

    // Only heard.
    pub const DPI_TOO: u8 = 3;
    pub const RATE_TOO: u8 = 4;
    pub const VOLTAGE: u8 = 5;
    pub const CHARGING: u8 = 37;
    pub const PERCENT: u8 = 38;
}

/// All that is ever written. Restarting, pairing and calibrating are not among them.
const WRITTEN: [u8; 11] = [
    command::DPI,
    command::RATE,
    command::MOTION_SYNC,
    command::RECEIVER_LIGHT,
    command::LIFT,
    command::SENSOR_LIFT,
    command::BRIGHTNESS,
    command::CLICKS,
    command::DEPTHS,
    command::COLOUR,
    command::PROFILE,
];

pub struct Finalmouse<T: Transport> {
    transport: T,
    product: u16,
    heard: BTreeMap<u8, Vec<u8>>,
    /// When everything was last asked for: a page reads it once, not once a setting.
    asked: Option<Instant>,
    patience: Duration,
}

/// How long what was heard is believed.
const FRESH: Duration = Duration::from_millis(400);
/// The burst is over after this long without a report.
const QUIET: Duration = Duration::from_millis(80);

impl<T: Transport> Finalmouse<T> {
    pub fn new(transport: T, product: u16) -> Self {
        Self {
            transport,
            product,
            heard: BTreeMap::new(),
            asked: None,
            patience: Duration::from_secs(1),
        }
    }

    fn send(&mut self, command: u8, data: &[u8]) -> Result<(), Error> {
        let mut report = [0; 1 + LEN];
        let head = [
            reports(self.product)[0],
            2 + data.len() as u8,
            0x80 | command,
            data.len() as u8,
        ];
        report[..4].copy_from_slice(&head);
        report[4..4 + data.len()].copy_from_slice(data);
        Ok(self.transport.write(&report)?)
    }

    fn refresh(&mut self) -> Result<(), Error> {
        if self.asked.is_some_and(|asked| asked.elapsed() < FRESH) {
            return Ok(());
        }
        // What waits there may be old.
        while self.transport.read(Duration::ZERO)?.is_some() {}
        self.heard.clear();
        // Sent with nothing, a command asks.
        let asks: &[u8] = if self.product == ULTRALIGHT_X {
            &[command::LIFT]
        } else {
            &[
                command::PROFILE,
                command::CLICKS,
                command::DEPTHS,
                command::SENSOR_LIFT,
                command::COLOUR,
            ]
        };
        for ask in asks {
            self.send(*ask, &[])?;
        }
        self.send(command::EVERYTHING, &[])?;
        let end = Instant::now() + self.patience;
        while Instant::now() < end {
            let is_complete = self.heard.contains_key(&command::DPI) && self.heard.contains_key(&command::RATE);
            let wait = if is_complete { QUIET } else { end - Instant::now() };
            match self.transport.read(wait)? {
                Some(report) => self.hear(&report),
                None => break,
            }
        }
        if !self.heard.contains_key(&command::DPI) {
            return Err(silence());
        }
        self.asked = Some(Instant::now());
        Ok(())
    }

    fn hear(&mut self, report: &[u8]) {
        let [number, _, said, len, data @ ..] = report else {
            return;
        };
        if *number != answers(self.product) {
            return;
        }
        let said = match *said {
            command::DPI_TOO => command::DPI,
            command::RATE_TOO => command::RATE,
            said => said,
        };
        let data = &data[..data.len().min((*len).into())];
        self.heard.insert(said, data.to_vec());
    }
}

impl<T: Transport + Send> Link for Finalmouse<T> {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error> {
        self.refresh()?;
        let heard = self.heard.get(&(place as u8)).filter(|data| data.len() >= len);
        let heard = heard.ok_or_else(|| Error::Refused("the mouse says nothing of this setting".to_owned()))?;
        Ok(heard[..len].to_vec())
    }

    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error> {
        let command = place as u8;
        if !WRITTEN.contains(&command) {
            return Err(Error::Refused("this command is never sent to this mouse".to_owned()));
        }
        self.send(command, bytes)?;
        self.asked = None;
        Ok(())
    }

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        self.refresh()?;
        let percent = self.heard.get(&command::PERCENT).and_then(|data| data.first()).copied();
        let volts = self.heard.get(&command::VOLTAGE).and_then(|data| data.get(..2));
        let volts = volts.map(|volts| u16::from_le_bytes([volts[0], volts[1]]));
        let charging = self
            .heard
            .get(&command::CHARGING)
            .and_then(|data| data.first())
            .copied();
        let level = match (percent, volts) {
            (Some(percent @ 0..=100), _) => BatteryLevel::Percent(percent),
            (_, Some(volts)) => BatteryLevel::Percent(charge(volts)),
            _ => BatteryLevel::Unknown,
        };
        Ok(Some(BatteryStatus {
            feature: 0,
            level,
            charging: match charging {
                Some(1) => Charging::Charging,
                Some(_) => Charging::Discharging,
                None => Charging::Unknown(0xFF),
            },
            raw: [percent.unwrap_or(0xFF), charging.unwrap_or(0xFF), 0, 0],
        }))
    }
}

/// The battery's charge from its voltage, in thousandths of a volt.
fn charge(volts: u16) -> u8 {
    const CURVE: [(u16, u16); 7] = [
        (3000, 0),
        (3620, 5),
        (3660, 10),
        (3740, 25),
        (3880, 50),
        (4170, 75),
        (4380, 100),
    ];
    let above = CURVE.iter().position(|(known, _)| *known > volts);
    let percent = match above {
        None => 100,
        Some(0) => 0,
        Some(next) => {
            let ((low, from), (high, to)) = (CURVE[next - 1], CURVE[next]);
            from + (volts - low) * (to - from) / (high - low)
        }
    };
    percent as u8
}

pub fn connect<T: Transport + Send + 'static>(mut link: Finalmouse<T>) -> Result<SmallMouse, Error> {
    link.refresh()?;
    let is_starlight = link.product != ULTRALIGHT_X;
    let profiles = link.heard.get(&command::PROFILE).and_then(|data| data.get(1)).copied();
    let is_wired = [0x0310, 0x0311].contains(&link.product);
    let mut fields = Vec::new();
    if let Some(profiles @ 2..=5) = profiles {
        let numbers: Vec<(u8, i32)> = (0..profiles).map(|number| (number, i32::from(number) + 1)).collect();
        fields.push(Field::codes(PROFILE, (command::PROFILE.into(), 1), 0, &numbers));
    }
    fields.push(word(DPI, command::DPI, 0, 2, (50, 26_000, 1)));
    if is_starlight {
        starlight(&mut fields);
    } else {
        fields.push(Field::new(
            "report-rate",
            OptionKind::Choice(vec![500, 1000, 2000, 4000, 8000]),
            (command::RATE.into(), 2),
            |bytes| Some(u16::from_le_bytes([bytes[0], bytes[1]]).into()),
            |bytes, rate| {
                bytes.copy_from_slice(&u16::try_from(rate).ok()?.to_le_bytes());
                Some(())
            },
        ));
        fields.push(Field::codes(
            "lift-off-mm",
            (command::LIFT.into(), 1),
            0,
            &[(1, 10), (2, 20)],
        ));
        fields.push(Field::switch("motion-sync", (command::MOTION_SYNC.into(), 1), 0));
    }
    if !is_wired {
        let shows: &[(u8, i32)] = &[(0, 0), (1, 2), (2, 4), (4, 5)];
        fields.push(Field::codes(
            "receiver-light",
            (command::RECEIVER_LIGHT.into(), 1),
            0,
            &shows[..if is_starlight { 4 } else { 3 }],
        ));
    }
    let layout = Layout {
        maker: "Finalmouse",
        name: if is_starlight { "Starlight X" } else { "UltralightX" }.to_owned(),
        fields,
        has_battery: true,
        probes: true,
        ..Layout::default()
    };
    Ok(SmallMouse::new(link, layout))
}

/// Two bytes at `at` of the `len` a command holds, the low one first.
fn word(id: &str, command: u8, at: usize, len: usize, (min, max, step): (i32, i32, i32)) -> Field {
    Field::new(
        id,
        OptionKind::Range { min, max, step },
        (command.into(), len),
        move |bytes| Some(i32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]))),
        move |bytes, value| {
            bytes[at..at + 2].copy_from_slice(&u16::try_from(value).ok()?.to_le_bytes());
            Some(())
        },
    )
}

/// Its sensor's heights, and its buttons, which feel how far they are pressed.
fn starlight(fields: &mut Vec<Field>) {
    let mut heights: Vec<(u8, i32)> = (7..=17)
        .filter(|height| *height != 10)
        .map(|height| (height, height.into()))
        .collect();
    heights.extend([(2, 10), (3, 20)]);
    heights.sort_unstable_by_key(|(_, height)| *height);
    fields.push(Field::codes(
        "lift-off-mm",
        (command::SENSOR_LIFT.into(), 1),
        0,
        &heights,
    ));
    // The right button comes first.
    for (at, side) in [(1, "left"), (0, "right")] {
        let clicks = (command::CLICKS.into(), 6);
        fields.push(Field::switch(format!("{side}-analog"), clicks, at));
        fields.push(word(
            &format!("{side}-click-depth"),
            command::DEPTHS,
            2 * at,
            8,
            (1, 40, 1),
        ));
        fields.push(word(
            &format!("{side}-rapid-depth"),
            command::DEPTHS,
            4 + 2 * at,
            8,
            (150, 250, 10),
        ));
        fields.push(Field::codes(
            format!("{side}-release"),
            clicks,
            2 + at,
            &[(0, 0), (1, 1), (2, 2)],
        ));
        // 0 is on.
        fields.push(Field::codes(
            format!("{side}-intent"),
            clicks,
            4 + at,
            &[(1, 0), (0, 1)],
        ));
    }
    fields.push(Field::colour("receiver-colour", (command::COLOUR.into(), 3), 0, |_| ()));
    fields.push(Field::range(
        "receiver-brightness",
        (command::BRIGHTNESS.into(), 1),
        0,
        (0, 255, 5),
        1,
    ));
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::super::number_of;
    use super::*;
    use crate::transport::TransportError;

    /// Everything it holds, said again each time it is asked.
    #[derive(Clone)]
    struct Mouse {
        product: u16,
        held: Arc<Mutex<BTreeMap<u8, Vec<u8>>>>,
        says: VecDeque<Vec<u8>>,
    }

    impl Transport for Mouse {
        fn can_write(&self, report_id: u8) -> bool {
            reports(self.product).contains(&report_id)
        }

        fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
            assert_eq!((report.len(), report[1]), (64, 2 + report[3]));
            let (said, data) = (report[2] & 0x7F, &report[4..4 + usize::from(report[3])]);
            let mut held = self.held.lock().unwrap();
            if !data.is_empty() {
                held.insert(said, data.to_vec());
            } else if said == command::EVERYTHING {
                for (said, data) in held.iter() {
                    let said = if self.product == ULTRALIGHT_X && *said == 16 {
                        3
                    } else {
                        *said
                    };
                    let len = data.len() as u8;
                    self.says
                        .push_back([&[answers(self.product), 2 + len, said, len][..], data].concat());
                }
            }
            Ok(())
        }

        fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
            Ok(self.says.pop_front())
        }
    }

    fn open(product: u16, held: &[(u8, &[u8])]) -> (SmallMouse, Mouse) {
        let mouse = Mouse {
            product,
            held: Arc::new(Mutex::new(
                held.iter().map(|(said, data)| (*said, data.to_vec())).collect(),
            )),
            says: VecDeque::new(),
        };
        (connect(Finalmouse::new(mouse.clone(), product)).unwrap(), mouse)
    }

    #[test]
    fn an_ultralight_x() {
        let held: &[(u8, &[u8])] = &[
            (16, &[0x40, 6]),
            (17, &[0x40, 0x1F]),
            (18, &[1]),
            (20, &[1]),
            (21, &[1]),
            (5, &[0x28, 0x0F]),
        ];
        let (mut mouse, fake) = open(0x0100, held);
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("dpi", 1600),
            ("report-rate", 8000),
            ("lift-off-mm", 10),
            ("receiver-light", 2),
        ] {
            assert_eq!(number_of(&options, id), Some(value), "{id}");
        }
        assert_eq!(mouse.battery().unwrap().unwrap().level, BatteryLevel::Percent(50));
        mouse.set_option("dpi", 850.into()).unwrap();
        assert_eq!(fake.held.lock().unwrap()[&16], [0x52, 3]);
    }

    #[test]
    fn a_starlight_x_has_analog_clicks() {
        let held: &[(u8, &[u8])] = &[
            (16, &[0x20, 3]),
            (17, &[0x40, 0x1F]),
            (25, &[2]),
            (31, &[0, 1, 0, 2, 1, 0]),
            (53, &[20, 0, 10, 0, 220, 0, 200, 0, 9, 9, 9, 9]),
            (57, &[1, 3]),
        ];
        let (mut mouse, fake) = open(0x0300, held);
        let image = mouse.read_image().unwrap();
        let options = mouse.options(&image);
        for (id, value) in [
            ("profile", Some(2)),
            ("lift-off-mm", Some(10)),
            ("left-analog", Some(1)),
            ("right-analog", Some(0)),
            ("left-click-depth", Some(10)),
            ("left-rapid-depth", Some(200)),
            ("left-release", Some(2)),
            ("left-intent", Some(1)),
            ("report-rate", None),
        ] {
            assert_eq!(number_of(&options, id), value, "{id}");
        }
        mouse.set_option("right-click-depth", 5.into()).unwrap();
        assert_eq!(fake.held.lock().unwrap()[&53], [5, 0, 10, 0, 220, 0, 200, 0]);
        assert_eq!((charge(2900), charge(3700), charge(4400)), (0, 17, 100));
    }
}
