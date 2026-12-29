//! The volume Windows keeps for each microphone and output, whoever made it (Settings > Sound
//! shows it too): the whole device, not one program (that is `mixer`). No stream is opened.

use super::mute::endpoint_volume;
use super::*;
use crate::Volume;

/// `device_id`: an endpoint ID (`DeviceInfo::id`).
pub fn device_volume(device_id: &str) -> Result<Volume, Error> {
    let _com = ComApartment::enter()?;
    let volume = endpoint_volume(device_id)?;
    // SAFETY: valid interface.
    let level =
        unsafe { volume.GetMasterVolumeLevelScalar() }.context("IAudioEndpointVolume::GetMasterVolumeLevelScalar")?;
    // SAFETY: valid interface.
    let muted = unsafe { volume.GetMute() }.context("IAudioEndpointVolume::GetMute")?;
    Ok(Volume {
        level: (level.clamp(0.0, 1.0) * 100.0).round() as u8,
        muted: muted.as_bool(),
    })
}

/// `level`: 0 to 100; above, 100.
pub fn set_device_volume(device_id: &str, level: u8) -> Result<(), Error> {
    let _com = ComApartment::enter()?;
    let volume = endpoint_volume(device_id)?;
    // SAFETY: valid interface, a scalar from 0 to 1, no event context.
    unsafe { volume.SetMasterVolumeLevelScalar(f32::from(level.min(100)) / 100.0, std::ptr::null()) }
        .context("IAudioEndpointVolume::SetMasterVolumeLevelScalar")
}
