//! What the PC plays, as heard on Windows' default output ("loopback"), for the lighting that
//! follows it. Read when the lighting wants it, without a thread or an event of its own.
//! Listening changes nothing to the sound, and does not keep the output awake by itself.

use windows::Win32::Media::Audio::AUDCLNT_STREAMFLAGS_LOOPBACK;

use super::*;
use crate::SAMPLE_RATE;

/// What Windows keeps between two reads.
const BUFFER_100NS: i64 = 2_000_000;

/// Not `Send`, like `Capture`: used on the thread that opened it.
pub struct SystemSound {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    enumerator: IMMDeviceEnumerator,
    device_id: String,
    samples: Vec<f32>,
    first_packet: bool,
    // Last: COM is uninitialized after the interfaces above are released.
    _com: ComApartment,
}

impl SystemSound {
    /// Listens to the output Windows plays into by default.
    pub fn open() -> Result<Self, Error> {
        let com = ComApartment::enter()?;
        let enumerator = enumerator()?;
        let id = default_id(&enumerator, eRender, eConsole)
            .ok_or_else(|| Error::Format("this PC has no sound output".to_owned()))?;
        let client = activate_client(&device_by_id(&enumerator, &id)?)?;
        let format = float_format(SAMPLE_RATE, 1);
        // SAFETY: `format` is a fully initialized WAVEFORMATEXTENSIBLE that outlives the call
        // (see `Stream::open`); a loopback is a shared stream, with a periodicity of 0.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                BUFFER_100NS,
                0,
                (&raw const format).cast::<WAVEFORMATEX>(),
                None,
            )
        }
        .context("IAudioClient::Initialize (loopback)")?;
        // SAFETY: initialized client.
        let capture: IAudioCaptureClient = unsafe { client.GetService() }.context("IAudioClient::GetService")?;
        // SAFETY: initialized client, without an event as it was opened.
        unsafe { client.Start() }.context("IAudioClient::Start")?;
        Ok(Self {
            client,
            capture,
            enumerator,
            device_id: id,
            samples: Vec::new(),
            first_packet: true,
            _com: com,
        })
    }

    /// Hands over what was played since the last call: one channel at 48 kHz. Nothing while
    /// nothing plays. An error: the output is gone, open again.
    pub fn read(&mut self, mut heard: impl FnMut(&[f32])) -> Result<(), Error> {
        // Never broken off: every packet is read.
        let _ = drain_packets(
            &self.capture,
            1,
            &mut self.samples,
            &mut self.first_packet,
            |packet, _| {
                heard(packet);
                ControlFlow::Continue(())
            },
        )?;
        Ok(())
    }

    /// Windows plays into another output now: open again.
    pub fn moved(&self) -> bool {
        default_id(&self.enumerator, eRender, eConsole).is_some_and(|id| id != self.device_id)
    }
}

impl Drop for SystemSound {
    fn drop(&mut self) {
        // SAFETY: started client; failing changes nothing, it is released next.
        let _ = unsafe { self.client.Stop() };
    }
}
