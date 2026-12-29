use std::collections::VecDeque;
use std::time::Duration;

use crate::logitech_hidpp20::onboard::{
    LED_EFFECT_LEN, LED_SLOT_COUNT, OnboardBackup, OnboardMemory, Sector, crc16_ccitt, parse_directory, sector_crc_ok,
};
use crate::transport::{Transport, TransportError};

pub const G502_BACKUP: &str = include_str!("../logitech_hidpp20/onboard/testdata/g502-hero-sample.toml");

const REPORT_SHORT: u8 = 0x10;
const REPORT_LONG: u8 = 0x11;
const REPORT_LONG_LEN: usize = 20;
const ERROR_INDEX: u8 = 0xFF;

// What a receiver answers for itself and its empty slots: HID++ 1.0 errors.
const HIDPP10_ERROR: u8 = 0x8F;
const HIDPP10_INVALID_SUB_ID: u8 = 0x01;
const HIDPP10_UNKNOWN_DEVICE: u8 = 0x08;

// HID++ 2.0 error codes.
const INVALID_ARGUMENT: u8 = 0x02;
const OUT_OF_RANGE: u8 = 0x03;
const INVALID_FEATURE_INDEX: u8 = 0x06;
const INVALID_FUNCTION: u8 = 0x07;

const ROOT: u16 = 0x0000;
const DEVICE_INFORMATION: u16 = 0x0003;
const DEVICE_NAME: u16 = 0x0005;
const ADJUSTABLE_DPI: u16 = 0x2201;
const REPORT_RATE: u16 = 0x8060;
const COLOR_LED_EFFECTS: u16 = 0x8070;
const ANALOG_BUTTONS: u16 = 0x1B0C;
const EXTENDED_DPI: u16 = 0x2202;
const EXTENDED_REPORT_RATE: u16 = 0x8061;
const ONBOARD_PROFILES: u16 = 0x8100;

const G502_FEATURES: [u16; 19] = [
    0x0000, 0x0001, 0x8070, 0x0003, 0x0005, 0x1300, 0x18A1, 0x1E00, 0x1E22, 0x1EB0, 0x2201, 0x8060, 0x8100, 0x8110,
    0x00C2, 0x1801, 0x1802, 0x1806, 0x18B1,
];

const G502X_FEATURES: [u16; 29] = [
    0x0000, 0x0001, 0x0003, 0x0005, 0x1D4B, 0x0020, 0x1004, 0x2201, 0x2121, 0x8100, 0x8110, 0x8060, 0x1500, 0x1802,
    0x1803, 0x1806, 0x1811, 0x1805, 0x1830, 0x1875, 0x1861, 0x1890, 0x18A1, 0x1801, 0x1E00, 0x1E22, 0x1EB0, 0x18B1,
    0x18C0,
];

/// The features of a PRO X2 SUPERSTRIKE that matter here, from the documentation (none was
/// tried): neither 0x2201, 0x8060 nor 0x8070, which older mice have instead.
const SUPERSTRIKE_FEATURES: [u16; 10] = [
    0x0000, 0x0001, 0x0003, 0x0005, 0x1004, 0x1B0C, 0x2202, 0x8061, 0x8090, 0x8100,
];

/// Its DPI values: 100 to 44000 in steps of 50.
const SUPERSTRIKE_DPI_LIST: [u8; 8] = [0x00, 0x64, 0xE0, 0x32, 0xAB, 0xE0, 0x00, 0x00];

/// Reply to getSensorDpiList for sensor 0: 100 to 25600 DPI in steps of 50.
const G502_DPI_LIST: [u8; 6] = [0x00, 0x64, 0xE0, 0x32, 0x64, 0x00];

/// Profile offsets the simulated firmware reads when it loads a profile.
const PROFILE_RATE: usize = 0;
const PROFILE_DEFAULT_SLOT: usize = 1;
const PROFILE_DPI: usize = 3;
const PROFILE_LEDS: usize = 208;
/// The first profile format with a vertical DPI and a rate for each connection.
const SECOND_LAYOUT: u8 = 6;

/// An onboard profile of a PRO X2 SUPERSTRIKE (format 8), made from the documentation: 8000 Hz
/// wireless, 1000 Hz wired, DPI 800 / 1200 / 1600, two buttons that measure how far they are
/// pressed.
pub fn superstrike_profile() -> Vec<u8> {
    let mut bytes = vec![0xFF; 255];
    bytes[..4].copy_from_slice(&[6, 3, 1, 0]);
    bytes[4..29].fill(0);
    for (slot, dpi) in [800_u16, 1200, 1600].into_iter().enumerate() {
        let [low, high] = dpi.to_le_bytes();
        bytes[4 + 5 * slot..9 + 5 * slot].copy_from_slice(&[low, high, low, high, 2]);
    }
    bytes[34] = 0;

    bytes[38..44].copy_from_slice(&[20, 9, 12, 20, 8, 12]);
    bytes[44..48].copy_from_slice(&[0x3C, 0x00, 0x2C, 0x01]);
    bytes[48..52].copy_from_slice(&[0x80, 0x01, 0x00, 0x01]);
    bytes[52..56].copy_from_slice(&[0x80, 0x01, 0x00, 0x02]);
    let end = bytes.len() - 2;
    let crc = crc16_ccitt(&bytes[..end]);
    bytes[end..].copy_from_slice(&crc.to_be_bytes());
    bytes
}

/// One lighting zone (feature 0x8070).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimulatedZone {
    /// 1 primary, 2 logo…
    pub location: u16,
    /// The effect IDs the zone lists.
    pub effect_ids: Vec<u16>,
    /// The effect shown now (11 bytes, as in a profile).
    pub shown: [u8; LED_EFFECT_LEN],
}

/// A sector write under way (memoryAddrWrite received).
#[derive(Debug, Clone)]
struct PendingWrite {
    sector: Sector,
    size: usize,
    data: Vec<u8>,
}

/// See the module's documentation.
#[derive(Debug, Clone)]
pub struct SimulatedMouse {
    /// Feature IDs by index (Root at 0).
    features: Vec<u16>,
    /// The name it gives itself (feature 0x0005).
    pub name: String,
    /// Reached through a receiver, in this slot; `None`: plugged in directly.
    pub receiver_slot: Option<u8>,
    /// Behind its receiver, it does not answer.
    pub asleep: bool,
    /// Its receiver then answers for it as for an empty slot (046D:C547).
    pub asleep_as_empty: bool,
    pub memory: OnboardMemory,
    /// 1 onboard, 2 host (driven by software).
    pub mode: u8,
    /// Page of the active profile.
    pub active_page: u8,
    /// Active DPI slot of the active profile (0-based).
    pub dpi_index: u8,
    pub sensor_dpi: u16,
    pub default_dpi: u16,
    dpi_list: Vec<u8>,
    /// Bit n = an interval of n + 1 ms is supported.
    pub report_intervals: u8,
    pub report_interval: u8,
    /// Newer mice: the vertical DPI, the lift-off distance and the index of the report rate.
    pub sensor_dpi_y: u16,
    pub lift_off: u8,
    pub report_rate: u8,
    pub zones: Vec<SimulatedZone>,
    /// The zone each LED slot of a profile lights (the G502: slot 0 = logo = zone 1).
    pub led_slot_zones: [u8; LED_SLOT_COUNT],
    pub unit_id: [u8; 4],
    /// Its product IDs, by a receiver and by its cable; `None`: it does not say.
    pub product_ids: Option<[u16; 2]>,
    /// Loads the active profile again after a memory write, as the G502 HERO does.
    pub reloads_after_write: bool,
    write: Option<PendingWrite>,
    /// Every request received, in order: (feature ID, function, the 16 parameter bytes).
    pub requests: Vec<(u16, u8, Vec<u8>)>,
    inbox: VecDeque<Vec<u8>>,
}

impl SimulatedMouse {
    pub fn g502() -> Self {
        let backup = OnboardBackup::from_text(G502_BACKUP).expect("valid test backup");
        let mut mouse = Self {
            features: G502_FEATURES.to_vec(),
            name: "G502 HERO Gaming Mouse".to_owned(),
            receiver_slot: None,
            asleep: false,
            asleep_as_empty: false,
            memory: backup.memory,
            mode: 1,
            active_page: 2,
            dpi_index: 0,
            sensor_dpi: 0,
            default_dpi: 1000,
            dpi_list: G502_DPI_LIST.to_vec(),
            report_intervals: 0x8B,
            report_interval: 1,
            sensor_dpi_y: 0,
            lift_off: 0,
            report_rate: 3,
            zones: vec![
                SimulatedZone {
                    location: 1,
                    effect_ids: vec![0x00, 0x01, 0x0A, 0x03],
                    shown: [0; LED_EFFECT_LEN],
                },
                SimulatedZone {
                    location: 2,
                    effect_ids: vec![0x00, 0x01, 0x0A, 0x03],
                    shown: [0; LED_EFFECT_LEN],
                },
            ],
            led_slot_zones: [1, 0],
            unit_id: [0x12, 0x34, 0x56, 0x78],
            product_ids: None,
            reloads_after_write: true,
            write: None,
            requests: Vec::new(),
            inbox: VecDeque::new(),
        };
        mouse.load_active_profile(None);
        mouse
    }

    pub fn g502x() -> Self {
        const SECTOR_SIZE: u16 = 255;
        let mut mouse = Self::g502();
        mouse.features = G502X_FEATURES.to_vec();
        mouse.name = "G502 X LIGHTSPEED".to_owned();
        mouse.receiver_slot = Some(1);
        mouse.zones.clear();
        mouse.memory.description.profile_format = 3;
        mouse.memory.description.sector_size = SECTOR_SIZE;
        for data in &mut mouse.memory.sectors {
            let sealed = sector_crc_ok(&data.bytes);
            data.bytes.truncate(usize::from(SECTOR_SIZE));
            if sealed {
                let end = data.bytes.len() - 2;
                let crc = crc16_ccitt(&data.bytes[..end]);
                data.bytes[end..].copy_from_slice(&crc.to_be_bytes());
            }
        }
        mouse
    }

    /// A PRO X2 SUPERSTRIKE plugged in by its cable, from the documentation: none was tried.
    /// Every profile, and the factory one, is [`superstrike_profile`].
    pub fn superstrike() -> Self {
        let mut mouse = Self::g502x();
        mouse.features = SUPERSTRIKE_FEATURES.to_vec();
        mouse.name = "PRO X2 SUPERSTRIKE".to_owned();
        mouse.receiver_slot = None;
        mouse.dpi_list = SUPERSTRIKE_DPI_LIST.to_vec();
        mouse.memory.description.profile_format = 8;
        mouse.memory.description.button_count = 5;
        // Neither G-shift nor DPI shift.
        mouse.memory.description.mechanical_layout = 0;
        for data in &mut mouse.memory.sectors {
            if (1..=5).contains(&data.sector.page()) {
                data.bytes = superstrike_profile();
            }
        }
        mouse.load_active_profile(None);
        mouse
    }

    /// The bytes of a sector.
    pub fn sector(&self, sector: Sector) -> &[u8] {
        self.memory.sector(sector).expect("a sector of the simulated memory")
    }

    /// Replaces the bytes of a sector, as another program would have written them.
    pub fn set_sector(&mut self, sector: Sector, bytes: Vec<u8>) {
        let data = self
            .memory
            .sectors
            .iter_mut()
            .find(|data| data.sector == sector)
            .expect("a sector of the simulated memory");
        data.bytes = bytes;
    }

    /// The requests received for `feature` function `function`.
    pub fn calls(&self, feature: u16, function: u8) -> usize {
        self.requests
            .iter()
            .filter(|(id, number, _)| *id == feature && *number == function)
            .count()
    }

    /// The sectors written so far, in order (one per memoryAddrWrite).
    pub fn sectors_written(&self) -> Vec<Sector> {
        self.requests
            .iter()
            .filter(|(id, function, _)| *id == ONBOARD_PROFILES && *function == 0x6)
            .map(|(_, _, params)| Sector::from_raw(u16::from_be_bytes([params[0], params[1]])))
            .collect()
    }

    /// Forgets the requests received so far.
    pub fn clear_requests(&mut self) {
        self.requests.clear();
    }

    /// Loads the active profile, as the firmware does when a profile becomes active (`keep`:
    /// the DPI slot to keep if the profile still uses it, after a memory write).
    fn load_active_profile(&mut self, keep: Option<u8>) {
        let Some(bytes) = self
            .memory
            .sector(Sector::writable(self.active_page))
            .map(<[u8]>::to_vec)
        else {
            return;
        };
        if self.second_layout() {
            // Plugged in by its cable: the second rate is the one in use.
            self.report_rate = bytes[1];
            let slot = keep
                .filter(|&slot| second_slot(&bytes, slot).is_some())
                .unwrap_or(bytes[2]);
            self.dpi_index = slot;
            self.use_second_slot(&bytes, slot);
            return;
        }
        self.report_interval = bytes[PROFILE_RATE];
        let slot = keep
            .filter(|&slot| slot_dpi(&bytes, slot).is_some())
            .unwrap_or(bytes[PROFILE_DEFAULT_SLOT]);
        self.dpi_index = slot;
        if let Some(dpi) = slot_dpi(&bytes, slot) {
            self.sensor_dpi = dpi;
        }
        for (slot, &zone) in self.led_slot_zones.iter().enumerate() {
            let offset = PROFILE_LEDS + LED_EFFECT_LEN * slot;
            if let Some(zone) = self.zones.get_mut(usize::from(zone)) {
                zone.shown.copy_from_slice(&bytes[offset..offset + LED_EFFECT_LEN]);
            }
        }
    }

    fn second_layout(&self) -> bool {
        (SECOND_LAYOUT..=8).contains(&self.memory.description.profile_format)
    }

    /// Takes the DPI and the lift-off distance of a slot; `false` if it is unused.
    fn use_second_slot(&mut self, bytes: &[u8], slot: u8) -> bool {
        let Some((x, y, lift_off)) = second_slot(bytes, slot) else {
            return false;
        };
        (self.sensor_dpi, self.sensor_dpi_y, self.lift_off) = (x, y, lift_off);
        true
    }

    fn page_enabled(&self, page: u8) -> bool {
        self.memory
            .sector(Sector::DIRECTORY)
            .map(parse_directory)
            .unwrap_or_default()
            .iter()
            .any(|entry| entry.sector == Sector::writable(page) && entry.enabled)
    }

    /// Answers one request: `Ok` with the reply's parameters, or `Err` with an error code.
    fn answer(&mut self, feature: u16, function: u8, params: &[u8; 16]) -> Result<Vec<u8>, u8> {
        match (feature, function) {
            (ROOT, 0x0) => {
                let wanted = u16::from_be_bytes([params[0], params[1]]);
                let index = self.features.iter().position(|&id| id == wanted).unwrap_or(0);
                Ok(vec![u8::try_from(index).unwrap_or(0), 0, 0])
            }
            (ROOT, 0x1) => Ok(vec![4, 2, params[2]]),
            (DEVICE_INFORMATION, 0x0) => {
                let mut reply = vec![0];
                reply.extend_from_slice(&self.unit_id);
                // Its IDs: by a receiver, then by its cable.
                if let Some([wireless, wired]) = self.product_ids {
                    reply.extend_from_slice(&[0, 0x0C]);
                    reply.extend_from_slice(&wireless.to_be_bytes());
                    reply.extend_from_slice(&wired.to_be_bytes());
                }
                Ok(reply)
            }
            (DEVICE_NAME, 0x0) => Ok(vec![u8::try_from(self.name.len()).unwrap_or(0)]),
            (DEVICE_NAME, 0x1) => {
                let rest = self.name.as_bytes().get(usize::from(params[0])..).ok_or(OUT_OF_RANGE)?;
                Ok(rest[..rest.len().min(16)].to_vec())
            }
            // A mouse.
            (DEVICE_NAME, 0x2) => Ok(vec![3]),
            (ADJUSTABLE_DPI, 0x0) => Ok(vec![1]),
            (ADJUSTABLE_DPI, 0x1) if params[0] == 0 => {
                let mut reply = vec![0];
                reply.extend_from_slice(&self.dpi_list);
                Ok(reply)
            }
            (ADJUSTABLE_DPI, 0x2) if params[0] == 0 => {
                let mut reply = vec![0];
                reply.extend_from_slice(&self.sensor_dpi.to_be_bytes());
                reply.extend_from_slice(&self.default_dpi.to_be_bytes());
                Ok(reply)
            }
            (ADJUSTABLE_DPI, 0x3) if params[0] == 0 => {
                self.sensor_dpi = u16::from_be_bytes([params[1], params[2]]);
                Ok(params[..3].to_vec())
            }
            (EXTENDED_DPI, 0x0) => Ok(vec![1]),
            // A vertical DPI and a lift-off distance.
            (EXTENDED_DPI, 0x1) if params[0] == 0 => Ok(vec![0, 0, 0x03]),
            (EXTENDED_DPI, 0x2) if params[0] == 0 && params[2] == 0 => {
                let mut reply = params[..3].to_vec();
                reply.extend_from_slice(&self.dpi_list);
                Ok(reply)
            }
            (EXTENDED_DPI, 0x5) if params[0] == 0 => {
                let mut reply = vec![0];
                for dpi in [self.sensor_dpi, self.default_dpi, self.sensor_dpi_y, self.default_dpi] {
                    reply.extend_from_slice(&dpi.to_be_bytes());
                }
                reply.push(self.lift_off);
                Ok(reply)
            }
            (EXTENDED_DPI, 0x6) if params[0] == 0 => {
                self.sensor_dpi = u16::from_be_bytes([params[1], params[2]]);
                self.sensor_dpi_y = u16::from_be_bytes([params[3], params[4]]);
                self.lift_off = params[5];
                Ok(params[..6].to_vec())
            }
            // 125 to 1000 Hz by the cable, up to 8000 Hz by the receiver.
            (EXTENDED_REPORT_RATE, 0x1) => Ok(vec![0, if params[0] == 0 { 0x0F } else { 0x7F }]),
            (EXTENDED_REPORT_RATE, 0x2) => Ok(vec![self.report_rate]),
            // Ten click points, five steps of rapid trigger, six of haptics (0 to 5).
            (ANALOG_BUTTONS, 0x0) => Ok(vec![2, 0, 10 << 2, 5 << 2, 5 << 2]),
            (REPORT_RATE, 0x0) => Ok(vec![self.report_intervals]),
            (REPORT_RATE, 0x1) => Ok(vec![self.report_interval]),
            (REPORT_RATE, 0x2) => {
                // Seen on the G502 HERO: the rate belongs to the profile in onboard mode.
                if self.mode == 1 {
                    return Err(INVALID_ARGUMENT);
                }
                self.report_interval = params[0];
                Ok(Vec::new())
            }
            (COLOR_LED_EFFECTS, 0x0) => Ok(vec![u8::try_from(self.zones.len()).unwrap_or(0), 0, 0, 0, 0]),
            (COLOR_LED_EFFECTS, 0x1) => {
                let zone = self.zones.get(usize::from(params[0])).ok_or(OUT_OF_RANGE)?;
                let [high, low] = zone.location.to_be_bytes();
                Ok(vec![
                    params[0],
                    high,
                    low,
                    u8::try_from(zone.effect_ids.len()).unwrap_or(0),
                    0x03,
                ])
            }
            (COLOR_LED_EFFECTS, 0x2) => {
                let zone = self.zones.get(usize::from(params[0])).ok_or(OUT_OF_RANGE)?;
                let id = *zone.effect_ids.get(usize::from(params[1])).ok_or(OUT_OF_RANGE)?;
                let [high, low] = id.to_be_bytes();
                Ok(vec![params[0], params[1], high, low, 0, 0, 0x1F, 0x40])
            }
            (COLOR_LED_EFFECTS, 0x3) => {
                let zone = self.zones.get_mut(usize::from(params[0])).ok_or(OUT_OF_RANGE)?;
                let id = zone.effect_ids.get(usize::from(params[1])).copied();
                let Some(id) = id.and_then(|id| u8::try_from(id).ok()) else {
                    return Err(INVALID_ARGUMENT);
                };
                if params[1 + LED_EFFECT_LEN] != 0 {
                    return Err(INVALID_ARGUMENT);
                }
                zone.shown[0] = id;
                zone.shown[1..].copy_from_slice(&params[2..=LED_EFFECT_LEN]);
                Ok(Vec::new())
            }
            (COLOR_LED_EFFECTS, 0xE) => {
                let zone = self.zones.get(usize::from(params[0])).ok_or(OUT_OF_RANGE)?;
                let mut reply = vec![params[0]];
                reply.extend_from_slice(&zone.shown);
                Ok(reply)
            }
            (ONBOARD_PROFILES, function) => self.onboard(function, params),
            _ => Err(INVALID_FUNCTION),
        }
    }

    /// Feature 0x8100, Onboard profiles.
    fn onboard(&mut self, function: u8, params: &[u8; 16]) -> Result<Vec<u8>, u8> {
        let description = self.memory.description;
        let size = usize::from(description.sector_size);
        match function {
            0x0 => {
                let [size_high, size_low] = description.sector_size.to_be_bytes();
                Ok(vec![
                    description.memory_model,
                    description.profile_format,
                    description.macro_format,
                    description.profile_count,
                    description.profile_count_oob,
                    description.button_count,
                    description.sector_count,
                    size_high,
                    size_low,
                    description.mechanical_layout,
                    description.connector,
                ])
            }
            0x2 => Ok(vec![self.mode]),
            0x3 => {
                let page = params[1];
                if params[0] != 0 || !(1..=description.profile_count).contains(&page) || !self.page_enabled(page) {
                    return Err(INVALID_ARGUMENT);
                }
                // The active profile is not loaded again (live changes stay).
                if page != self.active_page {
                    self.active_page = page;
                    self.load_active_profile(None);
                }
                Ok(Vec::new())
            }
            0x4 => Ok(vec![0, self.active_page]),
            0x5 => {
                let sector = Sector::from_raw(u16::from_be_bytes([params[0], params[1]]));
                let offset = usize::from(u16::from_be_bytes([params[2], params[3]]));
                let bytes = self.memory.sector(sector).ok_or(INVALID_ARGUMENT)?;
                bytes
                    .get(offset..offset + 16)
                    .map(<[u8]>::to_vec)
                    .ok_or(INVALID_ARGUMENT)
            }
            0x6 => {
                let sector = Sector::from_raw(u16::from_be_bytes([params[0], params[1]]));
                let offset = u16::from_be_bytes([params[2], params[3]]);
                let length = usize::from(u16::from_be_bytes([params[4], params[5]]));
                if sector.is_rom() || sector.page() >= description.sector_count || offset != 0 || length != size {
                    return Err(INVALID_ARGUMENT);
                }
                self.write = Some(PendingWrite {
                    sector,
                    size: length,
                    data: Vec::with_capacity(length),
                });
                Ok(Vec::new())
            }
            0x7 => {
                let write = self.write.as_mut().ok_or(INVALID_ARGUMENT)?;
                let left = write.size - write.data.len();
                if left == 0 {
                    return Err(INVALID_ARGUMENT);
                }
                // What goes past the announced length is left out.
                write.data.extend_from_slice(&params[..left.min(16)]);
                Ok(Vec::new())
            }
            0x8 => {
                let write = self.write.take().ok_or(INVALID_ARGUMENT)?;
                if write.data.len() != write.size {
                    return Err(INVALID_ARGUMENT);
                }
                self.set_sector(write.sector, write.data);
                if self.reloads_after_write {
                    self.load_active_profile(Some(self.dpi_index));
                }
                Ok(Vec::new())
            }
            0xB => Ok(vec![self.dpi_index]),
            0xC => {
                let bytes = self.sector(Sector::writable(self.active_page)).to_vec();
                if self.second_layout() {
                    if !self.use_second_slot(&bytes, params[0]) {
                        return Err(INVALID_ARGUMENT);
                    }
                    self.dpi_index = params[0];
                    return Ok(Vec::new());
                }
                let dpi = slot_dpi(&bytes, params[0]).ok_or(INVALID_ARGUMENT)?;
                self.dpi_index = params[0];
                self.sensor_dpi = dpi;
                Ok(Vec::new())
            }
            _ => Err(INVALID_FUNCTION),
        }
    }

    fn receive(&mut self, report: &[u8]) {
        assert_eq!(report.len(), REPORT_LONG_LEN, "the simulated mouse takes long reports");
        assert_eq!(report[0], REPORT_LONG, "the simulated mouse takes long reports");
        let (device, index, function_and_sw_id) = (report[1], report[2], report[3]);
        if let Some(slot) = self.receiver_slot {
            if device != slot || (self.asleep && self.asleep_as_empty) {
                let code = if device == 0xFF {
                    HIDPP10_INVALID_SUB_ID
                } else {
                    HIDPP10_UNKNOWN_DEVICE
                };
                self.inbox.push_back(vec![
                    REPORT_SHORT,
                    device,
                    HIDPP10_ERROR,
                    index,
                    function_and_sw_id,
                    code,
                    0,
                ]);
                return;
            }
            if self.asleep {
                return;
            }
        }
        let mut params = [0; 16];
        params.copy_from_slice(&report[4..]);
        let function = function_and_sw_id >> 4;
        let answer = match self.features.get(usize::from(index)).copied() {
            Some(feature) => {
                self.requests.push((feature, function, params.to_vec()));
                self.answer(feature, function, &params)
            }
            None => Err(INVALID_FEATURE_INDEX),
        };
        let mut reply = match answer {
            Ok(reply) => {
                let mut bytes = vec![REPORT_LONG, device, index, function_and_sw_id];
                bytes.extend_from_slice(&reply);
                bytes
            }
            Err(code) => vec![REPORT_LONG, device, ERROR_INDEX, index, function_and_sw_id, code],
        };
        reply.resize(REPORT_LONG_LEN, 0);
        self.inbox.push_back(reply);
    }
}

/// DPI of slot `slot` in a profile's bytes; `None` if unused.
fn slot_dpi(profile: &[u8], slot: u8) -> Option<u16> {
    let offset = PROFILE_DPI + 2 * usize::from(slot);
    match u16::from_le_bytes([*profile.get(offset)?, *profile.get(offset + 1)?]) {
        0x0000 | 0xFFFF => None,
        dpi => Some(dpi),
    }
}

/// The DPI in both directions and the lift-off distance of a slot of the second layout.
fn second_slot(profile: &[u8], slot: u8) -> Option<(u16, u16, u8)> {
    let at = 4 + 5 * usize::from(slot.min(5));
    let word = |at: usize| u16::from_le_bytes([profile[at], profile[at + 1]]);
    let x = word(at);
    (slot < 5 && !matches!(x, 0x0000 | 0xFFFF)).then(|| (x, word(at + 2), profile[at + 4]))
}

impl Transport for SimulatedMouse {
    fn can_write(&self, report_id: u8) -> bool {
        report_id == REPORT_LONG
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.receive(report);
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        // An empty inbox behaves like an expired timeout, without actually waiting.
        Ok(self.inbox.pop_front())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logitech_hidpp20::onboard::{LedEffect, Profile};
    use crate::logitech_hidpp20::{Error, Hidpp20Device, Hidpp20ErrorCode, OnboardMode, Slot};

    fn device() -> Hidpp20Device<SimulatedMouse> {
        Hidpp20Device::new(SimulatedMouse::g502(), 0xFF)
    }

    #[test]
    fn reads_like_the_g502() {
        let mut device = device();
        assert_eq!(device.onboard_mode().unwrap(), OnboardMode::Onboard);
        assert_eq!(device.onboard_current_profile().unwrap().number(), 2);
        let description = device.onboard_description().unwrap();
        assert_eq!((description.profile_count, description.button_count), (5, 11));
        assert!(device.dpi_list(0).unwrap().contains(25600));
        assert_eq!(
            device.report_intervals().unwrap().iter().collect::<Vec<_>>(),
            [1, 2, 4, 8]
        );
        assert_eq!(device.led_zone_effect_ids(1).unwrap(), [0x00, 0x01, 0x0A, 0x03]);
        let memory = device.read_onboard_memory().unwrap();
        assert_eq!(
            memory,
            OnboardBackup::from_text(G502_BACKUP).unwrap().memory,
            "the whole memory reads back"
        );
        // The live state comes from profile 2.
        let profile = Profile::parse(2, device.read_sector(Sector::writable(2), 256).unwrap()).unwrap();
        let slot = device.onboard_current_dpi_index().unwrap();
        assert_eq!(slot, profile.default_dpi_slot());
        assert_eq!(
            Some(device.sensor_dpi(0).unwrap().current),
            profile.dpi_slots()[usize::from(slot)]
        );
        assert_eq!(Some(device.led_zone_effect(1).unwrap()), profile.led(0));
        assert_eq!(device.unit_id().unwrap().as_deref(), Some("12345678"));
    }

    #[test]
    fn a_g502x_answers_in_its_receiver_s_slot() {
        let mut device = Hidpp20Device::new(SimulatedMouse::g502x(), 0xFF);
        assert!(device.is_receiver().unwrap());
        assert_eq!(device.go_to_slot(2).unwrap(), Slot::Empty);
        assert_eq!(
            device.go_to_slot(1).unwrap(),
            Slot::Device(Some("G502 X LIGHTSPEED".to_owned()))
        );
        assert_eq!(device.device_index(), 1, "the next requests go to the mouse");
        let size = device.onboard_description().unwrap().sector_size;
        let profile = Profile::parse(3, device.read_sector(Sector::writable(2), size).unwrap()).unwrap();
        assert!(profile.crc_ok());
        device.transport_mut().asleep = true;
        assert_eq!(device.go_to_slot(1).unwrap(), Slot::Silent);

        let mut wired = Hidpp20Device::new(SimulatedMouse::g502(), 0xFF);
        assert!(!wired.is_receiver().unwrap());
    }

    #[test]
    fn behaves_like_the_g502_on_live_changes() {
        let mut device = device();
        assert!(matches!(
            device.set_report_interval_ms(2),
            Err(Error::Hidpp20 {
                code: Hidpp20ErrorCode::InvalidArgument,
                ..
            })
        ));
        // Profile 3 is disabled.
        assert!(device.set_onboard_current_profile(Sector::writable(3)).is_err());
        device.set_led_zone_effect(1, &LedEffect::Off).unwrap();
        assert_eq!(device.led_zone_effect(1).unwrap(), LedEffect::Off);
        // The active profile is not loaded again: the live change stays.
        device.set_onboard_current_profile(Sector::writable(2)).unwrap();
        assert_eq!(device.led_zone_effect(1).unwrap(), LedEffect::Off);
        // Breathing is the third effect of each zone's list, not effect 0x0A of it.
        let breathing = LedEffect::Breathing {
            color: crate::color::Rgb::new(0x00, 0xDC, 0xFF),
            period_ms: 8000,
            brightness: crate::logitech_hidpp20::onboard::Brightness::FULL,
        };
        device.set_led_zone_effect(0, &breathing).unwrap();
        assert_eq!(device.led_zone_effect(0).unwrap(), breathing);
    }
}
