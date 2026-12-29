//! The user's own pictures for the keys. The interface reads the file they chose, whatever its
//! kind, and keeps it here as plain pixels: the service has nothing to decode.
//!
//! `%APPDATA%\Rigsapp\decks\<name>.rgb`: how many pictures, their width and height, how long each
//! stays (ms), then their pixels. Several make an animation.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::face::Raster;
use crate::storage;

const MAGIC: &[u8; 4] = b"RDP1";
/// Longest side: no key is larger, and the wide screens stretch little.
pub const SIDE: usize = 200;
pub const MAX_FRAMES: usize = 24;
/// A deck takes a few milliseconds per key: ten pictures a second at most.
pub const MIN_MS: u16 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Film {
    /// Each picture, and how long it stays.
    pub frames: Vec<(Raster, u16)>,
}

impl Film {
    /// The picture shown `ms` after it began, and how long until the next; `None`: nothing moves.
    pub fn at(&self, ms: u64) -> (usize, Option<u64>) {
        let whole: u64 = self.frames.iter().map(|(_, stays)| u64::from(*stays)).sum();
        if self.frames.len() < 2 || whole == 0 {
            return (0, None);
        }
        let mut left = ms % whole;
        for (index, (_, stays)) in self.frames.iter().enumerate() {
            let stays = u64::from(*stays);
            if left < stays {
                return (index, Some(stays - left));
            }
            left -= stays;
        }
        (0, None)
    }

    pub fn bytes(&self) -> Vec<u8> {
        let Some((first, _)) = self.frames.first() else {
            return Vec::new();
        };
        let mut bytes = MAGIC.to_vec();
        bytes.push(self.frames.len() as u8);
        bytes.extend([first.width as u8, first.height as u8]);
        for (_, ms) in &self.frames {
            bytes.extend(ms.to_le_bytes());
        }
        for (picture, _) in &self.frames {
            bytes.extend(&picture.rgb);
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let rest = bytes.strip_prefix(MAGIC)?;
        let (&[count, width, height], rest) = rest.split_first_chunk::<3>()?;
        let (count, width, height) = (usize::from(count), usize::from(width), usize::from(height));
        if !(1..=MAX_FRAMES).contains(&count) || !(1..=SIDE).contains(&width) || !(1..=SIDE).contains(&height) {
            return None;
        }
        let (stays, pixels) = rest.split_at_checked(count * 2)?;
        let size = width * height * 3;
        if pixels.len() != size * count {
            return None;
        }
        let frames = pixels.chunks_exact(size).zip(stays.chunks_exact(2)).map(|(rgb, ms)| {
            let ms = u16::from_le_bytes([ms[0], ms[1]]).max(MIN_MS);
            (
                Raster {
                    width,
                    height,
                    rgb: rgb.to_vec(),
                },
                ms,
            )
        });
        Some(Self {
            frames: frames.collect(),
        })
    }
}

/// Sixteen letters and digits: nothing that could lead out of the folder.
pub fn is_name(name: &str) -> bool {
    name.len() == 16
        && name
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn folder() -> io::Result<PathBuf> {
    Ok(storage::folder()?.join("decks"))
}

fn file(folder: &Path, name: &str) -> io::Result<PathBuf> {
    if is_name(name) {
        Ok(folder.join(format!("{name}.rgb")))
    } else {
        Err(io::Error::from(io::ErrorKind::InvalidInput))
    }
}

/// Keeps it, under a name made of what it holds: the same picture chosen twice is kept once.
pub fn save(folder: &Path, film: &Film) -> io::Result<String> {
    let bytes = film.bytes();
    // FNV-1a, 64 bits.
    let hash = bytes.iter().fold(0xCBF2_9CE4_8422_2325_u64, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
    });
    let name = format!("{hash:016x}");
    let path = file(folder, &name)?;
    if !path.exists() {
        storage::atomic(&path, &bytes)?;
    }
    Ok(name)
}

pub fn load(folder: &Path, name: &str) -> io::Result<Film> {
    let path = file(folder, name)?;
    let largest = 64 + SIDE * SIDE * 3 * MAX_FRAMES;
    if fs::metadata(&path)?.len() > largest as u64 {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Film::from_bytes(&fs::read(path)?).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
}
