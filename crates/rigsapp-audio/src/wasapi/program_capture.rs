//! The Windows part of `crate::capture_check`: a capture of this program's own sound, the way
//! Discord records every program but itself ("process loopback", Windows 10 2004 and later),
//! while a tone plays into an output in shared or exclusive mode.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient, IAudioRenderClient,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::BLOB;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Threading::SetEvent;
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{HRESULT, IUnknown, Interface, Ref, implement};

use super::exclusive::{self, Refusal};
use super::{
    ComApartment, Context, OwnedEvent, Started, activate_client, device_by_id, drain_packets, enumerator, float_format,
    mix_format, wait_for,
};
use crate::capture_check::{BEFORE, CaptureCheck, PLAYING, PlayMode, SampleLayout, Tone, ToneMeter};
use crate::{Error, SAMPLE_RATE};

/// How long the capture keeps running after the tone.
const AFTER: Duration = Duration::from_millis(300);
/// Buffers: 100 ms for the capture, 50 ms for the tone in shared mode.
const CAPTURE_BUFFER_100NS: i64 = 1_000_000;
const SHARED_BUFFER_100NS: i64 = 500_000;
/// Sample rates tried in exclusive mode, best first.
const EXCLUSIVE_RATES: [u32; 3] = [48_000, 44_100, 96_000];

/// Plays the tone into the output `output_id` in `mode`, while capturing this program's own
/// sound, and says whether the capture got it.
pub fn check_program_capture(output_id: &str, mode: PlayMode) -> Result<CaptureCheck, Error> {
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_sender, ready) = mpsc::channel();
    let capture = {
        let stop = Arc::clone(&stop);
        thread::Builder::new()
            .name("program capture".to_owned())
            .spawn(move || capture_own_sound(&ready_sender, &stop))?
    };
    let started = ready.recv().unwrap_or_else(|_| {
        Err(Error::Format(
            "the capture of the program's sound stopped before starting".to_owned(),
        ))
    });
    let played = started.and_then(|()| {
        thread::sleep(BEFORE);
        let played = play_tone(output_id, mode);
        thread::sleep(AFTER);
        played
    });
    stop.store(true, Ordering::Relaxed);
    let blocks = capture
        .join()
        .unwrap_or_else(|_| Err(Error::Format("the capture thread panicked".to_owned())));
    let played = played?;
    Ok(CaptureCheck::new(played.format, &blocks?, played.start, played.end))
}

/// Captures what this process plays, on any output, until `stop`: the tone's level, block by
/// block. `ready` says once it runs, or why it cannot.
fn capture_own_sound(ready: &mpsc::Sender<Result<(), Error>>, stop: &AtomicBool) -> Result<Vec<(Instant, f32)>, Error> {
    let opened = open_process_sound(std::process::id());
    // Dropped in reverse: the client is released before its event is closed, and COM is left
    // last.
    let (_com, event, client, capture) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            let _ = ready.send(Err(Error::Format(format!(
                "Windows does not let Rigsapp capture a program's sound ({error})"
            ))));
            return Ok(Vec::new());
        }
    };
    // SAFETY: initialized client with its event set.
    if let Err(error) = unsafe { client.Start() }.context("IAudioClient::Start") {
        let _ = ready.send(Err(error));
        return Ok(Vec::new());
    }
    let _started = Started(&client);
    let _ = ready.send(Ok(()));
    let mut meter = ToneMeter::new(2);
    let mut samples = Vec::new();
    let mut first_packet = true;
    while !stop.load(Ordering::Relaxed) {
        // A capture of a program that plays nothing may deliver nothing: wake up regularly
        // to see whether it is time to stop (a short diagnostic, not the service).
        if wait_for(&event, 50)? {
            let now = Instant::now();
            // Never broken off: every packet is measured.
            let _ = drain_packets(&capture, 2, &mut samples, &mut first_packet, |packet, _| {
                meter.push(packet, now);
                std::ops::ControlFlow::Continue(())
            })?;
        }
    }
    Ok(meter.into_blocks())
}

type ProcessSound = (ComApartment, OwnedEvent, IAudioClient, IAudioCaptureClient);

pub(super) fn open_process_sound(process_id: u32) -> Result<ProcessSound, Error> {
    let com = ComApartment::enter()?;
    let client = activate_process_loopback(process_id)?;
    let format = float_format(SAMPLE_RATE, 2);
    // SAFETY: `format` is a fully initialized WAVEFORMATEXTENSIBLE (see `Stream::open`); a
    // process loopback client has no mix format of its own and takes the one asked for.
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            CAPTURE_BUFFER_100NS,
            0,
            (&raw const format).cast::<WAVEFORMATEX>(),
            None,
        )
    }
    .context("IAudioClient::Initialize (program capture)")?;
    let event = OwnedEvent::new(false)?;
    // SAFETY: the event is valid and outlives the client (returned after it, dropped after it).
    unsafe { client.SetEventHandle(event.0) }.context("IAudioClient::SetEventHandle")?;
    // SAFETY: initialized client.
    let capture: IAudioCaptureClient = unsafe { client.GetService() }.context("IAudioClient::GetService")?;
    Ok((com, event, client, capture))
}

/// An audio client that captures what process `process_id` and its children play.
fn activate_process_loopback(process_id: u32) -> Result<IAudioClient, Error> {
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: process_id,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // Never dropped: the `windows` crate clears a PROPVARIANT when it is dropped
    // (PropVariantClear), which would free the blob, ours and on the stack, with
    // CoTaskMemFree. Like a C++ PROPVARIANT that is never given to PropVariantClear.
    let mut variant = ManuallyDrop::new(PROPVARIANT::default());
    // SAFETY: a zeroed PROPVARIANT whose plain fields are set: a BLOB pointing at `params`,
    // which outlives the activation (this function waits for it).
    unsafe {
        let inner = &mut *variant.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = BLOB {
            cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pBlobData: (&raw const params).cast_mut().cast(),
        };
    }
    let done = Arc::new(OwnedEvent::new(false)?);
    let handler: IActivateAudioInterfaceCompletionHandler = Activated {
        done: Arc::clone(&done),
    }
    .into();
    // SAFETY: static device path, a valid IID, a PROPVARIANT that lives until the end of this
    // function, and a callback object Windows keeps a reference to while it needs it.
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&raw const *variant),
            &handler,
        )
    }
    .context("ActivateAudioInterfaceAsync")?;
    if !wait_for(&done, 5_000)? {
        return Err(Error::Format("Windows did not open the capture in time".to_owned()));
    }
    activated_client(&operation)
}

fn activated_client(operation: &IActivateAudioInterfaceAsyncOperation) -> Result<IAudioClient, Error> {
    let mut result = HRESULT(0);
    let mut unknown: Option<IUnknown> = None;
    // SAFETY: completed operation (its callback ran); valid out-pointers.
    unsafe { operation.GetActivateResult(&mut result, &mut unknown) }
        .context("IActivateAudioInterfaceAsyncOperation::GetActivateResult")?;
    result.ok().context("process loopback activation")?;
    unknown
        .ok_or_else(|| Error::Format("Windows opened no capture".to_owned()))?
        .cast()
        .context("QueryInterface(IAudioClient)")
}

/// Told by Windows, on one of its threads, that the activation is done.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated {
    done: Arc<OwnedEvent>,
}

// Called from Windows' threads: checked to be safe to share (see `Notifier`). The macro also
// makes it agile (`IAgileObject`), as Windows requires of this callback.
const _: () = {
    const fn shared_between_threads<T: Send + Sync>() {}
    shared_between_threads::<Activated>();
};

#[allow(non_snake_case)]
impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _operation: Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        // SAFETY: the event stays open as long as this `Arc` holds it.
        unsafe { SetEvent(self.done.0) }
    }
}

/// How the tone was played.
struct Played {
    format: String,
    start: Instant,
    end: Instant,
}

/// Plays the tone into `output_id` for `PLAYING`, on this thread.
fn play_tone(output_id: &str, mode: PlayMode) -> Result<Played, Error> {
    let _com = ComApartment::enter()?;
    let device = device_by_id(&enumerator()?, output_id)?;
    let channels = mix_format(&device).map_or(2, |format| format.channels).clamp(1, 8);
    // Before the client: locals are dropped in reverse, so the client is released before its
    // event is closed.
    let event = OwnedEvent::new(false)?;
    let (client, layout, rate, format) = match mode {
        PlayMode::Shared => {
            let client = activate_client(&device)?;
            let wave = float_format(SAMPLE_RATE, channels);
            // SAFETY: fully initialized format (see `Stream::open`); shared mode takes a
            // periodicity of 0.
            unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    SHARED_BUFFER_100NS,
                    0,
                    (&raw const wave).cast::<WAVEFORMATEX>(),
                    None,
                )
            }
            .context("IAudioClient::Initialize")?;
            let format = format!("shared mode, {SAMPLE_RATE} Hz, {channels} ch, 32-bit float");
            (client, SampleLayout::new(true, 32, 32), SAMPLE_RATE, format)
        }
        PlayMode::Exclusive => {
            let exclusive = exclusive::open(&device, channels, &EXCLUSIVE_RATES).map_err(|refusal| match refusal {
                Refusal::Failed(error) => error,
                refusal => Error::Format(refusal.to_string()),
            })?;
            let format = format!("exclusive mode, {}", exclusive.describe(channels));
            (exclusive.client, exclusive.layout, exclusive.rate, format)
        }
    };
    // SAFETY: the event is valid and outlives the client (declared before it).
    unsafe { client.SetEventHandle(event.0) }.context("IAudioClient::SetEventHandle")?;
    // SAFETY: initialized client.
    let buffer_frames = unsafe { client.GetBufferSize() }.context("IAudioClient::GetBufferSize")?;
    // SAFETY: initialized client.
    let render: IAudioRenderClient = unsafe { client.GetService() }.context("IAudioClient::GetService")?;
    let channels = usize::from(channels);
    let mut tone = Tone::new(rate);
    let mut fill = |frames: u32| -> Result<(), Error> {
        if frames == 0 {
            return Ok(());
        }
        // SAFETY: `frames` is at most what the buffer has free; the pointer it returns is
        // valid for `frames` frames of the stream's format until ReleaseBuffer.
        let data = unsafe { render.GetBuffer(frames) }.context("IAudioRenderClient::GetBuffer")?;
        let frame_bytes = channels * layout.bytes();
        // SAFETY: as above: `frames × frame_bytes` writable bytes at `data`, ours until
        // ReleaseBuffer; no other reference to them exists meanwhile.
        let out = unsafe { std::slice::from_raw_parts_mut(data, frames as usize * frame_bytes) };
        for frame in out.chunks_exact_mut(frame_bytes) {
            let sample = tone.next_sample();
            for slot in frame.chunks_exact_mut(layout.bytes()) {
                layout.write(sample, slot);
            }
        }
        // SAFETY: releases exactly the frames GetBuffer handed over above.
        unsafe { render.ReleaseBuffer(frames, 0) }.context("IAudioRenderClient::ReleaseBuffer")
    };
    // Filled before starting, so that the device starts with audio.
    fill(buffer_frames)?;
    // SAFETY: initialized client with its event set.
    unsafe { client.Start() }.context("IAudioClient::Start")?;
    let _started = Started(&client);
    let start = Instant::now();
    while start.elapsed() < PLAYING {
        if !wait_for(&event, 1_000)? {
            return Err(Error::NoData("the output stopped asking for audio".to_owned()));
        }
        let frames = match mode {
            // Exclusive and event-driven: a whole buffer each time.
            PlayMode::Exclusive => buffer_frames,
            PlayMode::Shared => {
                // SAFETY: started client.
                let padding = unsafe { client.GetCurrentPadding() }.context("IAudioClient::GetCurrentPadding")?;
                buffer_frames.saturating_sub(padding)
            }
        };
        fill(frames)?;
    }
    Ok(Played {
        format,
        start,
        end: Instant::now(),
    })
}
