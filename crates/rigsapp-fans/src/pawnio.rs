//! PawnIO, the signed driver that runs signed scripts: each handle has one, whose functions
//! take and give 64-bit numbers.
//!
//! FFI module: one of the few places allowed to use `unsafe`.

#![allow(unsafe_code)]

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::io::AsRawHandle;
use std::ptr;
use std::time::Duration;

use windows_sys::Win32::System::IO::DeviceIoControl;

use rigsapp_core::single_instance;

use crate::smbus_light;
use crate::super_io::Ports;

const DEVICE: &str = r"\\?\GLOBALROOT\Device\PawnIO";
const LOAD: u32 = (41394 << 16) | (0x821 << 2);
const EXECUTE: u32 = (41394 << 16) | (0x841 << 2);
const NAME_LENGTH: usize = 32;

/// The scripts, as their author signed them (`third_party/pawnio`).
const SUPER_IO: &[u8] = include_bytes!("../../../third_party/pawnio/LpcIO.bin");
const INTEL: &[u8] = include_bytes!("../../../third_party/pawnio/IntelMSR.bin");
const AMD: &[u8] = include_bytes!("../../../third_party/pawnio/AMDFamily17.bin");
const INTEL_SMBUS: &[u8] = include_bytes!("../../../third_party/pawnio/SmbusI801.bin");

/// A script loaded in the driver, until dropped.
struct Script(File);

impl Script {
    /// `NotFound`: the driver is not installed.
    fn load(script: &[u8]) -> io::Result<Self> {
        let device = Self(OpenOptions::new().read(true).write(true).open(DEVICE)?);
        device.control(LOAD, script, &mut [])?;
        Ok(device)
    }

    fn call<const OUT: usize>(&self, function: &str, arguments: &[u64]) -> io::Result<[u64; OUT]> {
        let mut input = vec![0; NAME_LENGTH];
        input[..function.len()].copy_from_slice(function.as_bytes());
        input.extend(arguments.iter().flat_map(|argument| argument.to_le_bytes()));
        let mut output = [0; OUT];
        self.control(EXECUTE, &input, &mut output)?;
        Ok(output)
    }

    fn control(&self, code: u32, input: &[u8], output: &mut [u64]) -> io::Result<()> {
        let mut returned = 0;
        // SAFETY: a live handle opened without FILE_FLAG_OVERLAPPED (the call returns once the
        // driver is done); both buffers live across it, with their exact sizes in bytes.
        let done = unsafe {
            DeviceIoControl(
                self.0.as_raw_handle(),
                code,
                input.as_ptr().cast(),
                input.len() as u32,
                if output.is_empty() {
                    ptr::null_mut()
                } else {
                    output.as_mut_ptr().cast()
                },
                size_of_val(output) as u32,
                &raw mut returned,
                ptr::null_mut(),
            )
        } != 0;
        if !done {
            return Err(io::Error::last_os_error());
        }
        if returned as usize != size_of_val(output) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "a short answer from the driver",
            ));
        }
        Ok(())
    }
}

/// The first or the second place a motherboard's chip can be at.
pub struct Place {
    script: Script,
    port: u16,
}

impl Place {
    pub fn both() -> io::Result<[Self; 2]> {
        let place = |slot: u64| -> io::Result<Self> {
            let script = Script::load(SUPER_IO)?;
            script.call::<0>("ioctl_select_slot", &[slot])?;
            Ok(Self {
                script,
                port: if slot == 0 { 0x2E } else { 0x4E },
            })
        };
        Ok([place(0)?, place(1)?])
    }
}

impl Ports for Place {
    fn knock(&mut self, byte: u8) -> io::Result<()> {
        self.write(self.port, byte)
    }

    fn config(&mut self, register: u8) -> io::Result<u8> {
        let [value] = self.script.call("ioctl_superio_inb", &[register.into()])?;
        Ok(value as u8)
    }

    fn set_config(&mut self, register: u8, value: u8) -> io::Result<()> {
        self.script
            .call::<0>("ioctl_superio_outb", &[register.into(), value.into()])?;
        Ok(())
    }

    fn find_ranges(&mut self) -> io::Result<()> {
        self.script.call::<0>("ioctl_find_bars", &[])?;
        Ok(())
    }

    fn read(&mut self, port: u16) -> io::Result<u8> {
        let [value] = self.script.call("ioctl_pio_inb", &[port.into()])?;
        Ok(value as u8)
    }

    fn write(&mut self, port: u16, value: u8) -> io::Result<()> {
        self.script.call::<0>("ioctl_pio_outb", &[port.into(), value.into()])?;
        Ok(())
    }

    fn pause(&mut self) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The chip of the lights on the motherboard's small bus, on Intel's boards. The memory's own chips
/// are there too: the address is never another one.
pub struct LightChip(Script);

impl LightChip {
    /// Programs that use this bus (HWiNFO, MSI's…) take turns with this name.
    const SHARED: &str = r"Global\Access_SMBUS.HTP.Method";
    const TURN: Duration = Duration::from_millis(500);
    /// One byte, in one register.
    const BYTE: u64 = 2;

    pub fn open() -> io::Result<Self> {
        Script::load(INTEL_SMBUS).map(Self)
    }

    fn transfer<const OUT: usize>(&self, read: bool, register: u8, value: &[u64]) -> io::Result<[u64; OUT]> {
        let busy = || io::Error::new(io::ErrorKind::TimedOut, "another program keeps the lights' bus busy");
        let _turn = single_instance::wait(Self::SHARED, Self::TURN)?.ok_or_else(busy)?;
        let mut arguments = vec![smbus_light::ADDRESS.into(), read.into(), register.into(), Self::BYTE];
        arguments.extend(value);
        self.0.call("ioctl_smbus_xfer", &arguments)
    }
}

impl smbus_light::Bus for LightChip {
    fn read(&mut self, register: u8) -> io::Result<u8> {
        let [value] = self.transfer(true, register, &[])?;
        Ok(value as u8)
    }

    fn write(&mut self, register: u8, value: u8) -> io::Result<()> {
        self.transfer::<0>(false, register, &[value.into()])?;
        Ok(())
    }

    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// The processor's own thermometer.
pub enum Processor {
    Intel { script: IntelScript, limit: f32 },
    Amd(AmdScript),
}

pub struct IntelScript(Script);
pub struct AmdScript(Script);

impl Processor {
    /// Tries both: a script refuses the other maker's processors.
    pub fn open() -> Option<Self> {
        if let Ok(script) = Script::load(INTEL) {
            // How far below its limit it is comes in the status; the limit, in this register.
            let limit = match script.call("ioctl_read_msr", &[0x1A2]) {
                Ok([target]) if (50..=125).contains(&(target >> 16 & 0xFF)) => (target >> 16 & 0xFF) as f32,
                _ => 100.0,
            };
            let intel = Self::Intel {
                script: IntelScript(script),
                limit,
            };
            if intel.temperature().is_some() {
                return Some(intel);
            }
        }
        let amd = Self::Amd(AmdScript(Script::load(AMD).ok()?));
        amd.temperature().is_some().then_some(amd)
    }

    pub fn temperature(&self) -> Option<f32> {
        let celsius = match self {
            Self::Intel { script, limit } => {
                let [status] = script.0.call("ioctl_read_msr", &[0x1B1]).ok()?;
                limit - (status >> 16 & 0x7F) as f32
            }
            Self::Amd(script) => {
                let [value] = script.0.call("ioctl_read_smn", &[0x0005_9800]).ok()?;
                let shifted = value >> 19 & 1 == 1 || value >> 16 & 3 == 3;
                (value >> 21 & 0x7FF) as f32 / 8.0 - if shifted { 49.0 } else { 0.0 }
            }
        };
        (1.0..=125.0).contains(&celsius).then_some(celsius)
    }
}
