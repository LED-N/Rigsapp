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
pub(super) fn cpu_name() -> String {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows_sys::core::w;
    let mut buf = [0u16; 256];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: fixed read-only key and string type. Both names are terminated
    // and the output length is in bytes. No machine identifiers are queried.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    if result != 0 {
        return "CPU".into();
    }
    String::from_utf16_lossy(&buf)
        .trim_matches('\0')
        .trim()
        .replace("(R)", "")
        .replace("(TM)", "")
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
