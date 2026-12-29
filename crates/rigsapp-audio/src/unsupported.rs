//! Audio devices are only implemented on Windows (WASAPI); elsewhere every call says so.

use std::ops::ControlFlow;
use std::time::Duration;

use crate::headphones::{Surround, SurroundState};
use crate::{AudioSession, CaptureStats, DeviceInfo, DuplexHandler, Error, Volume};

pub fn list_devices() -> Result<Vec<DeviceInfo>, Error> {
    Err(Error::Unsupported)
}

pub fn check_program_capture(
    _output_id: &str,
    _mode: crate::capture_check::PlayMode,
) -> Result<crate::capture_check::CaptureCheck, Error> {
    Err(Error::Unsupported)
}

/// Never constructed outside Windows.
pub struct Capture {
    _private: (),
}

impl Capture {
    pub fn open(_device_id: &str, _sample_rate: u32, _channels: u16, _buffer: Duration) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    pub fn sample_rate(&self) -> u32 {
        crate::SAMPLE_RATE
    }

    pub fn channels(&self) -> u16 {
        0
    }

    pub fn device_name(&self) -> &str {
        ""
    }

    pub fn run(&mut self, _on_packet: impl FnMut(&[f32]) -> ControlFlow<()>) -> Result<CaptureStats, Error> {
        Err(Error::Unsupported)
    }
}

/// Never constructed outside Windows.
pub struct Duplex {
    _private: (),
}

#[derive(Clone)]
pub struct Stopper {
    _private: (),
}

impl Stopper {
    pub fn new() -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    /// Stops nothing: for tests that have no streams.
    #[cfg(test)]
    pub(crate) fn unattached() -> Result<Self, Error> {
        Ok(Self { _private: () })
    }

    pub fn stop(&self) {}
}

impl Duplex {
    pub fn open(
        _input_id: &str,
        _input_channels: u16,
        _output_id: &str,
        _output_channels: u16,
        _sample_rate: u32,
        _output_buffer: Duration,
        _exclusive_output: bool,
    ) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    pub fn stopper(&self) -> Stopper {
        Stopper { _private: () }
    }

    pub fn input_name(&self) -> &str {
        ""
    }

    pub fn output_name(&self) -> &str {
        ""
    }

    pub fn input_channels(&self) -> u16 {
        0
    }

    pub fn output_channels(&self) -> u16 {
        0
    }

    pub fn output_buffer_frames(&self) -> u32 {
        0
    }

    pub fn queue_little(&mut self) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    pub fn output_mode(&self) -> &crate::OutputMode {
        &crate::OutputMode::Shared
    }

    pub fn run(&mut self, _handler: &mut impl DuplexHandler) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

/// Never constructed outside Windows.
pub struct Playback {
    _private: (),
}

impl Playback {
    pub fn open(_output_id: &str, _channels: u16, _sample_rate: u32, _buffer: Duration) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    pub fn stopper(&self) -> Stopper {
        Stopper { _private: () }
    }

    pub fn output_name(&self) -> &str {
        ""
    }

    pub fn channels(&self) -> u16 {
        0
    }

    pub fn run(&mut self, _fill: impl FnMut(&mut [f32], Duration)) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

/// Never constructed outside Windows.
pub struct DeviceWatch {
    _private: (),
}

impl DeviceWatch {
    pub fn new() -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    pub fn waker(&self) -> Stopper {
        Stopper { _private: () }
    }

    pub fn wait_settled(&mut self, _quiet: Duration) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

/// Never constructed outside Windows.
pub struct SessionWatch {
    _private: (),
}

impl SessionWatch {
    pub fn new(_device_id: &str) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    pub fn sessions(&self) -> Result<Vec<AudioSession>, Error> {
        Err(Error::Unsupported)
    }

    pub fn wait(&mut self) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

/// What ended a wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Woken {
    Changed,
    Stopped,
    TimedOut,
}

/// Never constructed outside Windows.
pub struct RecorderWatch {
    _private: (),
}

impl RecorderWatch {
    pub fn new(_device_id: &str, _stopper: &Stopper) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    pub fn recording(&mut self) -> Result<bool, Error> {
        Err(Error::Unsupported)
    }

    pub fn wait(&mut self, _limit: Option<Duration>) -> Result<Woken, Error> {
        Err(Error::Unsupported)
    }
}

pub fn set_device_muted(_device_id: &str, _muted: bool) -> Result<(), Error> {
    Err(Error::Unsupported)
}

pub fn device_volume(_device_id: &str) -> Result<Volume, Error> {
    Err(Error::Unsupported)
}

pub fn set_device_volume(_device_id: &str, _level: u8) -> Result<(), Error> {
    Err(Error::Unsupported)
}

/// Never constructed outside Windows.
pub struct MuteWatch {
    _private: (),
}

impl MuteWatch {
    pub fn new(_device_id: &str) -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    pub fn stopper(&self) -> Stopper {
        Stopper { _private: () }
    }

    pub fn muted(&self) -> Result<bool, Error> {
        Err(Error::Unsupported)
    }

    pub fn wait(&mut self) -> Result<bool, Error> {
        Err(Error::Unsupported)
    }
}

/// Never constructed outside Windows.
pub struct SystemSound {
    _private: (),
}

impl SystemSound {
    pub fn open() -> Result<Self, Error> {
        Err(Error::Unsupported)
    }

    pub fn read(&mut self, _heard: impl FnMut(&[f32])) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    pub fn moved(&self) -> bool {
        false
    }
}

pub fn surround(_device_id: &str) -> Result<SurroundState, Error> {
    Err(Error::Unsupported)
}

pub fn set_surround(_device_id: &str, _surround: Surround) -> Result<SurroundState, Error> {
    Err(Error::Unsupported)
}

pub fn sidetone(_device_id: &str) -> Result<Option<Volume>, Error> {
    Err(Error::Unsupported)
}

pub fn set_sidetone(_device_id: &str, _volume: Volume) -> Result<(), Error> {
    Err(Error::Unsupported)
}

pub fn rerouted() -> Option<crate::equalizer::Rerouted> {
    None
}

pub fn give_back_now() {}
