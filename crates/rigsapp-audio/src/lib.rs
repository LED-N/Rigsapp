//! Audio engine of Rigsapp: audio devices, capture, WAV files, and the processing chain that
//! cleans the microphone's voice (effects in `dsp`, described by presets).
//!
//! Everything runs at 48 kHz in 32-bit float: Windows converts from the device's own format
//! (any sample rate, 16 or 24 bits…), so any microphone works the same way.

pub mod analysis;
pub mod balance;
pub mod board;
pub mod calibration;
pub mod capture_check;
pub mod chain;
pub mod clip;
pub mod device;
pub mod dsp;
pub mod equalizer;
pub mod error;
pub mod headphones;
pub mod level;
pub mod live;
pub mod loudness;
pub mod preset;
#[cfg_attr(not(windows), allow(dead_code))]
mod program_level;
pub mod schema;
pub mod settings;
pub mod sound_file;
pub mod spectrum;
pub mod voice;
pub mod voices;
pub mod wav;
mod worker;

#[cfg(windows)]
mod capture_watch;
#[cfg(windows)]
mod media_file;
#[cfg(windows)]
mod wasapi;

#[cfg(not(windows))]
mod unsupported;

pub use device::{
    AudioSession, DeviceInfo, Direction, MixFormat, Volume, default_device, feeds_back, find_again, find_device,
    virtual_cable_input, virtual_cable_output,
};
pub use error::Error;
#[cfg(not(windows))]
pub use unsupported::{
    Capture, DeviceWatch, Duplex, MuteWatch, Playback, RecorderWatch, SessionWatch, Stopper, SystemSound, Woken,
    check_program_capture, device_volume, give_back_now, list_devices, rerouted, set_device_muted, set_device_volume,
    set_sidetone, set_surround, sidetone, surround,
};
#[cfg(windows)]
pub use wasapi::mixer;
#[cfg(windows)]
pub use wasapi::{
    Capture, DeviceWatch, Duplex, MuteWatch, Playback, RecorderWatch, SessionWatch, Stopper, SystemSound, Woken,
    check_program_capture, device_volume, give_back_now, list_devices, rerouted, set_device_muted, set_device_volume,
    set_sidetone, set_surround, sidetone, surround,
};

/// Sample rate of the whole engine (the noise suppressor requires it).
pub const SAMPLE_RATE: u32 = 48_000;

/// What a `Duplex` (a microphone and an output running together) calls on its audio thread.
/// `captured` and `render` must return quickly and never block: they run at "Pro Audio" priority, every
/// 10 ms or so.
pub trait DuplexHandler {
    /// A packet from the microphone: interleaved samples, `now` the time since the start,
    /// `discontinuity` when Windows reports audio lost before it.
    fn captured(&mut self, samples: &[f32], now: std::time::Duration, discontinuity: bool);
    /// Fills `out`, interleaved, with what the output plays next.
    fn render(&mut self, out: &mut [f32], now: std::time::Duration);
    /// The microphone sends nothing although the output goes on: both streams stop now, which
    /// can take long with a device that hangs (so it is said first).
    fn microphone_silent(&mut self) {}
}

/// How an output was opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputMode {
    /// Through the Windows audio engine, mixed with other programs.
    Shared,
    /// Alone on the device, straight to its driver, in its own `format`: a program recording
    /// every program's sound (Discord sharing a whole screen) does not get it.
    Exclusive { format: String },
    /// Exclusive mode was asked for and refused (`reason`): shared instead. `in_use`: another
    /// program has the output open.
    SharedInstead { reason: String, in_use: bool },
}

/// What happened during a capture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CaptureStats {
    /// Frames delivered.
    pub frames: u64,
    /// Packets Windows flagged as following a gap: audio was lost because the program did not
    /// read in time.
    pub discontinuities: u32,
}
