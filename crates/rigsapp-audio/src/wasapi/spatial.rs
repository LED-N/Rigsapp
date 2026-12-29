//! Windows' own spatial sound, per output (Settings > Sound > Spatial sound): Windows keeps
//! the choice, and does the work in its own engine. Nothing is installed.
//!
//! Microsoft's page says that the program must own the format it sets; other programs do set
//! Windows Sonic this way. A refusal is reported, and what Windows says afterwards is believed.

use windows::Media::Audio::{
    SetDefaultSpatialAudioFormatStatus, SpatialAudioDeviceConfiguration, SpatialAudioFormatSubtype,
};
use windows::core::HSTRING;

use super::*;
use crate::headphones::{Surround, SurroundState};

const FORMATS: [Surround; 3] = [Surround::Sonic, Surround::Dolby, Surround::Dts];

fn format(surround: Surround) -> Option<HSTRING> {
    match surround {
        Surround::Sonic => SpatialAudioFormatSubtype::WindowsSonic(),
        Surround::Dolby => SpatialAudioFormatSubtype::DolbyAtmosForHeadphones(),
        // Unknown to the first Windows 10.
        Surround::Dts => SpatialAudioFormatSubtype::DTSHeadphoneX(),
        Surround::Off | Surround::Other => return None,
    }
    .ok()
}

/// WinRT names an output by its device interface.
fn configuration(device_id: &str) -> Result<SpatialAudioDeviceConfiguration, Error> {
    let path = format!(r"\\?\SWD#MMDEVAPI#{device_id}#{{e6327cad-dcec-4949-ae8a-991e976a79d2}}");
    SpatialAudioDeviceConfiguration::GetForDeviceId(&HSTRING::from(path))
        .context("SpatialAudioDeviceConfiguration::GetForDeviceId")
}

fn is_off(format: &str) -> bool {
    format.chars().all(|c| matches!(c, '{' | '}' | '-' | '0'))
}

fn read(configuration: &SpatialAudioDeviceConfiguration) -> Result<SurroundState, Error> {
    if !configuration
        .IsSpatialAudioSupported()
        .context("IsSpatialAudioSupported")?
    {
        return Ok(SurroundState {
            now: Surround::Off,
            offered: Vec::new(),
        });
    }
    let chosen = configuration
        .DefaultSpatialAudioFormat()
        .context("DefaultSpatialAudioFormat")?
        .to_string();
    let same = |surround: &Surround| format(*surround).is_some_and(|id| id.to_string().eq_ignore_ascii_case(&chosen));
    let now = if is_off(&chosen) {
        Surround::Off
    } else {
        FORMATS.into_iter().find(same).unwrap_or(Surround::Other)
    };
    let offered = FORMATS
        .into_iter()
        .filter(|surround| {
            format(*surround).is_some_and(|id| configuration.IsSpatialAudioFormatSupported(&id).unwrap_or(false))
        })
        .collect();
    Ok(SurroundState { now, offered })
}

/// The surround of the output `device_id` (`DeviceInfo::id`).
pub fn surround(device_id: &str) -> Result<SurroundState, Error> {
    let _com = ComApartment::enter()?;
    read(&configuration(device_id)?)
}

/// Chooses it, for every program; what Windows says then. Windows starts the sound again: it is
/// cut for an instant.
pub fn set_surround(device_id: &str, surround: Surround) -> Result<SurroundState, Error> {
    let _com = ComApartment::enter()?;
    let configuration = configuration(device_id)?;
    let before = read(&configuration)?;
    if before.now == surround || surround == Surround::Other {
        return Ok(before);
    }
    let wanted = match format(surround) {
        Some(id) => vec![id],
        // How Windows wants "none" is not written anywhere.
        None => vec![HSTRING::new(), HSTRING::from("{00000000-0000-0000-0000-000000000000}")],
    };
    let mut refusal = Error::Format("Windows kept its spatial sound as it was".to_owned());
    for id in wanted {
        let status = configuration
            .SetDefaultSpatialAudioFormatAsync(&id)
            .and_then(|setting| setting.join())
            .and_then(|result| result.Status());
        match status {
            Ok(SetDefaultSpatialAudioFormatStatus::Succeeded) => {
                let now = read(&configuration)?;
                if now.now == surround {
                    return Ok(now);
                }
            }
            Ok(status) => {
                refusal = Error::Format(format!("Windows refused this spatial sound ({})", refused(status)));
            }
            Err(error) => {
                refusal = Error::Format(format!("Windows refused this spatial sound: {}", error.message()));
            }
        }
    }
    Err(refusal)
}

fn refused(status: SetDefaultSpatialAudioFormatStatus) -> &'static str {
    match status {
        SetDefaultSpatialAudioFormatStatus::AccessDenied => "access denied",
        SetDefaultSpatialAudioFormatStatus::LicenseExpired => "its licence has expired",
        SetDefaultSpatialAudioFormatStatus::LicenseNotValidForAudioEndpoint => "its licence does not cover this output",
        SetDefaultSpatialAudioFormatStatus::NotSupportedOnAudioEndpoint => "not on this output",
        _ => "no reason given",
    }
}
