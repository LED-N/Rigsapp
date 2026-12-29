//! A photo as a clip for the keys, read by Windows itself: JPEG, PNG and WebP, and whatever its
//! codecs add, such as the HEIC photos of an iPhone.

use std::path::Path;

use rigsapp_core::light_show::Clip;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform, ColorManagementMode,
    ExifOrientationMode,
};
use windows::Storage::FileAccessMode;
use windows::Storage::Streams::FileRandomAccessStream;
use windows::core::{HSTRING, Result as WindowsResult};

/// The photo is asked for this wide and this high, out of shape: the same whether it is turned
/// upright before or after. Several points for each one kept.
const SIDE: u32 = 256;

/// The photo at `path`. To be called on a thread of its own: a large one takes a moment.
pub fn read(path: &Path) -> Result<Clip, String> {
    let (width, height, pixels) =
        pixels(path).map_err(|error| format!("{} ({:#010x})", error.message(), error.code().0))?;
    if pixels.len() != (SIDE * SIDE * 4) as usize {
        return Err("no picture in it".to_owned());
    }
    // Its true shape, no larger than what was read.
    let scale = f64::from(SIDE) / f64::from(width.max(height).max(1));
    let shaped = |length: u32| ((f64::from(length) * scale).round() as u32).clamp(1, SIDE);
    let (width, height) = (shaped(width), shaped(height));
    let place = |at: usize, count: u32| at * SIDE as usize / count as usize;
    Clip::photo(width, height, |x, y| {
        let at = (place(y, height) * SIDE as usize + place(x, width)) * 4;
        [pixels[at], pixels[at + 1], pixels[at + 2]]
    })
    .ok_or_else(|| "no picture in it".to_owned())
}

/// Its width and height once upright, then `SIDE` by `SIDE` points: red, green, blue, opacity.
/// What is transparent is black: keys off.
fn pixels(path: &Path) -> WindowsResult<(u32, u32, Vec<u8>)> {
    let file = FileRandomAccessStream::OpenAsync(&HSTRING::from(path), FileAccessMode::Read)?.join()?;
    let decoder = BitmapDecoder::CreateAsync(&file)?.join()?;
    let transform = BitmapTransform::new()?;
    transform.SetScaledWidth(SIDE)?;
    transform.SetScaledHeight(SIDE)?;
    transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    let pixels = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Premultiplied,
            &transform,
            // A phone held upright takes its photos on their side, and says so.
            ExifOrientationMode::RespectExifOrientation,
            // Phones have more colours than a key.
            ColorManagementMode::ColorManageToSRgb,
        )?
        .join()?;
    let pixels = pixels.DetachPixelData()?.to_vec();
    Ok((decoder.OrientedPixelWidth()?, decoder.OrientedPixelHeight()?, pixels))
}
