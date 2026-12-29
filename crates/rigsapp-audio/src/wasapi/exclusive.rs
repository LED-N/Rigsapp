//! Opening an output in exclusive mode: alone on the device, straight to its driver, in the
//! device's own format (Windows converts nothing). A stream that skips the Windows audio engine
//! also escapes its per-program capture: Discord sharing a whole screen with sound does not send
//! it (measured with `rigsapp-cli audio capture-check`, see `crate::capture_check`).

use std::fmt;

use windows::Win32::Foundation::S_OK;
use windows::Win32::Media::Audio::{
    AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED, AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_DEVICE_INVALIDATED,
    AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED, AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, IAudioClient,
    IMMDevice, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::Media::KernelStreaming::{
    KSDATAFORMAT_SUBTYPE_PCM, SPEAKER_FRONT_CENTER, SPEAKER_FRONT_LEFT, SPEAKER_FRONT_RIGHT, WAVE_FORMAT_EXTENSIBLE,
};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::core::HRESULT;

use super::{Context, activate_client};
use crate::Error;
use crate::capture_check::SampleLayout;

/// An output opened in exclusive mode, event-driven: each event wants a whole buffer (one
/// period) of `layout` samples.
pub(super) struct Exclusive {
    pub client: IAudioClient,
    pub layout: SampleLayout,
    pub rate: u32,
    /// The device's period, in units of 100 ns.
    pub period: i64,
}

impl Exclusive {
    pub fn describe(&self, channels: u16) -> String {
        format!(
            "{} Hz, {channels} ch, {}, period {:.1} ms",
            self.rate,
            self.layout.describe(),
            self.period as f64 / 10_000.0
        )
    }
}

/// Why exclusive mode could not be had.
#[derive(Debug)]
pub(super) enum Refusal {
    /// Another program has the device open (even silent).
    InUse,
    /// Turned off for the device in the Windows sound settings.
    NotAllowed,
    /// The device takes none of the formats tried.
    NoFormat,
    Failed(Error),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InUse => f.write_str("another program has the output open: exclusive mode needs it alone"),
            Self::NotAllowed => f.write_str(
                "exclusive mode is turned off for this output (Windows sound settings, its properties, Advanced)",
            ),
            Self::NoFormat => f.write_str("the output takes none of the formats tried in exclusive mode"),
            Self::Failed(error) => write!(f, "{error}"),
        }
    }
}

impl Refusal {
    fn from_code(code: HRESULT, call: &'static str, message: String) -> Self {
        match code {
            AUDCLNT_E_DEVICE_IN_USE => Self::InUse,
            AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED => Self::NotAllowed,
            AUDCLNT_E_DEVICE_INVALIDATED => Self::Failed(Error::DeviceLost),
            code => Self::Failed(Error::Os {
                call,
                code: code.0,
                message,
            }),
        }
    }
}

impl From<windows::core::Error> for Refusal {
    fn from(error: windows::core::Error) -> Self {
        Self::from_code(error.code(), "IAudioClient::Initialize (exclusive)", error.message())
    }
}

/// Opens `device` in exclusive mode at one of `rates` (best first), in the first sample format
/// it takes, event-driven at its default period.
pub(super) fn open(device: &IMMDevice, channels: u16, rates: &[u32]) -> Result<Exclusive, Refusal> {
    let client = activate_client(device).map_err(Refusal::Failed)?;
    let mut found = None;
    'search: for &rate in rates {
        for layout in SampleLayout::CANDIDATES {
            let wave = wave_format(rate, channels, layout);
            // SAFETY: fully initialized format; no closest match asked for (exclusive mode).
            let supported = unsafe {
                client.IsFormatSupported(
                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                    (&raw const wave).cast::<WAVEFORMATEX>(),
                    None,
                )
            };
            match supported {
                S_OK => {
                    found = Some((rate, layout, wave));
                    break 'search;
                }
                AUDCLNT_E_DEVICE_IN_USE | AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED | AUDCLNT_E_DEVICE_INVALIDATED => {
                    return Err(Refusal::from_code(
                        supported,
                        "IAudioClient::IsFormatSupported",
                        supported.message(),
                    ));
                }
                _ => {}
            }
        }
    }
    let (rate, layout, wave) = found.ok_or(Refusal::NoFormat)?;
    let mut period = 0i64;
    // SAFETY: valid out-pointer; the minimum period is not asked for.
    unsafe { client.GetDevicePeriod(Some(&mut period), None) }
        .context("IAudioClient::GetDevicePeriod")
        .map_err(Refusal::Failed)?;
    let client = match initialize(&client, period, &wave) {
        Ok(()) => client,
        // The buffer for that period does not suit the device: Windows says the size it
        // takes; a new client at the matching period.
        Err(error) if error.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
            // SAFETY: the client exists; its buffer size is known after this failure.
            let frames = unsafe { client.GetBufferSize() }
                .context("IAudioClient::GetBufferSize")
                .map_err(Refusal::Failed)?;
            period = (10_000_000.0 * f64::from(frames) / f64::from(rate)).round() as i64;
            let client = activate_client(device).map_err(Refusal::Failed)?;
            initialize(&client, period, &wave)?;
            client
        }
        Err(error) => return Err(error.into()),
    };
    Ok(Exclusive {
        client,
        layout,
        rate,
        period,
    })
}

fn initialize(client: &IAudioClient, period: i64, wave: &WAVEFORMATEXTENSIBLE) -> windows::core::Result<()> {
    // SAFETY: fully initialized format that outlives the call; in exclusive event-driven mode
    // the buffer duration and the periodicity are equal.
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_EXCLUSIVE,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            period,
            period,
            std::ptr::from_ref(wave).cast::<WAVEFORMATEX>(),
            None,
        )
    }
}

/// `layout` at `rate`, `channels` channels.
fn wave_format(rate: u32, channels: u16, layout: SampleLayout) -> WAVEFORMATEXTENSIBLE {
    let block_align = channels * (layout.container_bits / 8);
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: channels,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * u32::from(block_align),
            nBlockAlign: block_align,
            wBitsPerSample: layout.container_bits,
            cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: layout.valid_bits,
        },
        dwChannelMask: match channels {
            1 => SPEAKER_FRONT_CENTER,
            2 => SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT,
            _ => 0,
        },
        SubFormat: if layout.float {
            KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        } else {
            KSDATAFORMAT_SUBTYPE_PCM
        },
    }
}
