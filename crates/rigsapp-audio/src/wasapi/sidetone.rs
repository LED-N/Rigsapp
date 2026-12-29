//! Headphones whose sound card plays their own microphone back (USB audio cards often do), with
//! the level Windows shows in their old "Levels" tab. Found in the drawing Windows keeps of the
//! card (`IDeviceTopology`), going up from the headphones: the volume met on the way to the
//! microphone, and not on the way to what programs play. The driver keeps it.

use std::collections::BTreeSet;

use windows::Win32::Media::Audio::{
    Connector, ConnectorType, IAudioMute, IAudioVolumeLevel, IConnector, IDeviceTopology, IPart,
};

use super::*;
use crate::Volume;
use crate::headphones::{level_at, percent_of};

/// No card is drawn deeper; a loop would be.
const DEEPEST: usize = 24;

fn activate<T: Interface>(part: &IPart) -> Option<T> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: valid part; on success, Windows hands over one reference on the interface `T`
    // named by its own IID.
    unsafe {
        part.Activate(CLSCTX_ALL.0, &T::IID, Some(&mut raw)).ok()?;
        (!raw.is_null()).then(|| T::from_raw(raw))
    }
}

/// The paths up from `part`: the parts met, and whether it ends at a jack or a microphone
/// (`true`) or at what programs play.
fn climb(part: &IPart, way: &mut Vec<IPart>, found: &mut Vec<(Vec<IPart>, bool)>) {
    if way.len() >= DEEPEST {
        return;
    }
    // SAFETY: valid part, for the calls of this function; each result is checked.
    let above = unsafe {
        match part.EnumPartsIncoming() {
            Ok(list) => (0..list.GetCount().unwrap_or(0))
                .filter_map(|index| list.GetPart(index).ok())
                .collect(),
            Err(_) => Vec::new(),
        }
    };
    if above.is_empty() {
        // SAFETY: as above.
        let kind = unsafe {
            (part.GetPartType().ok() == Some(Connector))
                .then(|| part.cast::<IConnector>().and_then(|end| end.GetType()).ok())
                .flatten()
        };
        if let Some(kind) = kind {
            found.push((
                way.clone(),
                kind == ConnectorType::Physical_External || kind == ConnectorType::Physical_Internal,
            ));
        }
        return;
    }
    for part in above {
        way.push(part.clone());
        climb(&part, way, found);
        way.pop();
    }
}

fn number(part: &IPart) -> u32 {
    // SAFETY: valid part.
    unsafe { part.GetLocalId() }.unwrap_or(0)
}

struct Sidetone {
    level: IAudioVolumeLevel,
    mute: Option<IAudioMute>,
    lowest: f32,
    highest: f32,
}

fn find(device_id: &str) -> Result<Option<Sidetone>, Error> {
    let device = device_by_id(&enumerator()?, device_id)?;
    // SAFETY: valid device, no activation parameters.
    let topology = unsafe { device.Activate::<IDeviceTopology>(CLSCTX_ALL, None) }.context("IMMDevice::Activate")?;
    // SAFETY: valid topology: an endpoint has one connector, tied to its card.
    let card = unsafe { topology.GetConnector(0).and_then(|end| end.GetConnectedTo()) };
    let Some(start) = card.ok().and_then(|end| end.cast::<IPart>().ok()) else {
        return Ok(None);
    };
    let mut found = Vec::new();
    climb(&start, &mut Vec::new(), &mut found);
    let shared: BTreeSet<u32> = found
        .iter()
        .filter(|(_, microphone)| !microphone)
        .flat_map(|(way, _)| way.iter().map(number))
        .collect();
    for (way, _) in found.iter().filter(|(_, microphone)| *microphone) {
        let own: Vec<_> = way.iter().filter(|part| !shared.contains(&number(part))).collect();
        let Some(level) = own.iter().find_map(|part| activate::<IAudioVolumeLevel>(part)) else {
            continue;
        };
        let (mut lowest, mut highest, mut step) = (0.0, 0.0, 0.0);
        // SAFETY: valid interface, channel 0, out-pointers to locals.
        if unsafe { level.GetLevelRange(0, &mut lowest, &mut highest, &mut step) }.is_err() {
            continue;
        }
        return Ok(Some(Sidetone {
            level,
            mute: own.iter().find_map(|part| activate(part)),
            lowest,
            highest,
        }));
    }
    Ok(None)
}

/// How loud the output `device_id` plays its own microphone back; `None`: its card has no such
/// thing.
pub fn sidetone(device_id: &str) -> Result<Option<Volume>, Error> {
    let _com = ComApartment::enter()?;
    let Some(found) = find(device_id)? else {
        return Ok(None);
    };
    // SAFETY: valid interface, channel 0.
    let level = unsafe { found.level.GetLevel(0) }.context("IAudioVolumeLevel::GetLevel")?;
    // SAFETY: valid interface.
    let muted = found
        .mute
        .as_ref()
        .is_some_and(|mute| unsafe { mute.GetMute() }.is_ok_and(|muted| muted.as_bool()));
    Ok(Some(Volume {
        level: percent_of(level, found.lowest, found.highest),
        muted,
    }))
}

/// Without a mute of its own, muted is the lowest level.
pub fn set_sidetone(device_id: &str, volume: Volume) -> Result<(), Error> {
    let _com = ComApartment::enter()?;
    let found = find(device_id)?
        .ok_or_else(|| Error::Format("these headphones do not play their own microphone back".to_owned()))?;
    let percent = if volume.muted && found.mute.is_none() {
        0
    } else {
        volume.level
    };
    // SAFETY: valid interface, a level within its own range, no event context.
    unsafe {
        found
            .level
            .SetLevelUniform(level_at(percent, found.lowest, found.highest), None)
    }
    .context("IAudioVolumeLevel::SetLevelUniform")?;
    if let Some(mute) = &found.mute {
        // SAFETY: valid interface, no event context.
        unsafe { mute.SetMute(volume.muted, None) }.context("IAudioMute::SetMute")?;
    }
    Ok(())
}
