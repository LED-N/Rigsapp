//! The mute Windows keeps for each microphone (Settings > Sound shows it too): muted there, the
//! microphone is silent for every program, whether it listens to it directly or to Rigsapp's
//! voice. Windows calls back when anything changes it (`IAudioEndpointVolumeCallback`).

use windows::Win32::Media::Audio::AUDIO_VOLUME_NOTIFICATION_DATA;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};

use super::*;

pub(super) fn endpoint_volume(device_id: &str) -> Result<IAudioEndpointVolume, Error> {
    let device = device_by_id(&enumerator()?, device_id)?;
    // SAFETY: valid device, no activation parameters.
    unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }.context("IMMDevice::Activate")
}

/// Mutes a microphone or an output (endpoint ID) for every program, or lets it be heard again.
pub fn set_device_muted(device_id: &str, muted: bool) -> Result<(), Error> {
    let _com = ComApartment::enter()?;
    let volume = endpoint_volume(device_id)?;
    // SAFETY: valid interface; no event context.
    unsafe { volume.SetMute(muted, std::ptr::null()) }.context("IAudioEndpointVolume::SetMute")
}

/// Follows the mute of one microphone, without polling. Not `Send`, like `Capture`: create it
/// on the thread that waits.
pub struct MuteWatch {
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
    changed: Arc<OwnedEvent>,
    stop: Arc<OwnedEvent>,
    // Last: COM is uninitialized after the interfaces above are released.
    _com: ComApartment,
}

impl MuteWatch {
    pub fn new(device_id: &str) -> Result<Self, Error> {
        let com = ComApartment::enter()?;
        let volume = endpoint_volume(device_id)?;
        let changed = Arc::new(OwnedEvent::new(false)?);
        let callback: IAudioEndpointVolumeCallback = VolumeNotifier {
            changed: Arc::clone(&changed),
        }
        .into();
        // SAFETY: valid interface and callback object; it stays registered (and alive: we hold
        // a reference) until `drop` unregisters it.
        unsafe { volume.RegisterControlChangeNotify(&callback) }
            .context("IAudioEndpointVolume::RegisterControlChangeNotify")?;
        Ok(Self {
            volume,
            callback,
            changed,
            stop: Arc::new(OwnedEvent::new(true)?),
            _com: com,
        })
    }

    pub fn stopper(&self) -> Stopper {
        Stopper(Arc::clone(&self.stop))
    }

    pub fn muted(&self) -> Result<bool, Error> {
        // SAFETY: valid interface.
        let muted = unsafe { self.volume.GetMute() }.context("IAudioEndpointVolume::GetMute")?;
        Ok(muted.as_bool())
    }

    /// Blocks until the volume or the mute changes (`true`), or a `Stopper` stops it (`false`).
    pub fn wait(&mut self) -> Result<bool, Error> {
        let events = [self.stop.0, self.changed.0];
        // SAFETY: two valid event handles, owned by `self` for the whole call.
        let wait = unsafe { WaitForMultipleObjects(&events, false, INFINITE) };
        match wait.0.wrapping_sub(WAIT_OBJECT_0.0) {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Error::Os {
                call: "WaitForMultipleObjects",
                code: wait.0 as i32,
                message: "unexpected wait result".to_owned(),
            }),
        }
    }
}

impl Drop for MuteWatch {
    fn drop(&mut self) {
        // SAFETY: unregisters, once, the callback `new` registered: Windows stops calling it.
        let _ = unsafe { self.volume.UnregisterControlChangeNotify(&self.callback) };
    }
}

/// What Windows calls when the volume or the mute changes, on a thread of its own: it only
/// sets the event.
#[implement(IAudioEndpointVolumeCallback)]
struct VolumeNotifier {
    changed: Arc<OwnedEvent>,
}

// Called from Windows' threads: checked as for `Notifier`.
const _: () = {
    const fn shared_between_threads<T: Send + Sync>() {}
    shared_between_threads::<VolumeNotifier>();
};

#[allow(non_snake_case)]
impl IAudioEndpointVolumeCallback_Impl for VolumeNotifier_Impl {
    fn OnNotify(&self, _data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        // SAFETY: the event stays open as long as this `Arc` holds it.
        let _ = unsafe { SetEvent(self.changed.0) };
        Ok(())
    }
}
