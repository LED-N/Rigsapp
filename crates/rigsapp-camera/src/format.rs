//! The formats: those of the camera the module can treat, and what programs are offered instead.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_AM_FORMAT_TYPE, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE,
    MF_MT_FIXED_SIZE_SAMPLES, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SAMPLE_SIZE, MF_MT_SUBTYPE,
    MF_MT_USER_DATA, MF_MT_VIDEO_NOMINAL_RANGE, MFCreateMediaType, MFMediaType_Video, MFVideoFormat_MJPG,
    MFVideoFormat_NV12, MFVideoFormat_YUY2,
};
use windows::core::{GUID, Result};

/// How the camera gives a picture, the easiest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Coding {
    Nv12,
    Yuy2,
    /// Photographs in a row: what USB cameras send for large pictures.
    Jpeg,
    /// The module only passes it on.
    Other,
}

/// A format as far as it matters here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub kind: GUID,
    pub width: u32,
    pub height: u32,
    pub rate: u64,
}

impl Format {
    pub fn of(kind: &IMFMediaType) -> Self {
        // SAFETY: a live object and static keys.
        unsafe {
            let size = kind.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or_default();
            Self {
                kind: kind.GetGUID(&MF_MT_SUBTYPE).unwrap_or_default(),
                width: (size >> 32) as u32,
                height: size as u32,
                rate: kind.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or_default(),
            }
        }
    }

    pub fn coding(self) -> Coding {
        [
            (MFVideoFormat_NV12, Coding::Nv12),
            (MFVideoFormat_YUY2, Coding::Yuy2),
            (MFVideoFormat_MJPG, Coding::Jpeg),
        ]
        .into_iter()
        .find(|(kind, _)| *kind == self.kind)
        .map_or(Coding::Other, |(_, coding)| coding)
    }

    /// Sizes the effects take.
    fn treatable(self) -> bool {
        let fits = |side: u32| (32..=4096).contains(&side) && side.is_multiple_of(2);
        self.coding() != Coding::Other && fits(self.width) && fits(self.height)
    }
}

/// What programs may choose, and what is then asked of the camera.
pub struct Choice {
    pub camera: IMFMediaType,
    pub offered: IMFMediaType,
    pub coding: Coding,
}

pub fn copy(kind: &IMFMediaType) -> Result<IMFMediaType> {
    // SAFETY: live objects.
    unsafe {
        let copy = MFCreateMediaType()?;
        kind.CopyAllItems(&copy)?;
        Ok(copy)
    }
}

/// The same picture in NV12, which every program takes.
fn as_nv12(kind: &IMFMediaType) -> Result<IMFMediaType> {
    let format = Format::of(kind);
    let result = copy(kind)?;
    // SAFETY: a live object and static keys; removing what is not there is no error.
    unsafe {
        if format.coding() != Coding::Nv12 {
            let _ = result.DeleteItem(&MF_MT_USER_DATA);
            let _ = result.DeleteItem(&MF_MT_AM_FORMAT_TYPE);
            let _ = result.DeleteItem(&MF_MT_AVG_BITRATE);
        }
        if format.coding() == Coding::Jpeg {
            // Windows' decoder gives brightness from 16 to 235.
            result.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, 2)?;
        }
        result.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        result.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        result.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        result.SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, 1)?;
        result.SetUINT32(&MF_MT_DEFAULT_STRIDE, format.width)?;
        result.SetUINT32(&MF_MT_SAMPLE_SIZE, format.width * format.height * 3 / 2)?;
    }
    Ok(result)
}

/// From all that the camera offers for a stream. `treat`: the stream films people (not still
/// pictures or other data). Each size and rate is offered once, from its easiest coding; a
/// stream the module cannot treat is passed on whole.
pub fn choices(camera: Vec<IMFMediaType>, treat: bool) -> Result<Vec<Choice>> {
    let mut list: Vec<Choice> = Vec::new();
    if treat {
        for kind in &camera {
            let format = Format::of(kind);
            if !format.treatable() {
                continue;
            }
            let same = list.iter_mut().find(|choice| {
                let other = Format::of(&choice.camera);
                (other.width, other.height, other.rate) == (format.width, format.height, format.rate)
            });
            let choice = Choice {
                camera: kind.clone(),
                offered: as_nv12(kind)?,
                coding: format.coding(),
            };
            match same {
                Some(same) if choice.coding < same.coding => *same = choice,
                Some(_) => {}
                None => list.push(choice),
            }
        }
    }
    if list.is_empty() {
        for kind in camera {
            list.push(Choice {
                offered: kind.clone(),
                camera: kind,
                coding: Coding::Other,
            });
        }
    }
    Ok(list)
}
