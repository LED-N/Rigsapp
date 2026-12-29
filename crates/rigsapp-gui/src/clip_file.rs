//! Turns the photo, the GIF or the video the user chose into the clip a keyboard shows. The file itself is
//! only read: what is kept is the clip, in the user's settings folder.

use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use rigsapp_core::light_show::Clip;
use rigsapp_core::light_show::clip::{self, About, LONGEST_MS, Picture};
use rigsapp_core::{log, storage};

use crate::gif;

/// Larger GIFs are not read: they are read whole.
const LARGEST_GIF: u64 = 64 * 1024 * 1024;
/// A GIF is read with at least half as many points across: four for each one kept.
const GIF_WIDTH: usize = 128;
/// The pictures Windows reads by themselves; any other file is taken for a video.
const PHOTOS: [&str; 12] = [
    "jpg", "jpeg", "jpe", "jfif", "png", "webp", "bmp", "heic", "heif", "avif", "tif", "tiff",
];

/// Reads [`LONGEST_MS`] at most of the file at `path`, from `start_ms`, and keeps it. Takes
/// seconds for a large video: on a thread of its own. `go_on`: still wanted; `Ok(None)`: it was
/// not any more.
pub fn import(
    path: &Path,
    start_ms: u32,
    go_on: &mut dyn FnMut() -> bool,
) -> Result<Option<(String, Arc<Clip>)>, String> {
    let is = |one: &str| path.extension().is_some_and(|kind| kind.eq_ignore_ascii_case(one));
    let read = if is("gif") {
        gif_clip(path, start_ms).map(Some)
    } else if PHOTOS.into_iter().any(is) {
        photo_clip(path).map(Some)
    } else {
        video_clip(path, start_ms, go_on)
    };
    let Some(mut clip) = read?.filter(|_| go_on()) else {
        return Ok(None);
    };
    clip.about.name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.clone_into(&mut clip.about.source);
    let folder = folder().map_err(|error| error.to_string())?;
    let id = clip::save(&folder, &clip).map_err(|error| error.to_string())?;
    if !crate::decks_page::is_demo() {
        let tidied = storage::folder().and_then(|settings| clip::tidy(&folder, &settings, SystemTime::now()));
        if let Err(error) = tidied {
            log::line(format_args!("Old clips were not looked at ({error})."));
        }
    }
    Ok(Some((id, Arc::new(clip))))
}

/// Where clips are kept; the demo has its own place.
pub fn folder() -> std::io::Result<std::path::PathBuf> {
    if crate::decks_page::is_demo() {
        return Ok(std::env::temp_dir().join("Rigsapp-demo-clips"));
    }
    clip::folder()
}

fn gif_clip(path: &Path, start_ms: u32) -> Result<Clip, String> {
    let size = std::fs::metadata(path).map_err(|error| error.to_string())?.len();
    if size > LARGEST_GIF {
        return Err(format!("{} MB, 64 at most", size / 1024 / 1024));
    }
    let file = std::fs::read(path).map_err(|error| error.to_string())?;
    let frames = gif::read_colours(&file, GIF_WIDTH).ok_or("not a GIF")?;
    cut(&frames, start_ms).ok_or_else(|| "no picture in it".to_owned())
}

/// The part of `frames` that a clip keeps.
fn cut(frames: &[gif::Frame], start_ms: u32) -> Option<Clip> {
    let first = frames.first()?;
    let (width, height) = (first.width as u32, first.height as u32);
    let source_ms = frames.iter().fold(0u32, |sum, frame| sum.saturating_add(frame.ms));
    let start_ms = start_ms.min(source_ms.saturating_sub(1_000));
    let mut pictures = Vec::new();
    let mut from = 0u32;
    for frame in frames {
        let to = from.saturating_add(frame.ms);
        if to > start_ms && from < start_ms.saturating_add(LONGEST_MS) {
            pictures.push(Picture {
                at_ms: from.saturating_sub(start_ms),
                points: clip::shrunk(width, height, |x, y| {
                    let at = (y * frame.width + x) * 3;
                    [frame.grey[at], frame.grey[at + 1], frame.grey[at + 2]]
                }),
            });
        }
        from = to;
    }
    // One picture without a length: it stays.
    let length_ms = (source_ms - start_ms).clamp(1, LONGEST_MS);
    let about = About {
        source_ms,
        start_ms,
        length_ms,
        width,
        height,
        ..About::default()
    };
    Clip::new(about, &pictures)
}

#[cfg(windows)]
fn photo_clip(path: &Path) -> Result<Clip, String> {
    rigsapp_devices::photo_file::read(path)
}

/// Only to see the page on another system: a photo taken upright lies on its side.
#[cfg(not(windows))]
fn photo_clip(path: &Path) -> Result<Clip, String> {
    let photo = slint::Image::load_from_path(path)
        .ok()
        .and_then(|photo| photo.to_rgba8())
        .ok_or("not a picture")?;
    let (width, height) = (photo.width(), photo.height());
    let points = photo.as_slice();
    clip::Clip::photo(width, height, |x, y| {
        let point = points[y * width as usize + x];
        [point.r, point.g, point.b]
    })
    .ok_or_else(|| "no picture in it".to_owned())
}

#[cfg(windows)]
fn video_clip(path: &Path, start_ms: u32, go_on: &mut dyn FnMut() -> bool) -> Result<Option<Clip>, String> {
    rigsapp_devices::video_file::read(path, start_ms, go_on)
}

#[cfg(not(windows))]
fn video_clip(_: &Path, _: u32, _: &mut dyn FnMut() -> bool) -> Result<Option<Clip>, String> {
    Err("only on Windows".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_gif_is_cut_where_asked() {
        // A second each: 0, 10, 20…
        let frames: Vec<gif::Frame> = (0..20)
            .map(|second| gif::Frame {
                grey: vec![second * 10; 4 * 2 * 3],
                width: 4,
                height: 2,
                ms: 1_000,
            })
            .collect();
        let clip = cut(&frames, 0).unwrap();
        assert_eq!((clip.about.source_ms, clip.about.length_ms), (20_000, LONGEST_MS));
        let clip = cut(&frames, 5_000).unwrap();
        assert_eq!((clip.about.start_ms, clip.about.length_ms), (5_000, LONGEST_MS));
        // Past what leaves twelve seconds, it is shorter; from the end, there is still a second.
        assert_eq!(cut(&frames, 15_000).unwrap().about.length_ms, 5_000);
        assert_eq!(cut(&frames, 90_000).unwrap().about.length_ms, 1_000);
        assert!(cut(&[], 0).is_none());
    }
}
