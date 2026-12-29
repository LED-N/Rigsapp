//! From the camera's picture to the one programs get, in memory Windows provides.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::mem::ManuallyDrop;
use std::slice;
use std::time::{Duration, Instant};

use rigsapp_backdrop::settings::{self, Effect, Watched};
use rigsapp_backdrop::{Frame, Treatment};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMF2DBuffer2, IMFActivate, IMFMediaBuffer, IMFMediaType, IMFSample, IMFTransform,
    IMFVideoSampleAllocator, MF_E_INVALIDMEDIATYPE, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
    MF_E_UNEXPECTED, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_SUBTYPE, MF2DBuffer_LockFlags_Read,
    MF2DBuffer_LockFlags_ReadWrite, MFCreate2DMediaBuffer, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateVideoSampleAllocatorEx, MFMediaType_Video, MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_ENUM_FLAG_SYNCMFT, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO,
    MFTEnumEx, MFVideoFormat_MJPG, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Variant::VT_UNKNOWN;
use windows::core::{Error, GUID, Interface, Result};

use crate::format::{Coding, Format};
use crate::journal;

/// How often the settings are looked at while filming.
const LOOK: Duration = Duration::from_millis(400);
/// Pictures that programs may hold at the same time.
const SAMPLES: u32 = 10;
/// An effect that takes longer than this, so many times in a row, is left out: the picture
/// matters more. It is tried again a little later, on one picture: a game that starts keeps a PC
/// busy for a while only.
const TOO_LONG: Duration = Duration::from_millis(300);
const TOO_MANY: u32 = 5;
const TRY_AGAIN: Duration = Duration::from_secs(10);

/// Everything needed to treat the pictures of a stream; made when it starts, gone when it stops.
pub struct Studio {
    format: Format,
    coding: Coding,
    decoder: Option<Decoder>,
    allocator: Option<IMFVideoSampleAllocator>,
    settings: Watched,
    looked: Option<Instant>,
    treatment: Treatment,
    /// Too long so many times in a row.
    slow: u32,
    /// Since when the effect is left out; the user is told ([`settings::set_busy`]).
    left_out: Option<Instant>,
    /// What was already written in the journal.
    told: Vec<&'static str>,
}

impl Studio {
    pub fn new(
        camera: &IMFMediaType,
        offered: &IMFMediaType,
        coding: Coding,
        provided: Option<&IMFVideoSampleAllocator>,
    ) -> Result<Self> {
        let decoder = match coding {
            Coding::Jpeg => Some(Decoder::new(camera)?),
            _ => None,
        };
        let allocator = provided
            .and_then(|allocator| ready(allocator.clone(), offered).ok())
            .or_else(|| ready(own_allocator().ok()?, offered).ok());
        if let Some(folder) = settings::folder() {
            settings::set_busy(&folder, false);
        }
        Ok(Self {
            format: Format::of(offered),
            coding,
            decoder,
            allocator,
            settings: Watched::new(settings::folder()),
            looked: None,
            treatment: Treatment::default(),
            slow: 0,
            left_out: None,
            told: Vec::new(),
        })
    }

    /// The picture for the programs: with its effect, or as the camera gave it when something
    /// goes wrong. `None`: nothing can be made of this one.
    pub fn treat(&mut self, sample: &IMFSample) -> Option<IMFSample> {
        let result = match self.convert(sample) {
            Ok(Some(result)) => result,
            Ok(None) => {
                self.tell_once("a picture was not whole", None);
                return self.untouched(sample);
            }
            Err(error) => {
                self.tell_once("a picture could not be read", Some(&error));
                return self.untouched(sample);
            }
        };
        if let Err(error) = self.effect(&result) {
            self.tell_once("the effect was left out", Some(&error));
        }
        if let Err(error) = describe(sample, &result) {
            self.tell_once("a picture was not described", Some(&error));
        }
        Some(result)
    }

    /// The camera's own picture, where it has the coding the programs were told.
    fn untouched(&self, sample: &IMFSample) -> Option<IMFSample> {
        (self.coding == Coding::Nv12).then(|| sample.clone())
    }

    fn tell_once(&mut self, what: &'static str, error: Option<&Error>) {
        if self.told.contains(&what) {
            return;
        }
        self.told.push(what);
        match error {
            Some(error) => journal::line(format_args!("{what}: {:#010x}", error.code().0)),
            None => journal::line(format_args!("{what}")),
        }
    }

    /// The camera's picture, in the coding the programs get. `None`: it is not whole.
    fn convert(&mut self, sample: &IMFSample) -> Result<Option<IMFSample>> {
        let (width, height) = (self.format.width as usize, self.format.height as usize);
        let result = self.sample()?;
        // SAFETY: a live sample with one buffer, made just above.
        let target = unsafe { result.GetBufferByIndex(0) }?;
        // SAFETY: a live sample.
        let source = unsafe { sample.ConvertToContiguousBuffer() }?;
        let drawn = with_picture(&target, width, height, 3, true, |out| match self.coding {
            Coding::Nv12 => with_picture(&source, width, height, 3, false, |from| {
                copy_nv12(from.bytes, from.stride, from.stride * height, out, width, height)
            })?,
            Coding::Yuy2 => with_picture(&source, width, height, 4, false, |from| {
                yuy2_to_nv12(from.bytes, from.stride, out, width, height)
            })?,
            Coding::Jpeg => match &mut self.decoder {
                Some(decoder) => decoder.decode(sample, |bytes, stride, lines| {
                    copy_nv12(bytes, stride, stride * lines, out, width, height)
                }),
                None => Err(MF_E_UNEXPECTED.into()),
            },
            Coding::Other => Err(MF_E_UNEXPECTED.into()),
        })??;
        // SAFETY: live objects.
        unsafe {
            let length = match target.cast::<IMF2DBuffer>() {
                Ok(plane) => plane.GetContiguousLength()?,
                Err(_) => target.GetMaxLength()?,
            };
            target.SetCurrentLength(length)?;
        }
        Ok(drawn.then_some(result))
    }

    /// Puts the effect asked for on a picture; on an error, the picture stays as it is.
    fn effect(&mut self, picture: &IMFSample) -> Result<()> {
        self.look();
        if self.settings.effect() == Effect::Off && self.settings.adjust().is_neutral() {
            self.treatment = Treatment::default();
            return Ok(());
        }
        if self.left_out.is_some_and(|since| since.elapsed() < TRY_AGAIN) {
            return Ok(());
        }
        let (width, height) = (self.format.width as usize, self.format.height as usize);
        // SAFETY: a live sample with one buffer, made by `convert`.
        let target = unsafe { picture.GetBufferByIndex(0) }?;
        let start = Instant::now();
        with_picture(&target, width, height, 3, true, |out| {
            let (luma, chroma) = out.bytes.split_at_mut(out.stride * height);
            self.treatment.apply(
                &mut Frame {
                    width,
                    height,
                    stride: out.stride,
                    luma,
                    chroma,
                },
                &self.settings,
            );
        })?;
        self.slow = if start.elapsed() > TOO_LONG { self.slow + 1 } else { 0 };
        match self.left_out {
            Some(_) if self.slow > 0 => self.left_out = Some(Instant::now()),
            Some(_) => self.leave_out(false),
            None if self.slow >= TOO_MANY => self.leave_out(true),
            None => {}
        }
        Ok(())
    }

    fn leave_out(&mut self, busy: bool) {
        self.left_out = busy.then(Instant::now);
        journal::line(format_args!(
            "{}",
            if busy {
                "this PC is too busy for the effect: left out"
            } else {
                "the effect is back"
            }
        ));
        if let Some(folder) = settings::folder() {
            settings::set_busy(&folder, busy);
        }
    }

    fn look(&mut self) {
        if self.looked.is_none_or(|at| at.elapsed() >= LOOK) {
            self.looked = Some(Instant::now());
            let before = (self.settings.effect(), self.settings.adjust());
            self.settings.refresh();
            if (self.settings.effect(), self.settings.adjust()) != before {
                self.slow = 0;
                if self.left_out.is_some() {
                    self.leave_out(false);
                }
                let changes: Vec<_> = self.settings.adjust().changes().collect();
                journal::line(format_args!("effect: {:?}, {changes:?}", self.settings.effect()));
            }
        }
    }

    /// Memory for a picture: Windows' own, ready for the programs, or ordinary memory when it
    /// has none left (a program may hold every picture).
    fn sample(&mut self) -> Result<IMFSample> {
        if let Some(allocator) = &self.allocator {
            // SAFETY: a live object, initialised by `ready`.
            match unsafe { allocator.AllocateSample() } {
                Ok(sample) => return Ok(sample),
                Err(error) => self.tell_once("ordinary memory used", Some(&error)),
            }
        }
        // SAFETY: live objects.
        unsafe {
            let buffer = MFCreate2DMediaBuffer(self.format.width, self.format.height, MFVideoFormat_NV12.data1, false)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            Ok(sample)
        }
    }
}

impl Drop for Studio {
    fn drop(&mut self) {
        if let Some(allocator) = &self.allocator {
            // SAFETY: a live object, initialised by `ready`; pictures still held stay valid.
            let _ = unsafe { allocator.UninitializeSampleAllocator() };
        }
    }
}

/// What the camera says of its picture stays true of ours: its time, and the simple facts. Not
/// the objects it carries, which would keep the camera's own memory from going back to it; and what Windows wrote on its
/// own memory is left there.
fn describe(sample: &IMFSample, result: &IMFSample) -> Result<()> {
    // SAFETY: live objects and valid out-pointers.
    unsafe {
        for index in 0..sample.GetCount()? {
            let (mut key, mut value) = (GUID::zeroed(), PROPVARIANT::default());
            sample.GetItemByIndex(index, &raw mut key, Some(&raw mut value))?;
            if value.vt() != VT_UNKNOWN {
                result.SetItem(&raw const key, &raw const value)?;
            }
        }
        if let Ok(time) = sample.GetSampleTime() {
            result.SetSampleTime(time)?;
        }
        if let Ok(duration) = sample.GetSampleDuration() {
            result.SetSampleDuration(duration)?;
        }
        result.SetSampleFlags(sample.GetSampleFlags().unwrap_or_default())
    }
}

fn own_allocator() -> Result<IMFVideoSampleAllocator> {
    let mut allocator = std::ptr::null_mut();
    // SAFETY: a valid out-pointer for the interface named, which then owns the reference.
    unsafe {
        MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocator::IID, &raw mut allocator)?;
        Ok(IMFVideoSampleAllocator::from_raw(allocator))
    }
}

fn ready(allocator: IMFVideoSampleAllocator, kind: &IMFMediaType) -> Result<IMFVideoSampleAllocator> {
    // SAFETY: live objects.
    unsafe { allocator.InitializeSampleAllocator(SAMPLES, kind) }?;
    Ok(allocator)
}

/// A picture's memory, while it is locked.
struct Locked<'a> {
    bytes: &'a mut [u8],
    stride: usize,
}

/// Locks a picture of `height` lines, gives its bytes to `work`, and unlocks it. `halves`: how
/// many bytes two points take (3 for NV12, 4 for YUY2).
fn with_picture<T>(
    buffer: &IMFMediaBuffer,
    width: usize,
    height: usize,
    halves: usize,
    write: bool,
    work: impl FnOnce(&mut Locked) -> T,
) -> Result<T> {
    // NV12 lines have one byte per point, and there are half as many more; YUY2 has two.
    let (line, lines) = if halves == 3 {
        (width, height * 3 / 2)
    } else {
        (width * 2, height)
    };
    if let Ok(plane) = buffer.cast::<IMF2DBuffer2>() {
        let flags = if write {
            MF2DBuffer_LockFlags_ReadWrite
        } else {
            MF2DBuffer_LockFlags_Read
        };
        let (mut first, mut start) = (std::ptr::null_mut(), std::ptr::null_mut());
        let (mut pitch, mut length) = (0i32, 0u32);
        // SAFETY: valid out-pointers; unlocked below.
        unsafe {
            plane.Lock2DSize(flags, &raw mut first, &raw mut pitch, &raw mut start, &raw mut length)?;
        }
        let stride = usize::try_from(pitch).unwrap_or(0);
        let whole =
            !first.is_null() && first == start && stride >= line && length as usize >= stride * (lines - 1) + line;
        let result = whole.then(|| {
            // SAFETY: while locked, `length` bytes at `first` are this buffer's, and only ours.
            let bytes = unsafe { slice::from_raw_parts_mut(first, length as usize) };
            work(&mut Locked { bytes, stride })
        });
        // SAFETY: locked above; no byte is used any more.
        unsafe { plane.Unlock2D() }?;
        return result.ok_or_else(|| MF_E_INVALIDMEDIATYPE.into());
    }
    let mut first = std::ptr::null_mut();
    let mut length = 0u32;
    let mut most = 0u32;
    // SAFETY: valid out-pointers; unlocked below.
    unsafe { buffer.Lock(&raw mut first, Some(&raw mut most), Some(&raw mut length)) }?;
    let size = if write { most } else { length } as usize;
    let result = (!first.is_null() && size >= line * lines).then(|| {
        // SAFETY: while locked, `size` bytes at `first` are this buffer's, and only ours.
        let bytes = unsafe { slice::from_raw_parts_mut(first, size) };
        work(&mut Locked { bytes, stride: line })
    });
    // SAFETY: locked above; no byte is used any more.
    unsafe { buffer.Unlock() }?;
    result.ok_or_else(|| MF_E_INVALIDMEDIATYPE.into())
}

/// `false`: the source is not whole.
fn copy_nv12(
    from: &[u8],
    stride: usize,
    colours: usize,
    out: &mut Locked,
    width: usize,
    height: usize,
) -> Result<bool> {
    if stride < width || from.len() < colours + stride * (height / 2 - 1) + width {
        return Ok(false);
    }
    for y in 0..height * 3 / 2 {
        let start = if y < height {
            y * stride
        } else {
            colours + (y - height) * stride
        };
        out.bytes[y * out.stride..][..width].copy_from_slice(&from[start..][..width]);
    }
    Ok(true)
}

/// Two points of YUY2 are Y, U, Y, V; the colours of two lines become one.
fn yuy2_to_nv12(from: &[u8], stride: usize, out: &mut Locked, width: usize, height: usize) -> Result<bool> {
    let (luma, chroma) = out.bytes.split_at_mut(out.stride * height);
    for y in 0..height {
        let source = &from[y * stride..][..width * 2];
        for (out, point) in luma[y * out.stride..][..width].iter_mut().zip(source.chunks_exact(2)) {
            *out = point[0];
        }
        if y % 2 == 0 {
            let next = &from[(y + 1) * stride..][..width * 2];
            let line = &mut chroma[y / 2 * out.stride..][..width];
            for ((out, one), two) in line.iter_mut().zip(source.chunks_exact(2)).zip(next.chunks_exact(2)) {
                *out = u8::midpoint(one[1], two[1]);
            }
        }
    }
    Ok(true)
}

/// Windows' own decoder for the photographs USB cameras send.
struct Decoder {
    transform: IMFTransform,
    /// Of the decoded pictures, which may have more lines than the camera's.
    stride: usize,
    lines: usize,
    buffer: IMFMediaBuffer,
}

impl Decoder {
    fn new(camera: &IMFMediaType) -> Result<Self> {
        let kind = |subtype| MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: subtype,
        };
        let (jpeg, nv12) = (kind(MFVideoFormat_MJPG), kind(MFVideoFormat_NV12));
        let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0;
        // SAFETY: valid pointers. The array comes from the COM allocator and holds `count`
        // references, which are taken out (and so released) before it is freed.
        let found: Vec<IMFActivate> = unsafe {
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_DECODER,
                MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
                Some(&raw const jpeg),
                Some(&raw const nv12),
                &raw mut list,
                &raw mut count,
            )?;
            if list.is_null() {
                Vec::new()
            } else {
                let found = slice::from_raw_parts_mut(list, count as usize)
                    .iter_mut()
                    .filter_map(Option::take)
                    .collect();
                CoTaskMemFree(Some(list.cast_const().cast()));
                found
            }
        };
        let mut problem = Error::from(MF_E_INVALIDMEDIATYPE);
        for decoder in found {
            // SAFETY: a live object, asked for what it is made for; then live objects.
            let transform = unsafe {
                decoder
                    .ActivateObject::<IMFTransform>()
                    .and_then(|transform| transform.SetInputType(0, camera, 0).map(|()| transform))
            };
            match transform.and_then(Self::output) {
                Ok(decoder) => return Ok(decoder),
                Err(error) => problem = error,
            }
        }
        Err(problem)
    }

    /// Chooses its NV12 output, and makes room for a picture.
    fn output(transform: IMFTransform) -> Result<Self> {
        for index in 0.. {
            // SAFETY: a live object; the list ends with an error.
            let kind = unsafe { transform.GetOutputAvailableType(0, index) }?;
            // SAFETY: live objects and static keys throughout.
            unsafe {
                if kind.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_NV12 {
                    continue;
                }
                transform.SetOutputType(0, &kind, 0)?;
                let size = kind.GetUINT64(&MF_MT_FRAME_SIZE)?;
                let (width, lines) = ((size >> 32) as usize, size as u32 as usize);
                let stride = kind
                    .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                    .map_or(width, |stride| (stride as usize).max(width));
                let room = transform
                    .GetOutputStreamInfo(0)?
                    .cbSize
                    .max((stride * lines * 3 / 2) as u32);
                return Ok(Self {
                    buffer: MFCreateMemoryBuffer(room)?,
                    transform,
                    stride,
                    lines,
                });
            }
        }
        Err(MF_E_INVALIDMEDIATYPE.into())
    }

    /// Gives `work` the decoded picture: its bytes, those of a line, and its lines before the
    /// colours start. `false`: nothing came out.
    fn decode(&mut self, sample: &IMFSample, work: impl FnOnce(&[u8], usize, usize) -> Result<bool>) -> Result<bool> {
        // SAFETY: live objects.
        unsafe { self.transform.ProcessInput(0, sample, 0) }?;
        for _ in 0..2 {
            // SAFETY: live objects. The array has one entry, whose references are released
            // below whatever happens.
            let (outcome, picture) = unsafe {
                let provides =
                    self.transform.GetOutputStreamInfo(0)?.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
                let own = if provides {
                    None
                } else {
                    let own = MFCreateSample()?;
                    self.buffer.SetCurrentLength(0)?;
                    own.AddBuffer(&self.buffer)?;
                    Some(own)
                };
                let mut out = [MFT_OUTPUT_DATA_BUFFER {
                    pSample: ManuallyDrop::new(own),
                    ..Default::default()
                }];
                let mut status = 0;
                let outcome = self.transform.ProcessOutput(0, &mut out, &raw mut status);
                let [mut out] = out;
                ManuallyDrop::drop(&mut out.pEvents);
                (outcome, ManuallyDrop::take(&mut out.pSample))
            };
            match outcome {
                Ok(()) => {
                    let Some(picture) = picture else { return Ok(false) };
                    // SAFETY: a live sample, then its buffer, locked while its bytes are read.
                    unsafe {
                        let buffer = picture.ConvertToContiguousBuffer()?;
                        let mut first = std::ptr::null_mut();
                        let mut length = 0;
                        buffer.Lock(&raw mut first, None, Some(&raw mut length))?;
                        let result = if first.is_null() {
                            Ok(false)
                        } else {
                            work(slice::from_raw_parts(first, length as usize), self.stride, self.lines)
                        };
                        buffer.Unlock()?;
                        return result;
                    }
                }
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    *self = Self::output(self.transform.clone())?;
                }
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yuy2_keeps_the_points_and_mixes_the_colours() {
        // 4 × 2 points, lines of 10 bytes; NV12 lines of 5.
        let from = [
            1, 100, 2, 200, 3, 110, 4, 210, 0, 0, 5, 102, 6, 202, 7, 112, 8, 212, 0, 0,
        ];
        let mut bytes = [9; 15];
        let mut out = Locked {
            bytes: &mut bytes,
            stride: 5,
        };
        assert!(yuy2_to_nv12(&from, 10, &mut out, 4, 2).unwrap());
        assert_eq!(bytes, [1, 2, 3, 4, 9, 5, 6, 7, 8, 9, 101, 201, 111, 211, 9]);
    }

    #[test]
    fn a_decoded_picture_may_have_more_lines() {
        // 2 × 2 points decoded as 3 × 4.
        let from = [1, 2, 0, 3, 4, 0, 0, 0, 0, 0, 0, 0, 5, 6, 0, 0, 0, 0];
        let mut bytes = [0; 6];
        let mut out = Locked {
            bytes: &mut bytes,
            stride: 2,
        };
        assert!(copy_nv12(&from, 3, 12, &mut out, 2, 2).unwrap());
        assert_eq!(*out.bytes, [1, 2, 3, 4, 5, 6]);
        assert!(!copy_nv12(&from[..13], 3, 12, &mut out, 2, 2).unwrap());
    }
}
