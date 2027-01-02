//! Optional NVIDIA query functions. Load the installed system DLL only. Never
//! change power, clocks or fan policy. One init/shutdown pair per open page.
#![allow(unsafe_code)]
use super::Graphics;
use libloading::os::windows::Library;
use std::ffi::c_void;
use windows_sys::Win32::System::LibraryLoader::LOAD_LIBRARY_SEARCH_SYSTEM32;

type Device = *mut c_void;
type Lifecycle = unsafe extern "C" fn() -> i32;
type Count = unsafe extern "C" fn(*mut u32) -> i32;
type Handle = unsafe extern "C" fn(u32, *mut Device) -> i32;
type Name = unsafe extern "C" fn(Device, *mut u8, u32) -> i32;
type Value = unsafe extern "C" fn(Device, *mut u32) -> i32;
type Temp = unsafe extern "C" fn(Device, *mut Temperature) -> i32;
type Clock = unsafe extern "C" fn(Device, u32, *mut u32) -> i32;
type LegacyTemp = unsafe extern "C" fn(Device, u32, *mut u32) -> i32;
type Constraints = unsafe extern "C" fn(Device, *mut u32, *mut u32) -> i32;
type Offsets = unsafe extern "C" fn(Device, *mut ClockOffset) -> i32;
type Util = unsafe extern "C" fn(Device, *mut Utilization) -> i32;
#[derive(Default)]
#[repr(C)]
struct Utilization {
    gpu: u32,
    memory: u32,
}
/// nvmlClockOffset_v1_t.
#[derive(Default)]
#[repr(C)]
struct ClockOffset {
    version: u32,
    clock: u32,
    state: u32,
    now: i32,
    least: i32,
    most: i32,
}
#[repr(C)]
struct Temperature {
    version: u32,
    sensor: u32,
    temperature: i32,
}

pub(crate) struct Reader {
    shutdown: Lifecycle,
    count: Count,
    handle: Handle,
    name: Name,
    temp: Option<Temp>,
    legacy: Option<LegacyTemp>,
    load: Option<Util>,
    fan: Option<Value>,
    power: Option<Value>,
    clock: Option<Clock>,
    usual_power: Option<Value>,
    power_range: Option<Constraints>,
    offsets: Option<Offsets>,
    _module: Library,
}

impl Reader {
    pub fn open() -> Option<Self> {
        // SAFETY: this is a fixed system library name, resolved only through
        // System32. The library remains loaded for the lifetime of the reader.
        let module = unsafe { Library::load_with_flags("nvml.dll", LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
        // SAFETY: signatures match NVIDIA's nvml.h. Optional functions are
        // checked individually, including the versioned temperature API.
        unsafe {
            let init = *module.get::<Lifecycle>(b"nvmlInit_v2\0").ok()?;
            let shutdown = *module.get::<Lifecycle>(b"nvmlShutdown\0").ok()?;
            let count = *module.get::<Count>(b"nvmlDeviceGetCount_v2\0").ok()?;
            let handle = *module.get::<Handle>(b"nvmlDeviceGetHandleByIndex_v2\0").ok()?;
            let name = *module.get::<Name>(b"nvmlDeviceGetName\0").ok()?;
            let temp = module.get::<Temp>(b"nvmlDeviceGetTemperatureV\0").ok().map(|s| *s);
            let legacy = module.get::<LegacyTemp>(b"nvmlDeviceGetTemperature\0").ok().map(|s| *s);
            let fan = module.get::<Value>(b"nvmlDeviceGetFanSpeed\0").ok().map(|s| *s);
            let power = module.get::<Value>(b"nvmlDeviceGetPowerUsage\0").ok().map(|s| *s);
            let clock = module.get::<Clock>(b"nvmlDeviceGetClockInfo\0").ok().map(|s| *s);
            let usual_power = module
                .get::<Value>(b"nvmlDeviceGetPowerManagementDefaultLimit\0")
                .ok()
                .map(|s| *s);
            let power_range = module
                .get::<Constraints>(b"nvmlDeviceGetPowerManagementLimitConstraints\0")
                .ok()
                .map(|s| *s);
            let offsets = module.get::<Offsets>(b"nvmlDeviceGetClockOffsets\0").ok().map(|s| *s);
            let load = module.get::<Util>(b"nvmlDeviceGetUtilizationRates\0").ok().map(|s| *s);
            if init() != 0 {
                return None;
            }
            Some(Self {
                shutdown,
                count,
                handle,
                name,
                temp,
                legacy,
                load,
                fan,
                power,
                clock,
                usual_power,
                power_range,
                offsets,
                _module: module,
            })
        }
    }

    pub fn sample(&self) -> Vec<Graphics> {
        let mut count = 0;
        // SAFETY: the initialized library fills a single u32.
        if unsafe { (self.count)(&raw mut count) } != 0 {
            return vec![];
        }
        (0..count.min(16)).filter_map(|i| self.card(i)).collect()
    }
    fn device(&self, i: u32) -> Option<(Device, String)> {
        let mut device = std::ptr::null_mut();
        // SAFETY: the index is checked by the live NVML implementation.
        if unsafe { (self.handle)(i, &raw mut device) } != 0 || device.is_null() {
            return None;
        }
        let mut name = [0u8; 256];
        // SAFETY: non-null handle and a writable buffer with the exact byte count.
        if unsafe { (self.name)(device, name.as_mut_ptr(), name.len() as u32) } != 0 {
            return None;
        }
        let name = String::from_utf8_lossy(name.split(|b| *b == 0).next()?)
            .trim()
            .to_owned();
        if name.is_empty() {
            return None;
        }
        Some((device, name))
    }

    /// What each card lets be changed. Only asked, never set.
    pub fn limits(&self) -> Vec<rigsapp_core::tuning::Card> {
        let mut count = 0;
        // SAFETY: the initialized library fills a single u32.
        if unsafe { (self.count)(&raw mut count) } != 0 {
            return vec![];
        }
        (0..count.min(16)).filter_map(|i| self.limits_of(i)).collect()
    }

    fn limits_of(&self, i: u32) -> Option<rigsapp_core::tuning::Card> {
        use rigsapp_core::tuning::{Card, Power};
        const GRAPHICS: u32 = 0;
        const MEMORY: u32 = 2;
        let (device, name) = self.device(i)?;
        let power = self.usual_power.zip(self.power_range).and_then(|(usual, range)| {
            let (mut normal, mut least, mut most) = (0, 0, 0);
            // SAFETY: a device of this reader, and live locals, one u32 each.
            let read =
                unsafe { usual(device, &raw mut normal) == 0 && range(device, &raw mut least, &raw mut most) == 0 };
            // In milliwatts.
            (read && least > 0 && least <= normal && normal <= most && most < 3_000_000).then_some(Power {
                least: least.div_ceil(1000),
                usual: normal / 1000,
                most: most / 1000,
            })
        });
        let offsets = |clock: u32| {
            let mut data = ClockOffset {
                version: (1 << 24) | size_of::<ClockOffset>() as u32,
                clock,
                // The fastest of its states, the one of games.
                state: 0,
                ..ClockOffset::default()
            };
            // SAFETY: versioned nvmlClockOffset_v1_t, live across the call.
            let read = unsafe { (self.offsets?)(device, &raw mut data) } == 0;
            (read && data.least <= data.most).then_some((data.least, data.most))
        };
        Some(Card {
            name,
            power,
            core: offsets(GRAPHICS),
            // Not proven on a real card: taken for MT/s, the smaller of the two readings.
            memory: offsets(MEMORY),
        })
    }

    fn card(&self, i: u32) -> Option<Graphics> {
        let (device, name) = self.device(i)?;
        let value = |query: Value| {
            let mut out = 0;
            // SAFETY: the query fills one u32 and the device belongs to this reader.
            (unsafe { query(device, &raw mut out) } == 0).then_some(out)
        };
        let load = self.load.and_then(|query| {
            let mut data = Utilization::default();
            // SAFETY: the output is nvmlUtilization_t (two unsigned integers).
            (unsafe { query(device, &raw mut data) } == 0 && data.gpu <= 100).then_some(data.gpu)
        });
        let temperature = self
            .temp
            .and_then(|query| {
                let mut data = Temperature {
                    version: (1 << 24) | size_of::<Temperature>() as u32,
                    sensor: 0,
                    temperature: 0,
                };
                // SAFETY: versioned nvmlTemperature_v1_t, NVML_TEMPERATURE_GPU.
                (unsafe { query(device, &raw mut data) } == 0).then_some(data.temperature)
            })
            .or_else(|| {
                let mut out = 0;
                // SAFETY: older drivers use the legacy single-temperature call.
                (unsafe { (self.legacy?)(device, 0, &raw mut out) } == 0).then_some(out as i32)
            })
            .filter(|c| (-40..=170).contains(c));
        let mhz = self.clock.and_then(|query| {
            let mut out = 0;
            // SAFETY: NVML_CLOCK_GRAPHICS is 0, and the query fills one u32.
            (unsafe { query(device, 0, &raw mut out) } == 0 && (1..10_000).contains(&out)).then_some(out)
        });
        Some(Graphics {
            mhz,
            name,
            load,
            temperature,
            fan_target: self.fan.and_then(value).filter(|v| *v <= 250),
            watts: self
                .power
                .and_then(value)
                .filter(|v| *v < 3_000_000)
                .map(|p| f64::from(p) / 1000.0),
            ..Default::default()
        })
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: balanced exactly once with the successful init before unloading.
        unsafe {
            (self.shutdown)();
        }
    }
}
