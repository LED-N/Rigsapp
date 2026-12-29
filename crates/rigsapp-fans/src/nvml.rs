//! The fans of NVIDIA cards, through the library of their driver (System32 only).
//!
//! FFI module: one of the few places allowed to use `unsafe`.

#![allow(unsafe_code)]

use std::ffi::c_void;

use libloading::os::windows::Library;
use windows_sys::Win32::System::LibraryLoader::LOAD_LIBRARY_SEARCH_SYSTEM32;

type Device = *mut c_void;
type Lifecycle = unsafe extern "C" fn() -> i32;
type Count = unsafe extern "C" fn(*mut u32) -> i32;
type Handle = unsafe extern "C" fn(u32, *mut Device) -> i32;
type Name = unsafe extern "C" fn(Device, *mut u8, u32) -> i32;
type Value = unsafe extern "C" fn(Device, *mut u32) -> i32;
type Range = unsafe extern "C" fn(Device, *mut u32, *mut u32) -> i32;
type Speed = unsafe extern "C" fn(Device, u32, *mut u32) -> i32;
type Temperature = unsafe extern "C" fn(Device, u32, *mut u32) -> i32;
type SetSpeed = unsafe extern "C" fn(Device, u32, u32) -> i32;
type SetDefault = unsafe extern "C" fn(Device, u32) -> i32;

pub struct Cards {
    shutdown: Lifecycle,
    speed: Speed,
    set: SetSpeed,
    default: SetDefault,
    temperature: Option<Temperature>,
    cards: Vec<Card>,
    _library: Library,
}

pub struct Card {
    device: Device,
    pub name: String,
    pub fans: u8,
    /// The slowest the card's maker allows.
    pub least: u8,
}

impl Cards {
    /// `None`: no NVIDIA driver, or one too old to set the fans.
    pub fn open() -> Option<Self> {
        // SAFETY: a fixed system library, looked for in System32 only, kept loaded as long as
        // its functions are used.
        let library = unsafe { Library::load_with_flags("nvml.dll", LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
        // SAFETY: the signatures of NVIDIA's nvml.h; the counts and names go to variables of
        // the documented sizes.
        unsafe {
            let init = *library.get::<Lifecycle>(b"nvmlInit_v2\0").ok()?;
            let shutdown = *library.get::<Lifecycle>(b"nvmlShutdown\0").ok()?;
            let count = *library.get::<Count>(b"nvmlDeviceGetCount_v2\0").ok()?;
            let handle = *library.get::<Handle>(b"nvmlDeviceGetHandleByIndex_v2\0").ok()?;
            let name = *library.get::<Name>(b"nvmlDeviceGetName\0").ok()?;
            let fans = *library.get::<Value>(b"nvmlDeviceGetNumFans\0").ok()?;
            let range = library.get::<Range>(b"nvmlDeviceGetMinMaxFanSpeed\0").ok().map(|f| *f);
            let speed = *library.get::<Speed>(b"nvmlDeviceGetFanSpeed_v2\0").ok()?;
            let set = *library.get::<SetSpeed>(b"nvmlDeviceSetFanSpeed_v2\0").ok()?;
            let default = *library.get::<SetDefault>(b"nvmlDeviceSetDefaultFanSpeed_v2\0").ok()?;
            let temperature = library
                .get::<Temperature>(b"nvmlDeviceGetTemperature\0")
                .ok()
                .map(|f| *f);
            if init() != 0 {
                return None;
            }
            let mut found = Self {
                shutdown,
                speed,
                set,
                default,
                temperature,
                cards: Vec::new(),
                _library: library,
            };
            let mut cards = 0;
            count(&raw mut cards);
            for index in 0..cards.min(8) {
                let (mut device, mut number, mut text) = (std::ptr::null_mut(), 0, [0u8; 96]);
                if handle(index, &raw mut device) != 0 || fans(device, &raw mut number) != 0 {
                    continue;
                }
                name(device, text.as_mut_ptr(), text.len() as u32);
                let (mut least, mut most) = (0, 0);
                let known = range.is_some_and(|range| range(device, &raw mut least, &raw mut most) == 0);
                found.cards.push(Card {
                    device,
                    name: String::from_utf8_lossy(text.split(|byte| *byte == 0).next().unwrap_or_default()).into(),
                    fans: number.min(8) as u8,
                    least: if known { least.clamp(20, 60) as u8 } else { 30 },
                });
            }
            Some(found)
        }
    }

    pub fn list(&self) -> &[Card] {
        &self.cards
    }

    /// The hottest card, in degrees.
    pub fn temperature(&self) -> Option<f32> {
        const CHIP: u32 = 0;
        let read = self.temperature?;
        let cards = self.cards.iter().filter(|card| card.fans > 0);
        cards
            .filter_map(|card| {
                let mut degrees = 0;
                // SAFETY: a device of this session of the library, the documented sensor of the
                // chip, and one u32.
                let done = unsafe { read(card.device, CHIP, &raw mut degrees) } == 0;
                (done && degrees < 150).then_some(degrees as f32)
            })
            .reduce(f32::max)
    }

    /// In percent: what the driver asks of the fan, not what it measures.
    pub fn speed(&self, card: usize, fan: u8) -> Option<u8> {
        let card = self.cards.get(card).filter(|card| fan < card.fans)?;
        let mut speed = 0;
        // SAFETY: a device of this session of the library, one of its fans, and one u32.
        let read = unsafe { (self.speed)(card.device, fan.into(), &raw mut speed) } == 0;
        (read && speed <= 200).then_some(speed.min(100) as u8)
    }

    pub fn set(&self, card: usize, fan: u8, speed: u8) -> Result<(), String> {
        let card = self
            .cards
            .get(card)
            .filter(|card| fan < card.fans)
            .ok_or("no such fan")?;
        let speed = speed.clamp(card.least, 100);
        // SAFETY: as for `speed`; a percentage within the card's own range.
        said(unsafe { (self.set)(card.device, fan.into(), speed.into()) })
    }

    /// The driver drives it again.
    pub fn release(&self, card: usize, fan: u8) -> Result<(), String> {
        let card = self
            .cards
            .get(card)
            .filter(|card| fan < card.fans)
            .ok_or("no such fan")?;
        // SAFETY: as for `speed`.
        said(unsafe { (self.default)(card.device, fan.into()) })
    }
}

fn said(code: i32) -> Result<(), String> {
    match code {
        0 => Ok(()),
        3 => Err("this graphics card does not let its fans be set".to_owned()),
        code => Err(format!("NVIDIA's driver refused (code {code})")),
    }
}

impl Drop for Cards {
    fn drop(&mut self) {
        // SAFETY: balances the one successful init, before the library is unloaded.
        unsafe { (self.shutdown)() };
    }
}
