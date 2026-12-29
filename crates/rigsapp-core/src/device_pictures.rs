//! The pictures of the user's devices that Rigsapp's window leaves for the tray menu. The
//! window has the drawings of every model; the service, which must stay small, only copies the
//! few that its menu shows (`%LOCALAPPDATA%\Rigsapp\pictures`). One missing is no trouble: the
//! menu then shows the icon of that kind of device.
//!
//! A file: `RGP1`, the width and the height (two bytes each, low byte first), then the pixels
//! from the top left, four bytes each: red, green, blue, opacity, premultiplied.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::storage;

/// The longest side a picture may have.
pub const MOST: u32 = 192;
const MARK: [u8; 4] = *b"RGP1";
const HEAD: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// Premultiplied, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

fn folder() -> io::Result<PathBuf> {
    crate::user_folders::var("LOCALAPPDATA")
        .map(|local| PathBuf::from(local).join("Rigsapp").join("pictures"))
        .ok_or_else(|| io::Error::other("LOCALAPPDATA is not set"))
}

/// The file of the device that calls itself `name`: its letters and digits only.
fn file(name: &str) -> Option<String> {
    let mut file: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(80)
        .collect();
    if !file.contains(|c: char| c != '-') {
        return None;
    }
    // Never a name Windows reserves ("con", "aux").
    file.insert_str(0, "device-");
    file.push_str(".rgp");
    Some(file)
}

/// Keeps the picture of the device `name`; written only when it changed.
pub fn save(name: &str, picture: &Picture) -> io::Result<()> {
    save_in(&folder()?, name, picture)
}

pub fn load(name: &str) -> io::Result<Picture> {
    load_in(&folder()?, name)
}

fn save_in(folder: &Path, name: &str, picture: &Picture) -> io::Result<()> {
    let Some(file) = file(name) else {
        return Ok(());
    };
    if !is_whole(picture) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    if load_in(folder, name).is_ok_and(|kept| kept == *picture) {
        return Ok(());
    }
    let mut bytes = Vec::with_capacity(HEAD + picture.rgba.len());
    bytes.extend(MARK);
    for side in [picture.width, picture.height] {
        // At most MOST, checked above.
        bytes.extend((side as u16).to_le_bytes());
    }
    bytes.extend(&picture.rgba);
    storage::atomic(&folder.join(file), &bytes)
}

fn load_in(folder: &Path, name: &str) -> io::Result<Picture> {
    let file = file(name).ok_or(io::ErrorKind::NotFound)?;
    let most = HEAD + (MOST * MOST * 4) as usize;
    let mut bytes = Vec::new();
    File::open(folder.join(file))?
        .take(most as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() < HEAD || bytes[..4] != MARK {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let side = |at: usize| u32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]));
    let picture = Picture {
        width: side(4),
        height: side(6),
        rgba: bytes.split_off(HEAD),
    };
    if is_whole(&picture) {
        Ok(picture)
    } else {
        Err(io::Error::from(io::ErrorKind::InvalidData))
    }
}

fn is_whole(picture: &Picture) -> bool {
    let sides = 1..=MOST;
    sides.contains(&picture.width)
        && sides.contains(&picture.height)
        && picture.rgba.len() == (picture.width * picture.height * 4) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_comes_back_as_it_was_left() {
        let folder = std::env::temp_dir().join(format!("rigsapp-pictures-{}", std::process::id()));
        let picture = Picture {
            width: 2,
            height: 1,
            rgba: vec![1, 2, 3, 4, 5, 6, 7, 8],
        };
        assert!(load_in(&folder, "G502 X").is_err());
        save_in(&folder, "G502 X", &picture).unwrap();
        assert_eq!(load_in(&folder, "g502 x").unwrap(), picture);

        let path = folder.join(file("G502 X").unwrap());
        std::fs::write(&path, b"RGP1\x02\x00\x09\x00short").unwrap();
        assert!(load_in(&folder, "G502 X").is_err(), "cut short");
        std::fs::write(&path, b"RG").unwrap();
        assert!(load_in(&folder, "G502 X").is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_name_never_leaves_the_folder() {
        assert_eq!(file("..\\..\\Souris: é").unwrap(), "device-------souris---.rgp");
        assert_eq!(file("CON").unwrap(), "device-con.rgp");
        assert_eq!(file("鼠标"), None);
        assert!(
            save_in(
                Path::new("/nowhere"),
                "",
                &Picture {
                    width: 0,
                    height: 0,
                    rgba: Vec::new()
                }
            )
            .is_ok()
        );
    }
}
