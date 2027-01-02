#![allow(unsafe_code)]
use super::{Graphics, Times};
use windows::Win32::{
    Foundation::FILETIME,
    Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1},
    System::{
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::GetSystemTimes,
    },
};

pub(super) fn times() -> Option<Times> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: all three FILETIME outputs are distinct live locals.
    unsafe { GetSystemTimes(Some(&raw mut idle), Some(&raw mut kernel), Some(&raw mut user)) }.ok()?;
    let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    Some(Times {
        idle: ticks(idle),
        kernel: ticks(kernel),
        user: ticks(user),
    })
}
pub(super) fn memory() -> Option<(u64, u64)> {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the length field matches this initialized, writable structure.
    unsafe { GlobalMemoryStatusEx(&raw mut status) }.ok()?;
    Some((
        status.ullTotalPhys >> 20,
        status.ullTotalPhys.checked_sub(status.ullAvailPhys)? >> 20,
    ))
}
/// The drive Windows is on: how large it is, and what is free.
pub(super) fn disk() -> Option<(u64, u64)> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let root: Vec<u16> = (std::env::var_os("SystemDrive")?.to_str()?.encode_utf16())
        .chain([u16::from(b'\\'), 0])
        .collect();
    let (mut free, mut total) = (0, 0);
    // SAFETY: a terminated string, and two distinct live locals.
    let read = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &raw mut free, &raw mut total, std::ptr::null_mut()) };
    (read != 0).then_some((total >> 30, free >> 30))
}
/// The drive Windows is on, for its temperature. Nothing is asked of it that needs an
/// administrator, or that wakes it.
pub(super) struct Drive(std::fs::File);

impl Drive {
    pub(super) fn open() -> Option<Self> {
        use windows_sys::Win32::System::Ioctl::{IOCTL_STORAGE_GET_DEVICE_NUMBER, STORAGE_DEVICE_NUMBER};
        let letter = std::env::var("SystemDrive").ok()?;
        let volume = Self::at(&format!(r"\\.\{letter}"))?;
        let mut number = STORAGE_DEVICE_NUMBER::default();
        volume.ask(IOCTL_STORAGE_GET_DEVICE_NUMBER, &(), &mut number)?;
        let drive = Self::at(&format!(r"\\.\PhysicalDrive{}", number.DeviceNumber))?;
        drive.temperature().is_some().then_some(drive)
    }

    /// Only to ask what it is: neither read nor written.
    fn at(path: &str) -> Option<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        let opened = std::fs::OpenOptions::new().access_mode(0).share_mode(3).open(path);
        opened.ok().map(Self)
    }

    fn ask<I, O>(&self, code: u32, input: &I, output: &mut O) -> Option<u32> {
        use std::os::windows::io::AsRawHandle;
        let mut returned = 0;
        // SAFETY: a live handle opened without FILE_FLAG_OVERLAPPED; both structures live across
        // the call, with their exact sizes, and hold only numbers.
        let done = unsafe {
            windows_sys::Win32::System::IO::DeviceIoControl(
                self.0.as_raw_handle(),
                code,
                std::ptr::from_ref(input).cast(),
                size_of::<I>() as u32,
                std::ptr::from_mut(output).cast(),
                size_of::<O>() as u32,
                &raw mut returned,
                std::ptr::null_mut(),
            )
        };
        (done != 0).then_some(returned)
    }

    pub(super) fn temperature(&self) -> Option<i32> {
        use windows_sys::Win32::System::Ioctl::{
            IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY,
            StorageDeviceTemperatureProperty,
        };
        /// STORAGE_TEMPERATURE_DATA_DESCRIPTOR, with room for its sensors.
        #[repr(C)]
        #[derive(Default)]
        struct Answer {
            version: u32,
            size: u32,
            critical: i16,
            warning: i16,
            count: u16,
            reserved: [u8; 2],
            more: [u32; 2],
            sensors: [[i16; 8]; 8],
        }
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceTemperatureProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        let mut answer = Answer::default();
        self.ask(IOCTL_STORAGE_QUERY_PROPERTY, &query, &mut answer)?;
        // The first one is the drive as a whole: its place, then its temperature.
        let celsius = i32::from(answer.sensors[0][1]);
        (answer.count > 0 && (1..=120).contains(&celsius)).then_some(celsius)
    }
}

/// How fast the processor works, as Windows' task manager has it.
pub(super) struct Pace {
    query: windows_sys::Win32::System::Performance::PDH_HQUERY,
    counter: windows_sys::Win32::System::Performance::PDH_HCOUNTER,
    /// Its usual speed.
    mhz: u32,
}

impl Pace {
    pub(super) fn open() -> Option<Self> {
        use windows_sys::Win32::System::Performance::{PdhAddEnglishCounterW, PdhCollectQueryData, PdhOpenQueryW};
        use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
        use windows_sys::core::w;
        let (mut mhz, mut size) = (0u32, size_of::<u32>() as u32);
        // SAFETY: terminated names, and a number of the size given.
        let read = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
                w!("~MHz"),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                std::ptr::from_mut(&mut mhz).cast(),
                &raw mut size,
            )
        };
        if read != 0 || mhz == 0 {
            return None;
        }
        let mut query = std::ptr::null_mut();
        // SAFETY: no log file, and a live local for the handle.
        if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &raw mut query) } != 0 {
            return None;
        }
        let mut pace = Self {
            query,
            counter: std::ptr::null_mut(),
            mhz,
        };
        let name = w!("\\Processor Information(_Total)\\% Processor Performance");
        // SAFETY: the query was just opened; a terminated name and a live local.
        let added = unsafe { PdhAddEnglishCounterW(pace.query, name, 0, &raw mut pace.counter) };
        // SAFETY: as above. The first reading is what the next one is compared with.
        (added == 0 && unsafe { PdhCollectQueryData(pace.query) } == 0).then_some(pace)
    }

    /// On average since the last time this was asked.
    pub(super) fn now(&self) -> Option<u32> {
        use windows_sys::Win32::System::Performance::{
            PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PdhCollectQueryData, PdhGetFormattedCounterValue,
        };
        /// Above its usual speed too.
        const PDH_FMT_NOCAP100: u32 = 0x8000;
        let mut value = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: the query and its counter are open until `self` is dropped. The value is the
        // number asked for when the call says so.
        let percent = unsafe {
            if PdhCollectQueryData(self.query) != 0
                || PdhGetFormattedCounterValue(
                    self.counter,
                    PDH_FMT_DOUBLE | PDH_FMT_NOCAP100,
                    std::ptr::null_mut(),
                    &raw mut value,
                ) != 0
            {
                return None;
            }
            value.Anonymous.doubleValue
        };
        let mhz = percent / 100.0 * f64::from(self.mhz);
        (100.0..10_000.0).contains(&mhz).then_some(mhz as u32)
    }
}

impl Drop for Pace {
    fn drop(&mut self) {
        // SAFETY: opened once, closed once.
        unsafe { windows_sys::Win32::System::Performance::PdhCloseQuery(self.query) };
    }
}

/// The firmware's description of the PC (SMBIOS), without Windows' own header.
pub(super) fn firmware() -> Option<Vec<u8>> {
    use windows_sys::Win32::System::SystemInformation::GetSystemFirmwareTable;
    const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
    // SAFETY: no buffer: it only says the size it needs.
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    let mut tables = vec![0; size as usize];
    // SAFETY: a buffer of the size given.
    let read = unsafe { GetSystemFirmwareTable(RSMB, 0, tables.as_mut_ptr(), size) };
    (read == size && size > 8).then(|| tables.split_off(8))
}

/// "B850 GAMING WIFI6"; empty: not known.
pub(super) fn board_name() -> String {
    use windows_sys::core::w;
    text_of(w!("HARDWARE\\DESCRIPTION\\System\\BIOS"), w!("BaseBoardProduct"))
        .map(|name| name.split(" (MS-").next().unwrap_or_default().to_owned())
        .unwrap_or_default()
}

pub(super) fn cpu_name() -> String {
    use windows_sys::core::w;
    let name = text_of(
        w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
        w!("ProcessorNameString"),
    );
    name.map_or_else(|| "CPU".into(), |name| name.replace("(R)", "").replace("(TM)", ""))
}

/// A text of this PC's description. No machine identifiers are queried.
fn text_of(key: windows_sys::core::PCWSTR, name: windows_sys::core::PCWSTR) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let mut buf = [0u16; 256];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: fixed read-only key and string type. Both names are terminated
    // and the output length is in bytes.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            name,
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    if result != 0 {
        return None;
    }
    let text = String::from_utf16_lossy(&buf);
    Some(text.trim_matches('\0').trim().to_owned()).filter(|text| !text.is_empty())
}

pub(super) fn graphics() -> Vec<Graphics> {
    // SAFETY: request IDXGIFactory1 via its matching IID. Windows owns the adapters.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    let mut cards = Vec::new();
    for i in 0..16 {
        // SAFETY: the factory remains live throughout enumeration and validates i.
        let Ok(device) = (unsafe { factory.EnumAdapters1(i) }) else {
            break;
        };
        // SAFETY: the adapter is still held by its COM wrapper.
        let Ok(info) = (unsafe { device.GetDesc1() }) else {
            continue;
        };
        if info.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let len = info
            .Description
            .iter()
            .position(|v| *v == 0)
            .unwrap_or(info.Description.len());
        cards.push(Graphics {
            name: String::from_utf16_lossy(&info.Description[..len]).trim().to_owned(),
            dedicated_mib: (info.DedicatedVideoMemory >> 20) as u64,
            ..Default::default()
        })
    }
    cards
}
