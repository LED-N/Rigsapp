//! What the window asks of the camera module, through a few files in a folder that every program
//! can read: Windows runs the module in a service, which does not see the user's own folders.
//!
//! `effect.txt` says the effect, `adjust.txt` the zoom, mirror and colours, `picture.nv12` holds the picture to put behind, ready to use
//! (the module never decodes an image format). The module reads them again only when they
//! change, and takes nothing it does not recognise: anyone on the PC may write there.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::{Adjust, Picture};

const EFFECT: &str = "effect.txt";
/// There while the module films without the effect: the PC is too busy for it.
const BUSY: &str = "busy.txt";
const ADJUST: &str = "adjust.txt";
const PICTURE: &str = "picture.nv12";
const MAGIC: &[u8; 4] = b"RGPB";
/// Larger pictures are made smaller before being kept.
pub const PICTURE_WIDTH: usize = 1920;
pub const PICTURE_HEIGHT: usize = 1080;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Effect {
    #[default]
    Off,
    /// How strong, from 1 to 100.
    Blur(u8),
    Picture,
}

impl Effect {
    fn text(self) -> String {
        match self {
            Self::Off => "off\n".to_owned(),
            Self::Blur(strength) => format!("blur {strength}\n"),
            Self::Picture => "picture\n".to_owned(),
        }
    }

    fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        let effect = match (words.next()?, words.next()) {
            ("off", None) => Self::Off,
            ("picture", None) => Self::Picture,
            ("blur", Some(strength)) => Self::Blur(strength.parse().ok().filter(|s| (1..=100).contains(s))?),
            _ => return None,
        };
        words.next().is_none().then_some(effect)
    }
}

/// `%ProgramData%\Rigsapp\Camera`: any user may make a folder there, and a service reads it.
pub fn folder() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("ProgramData")?)
            .join("Rigsapp")
            .join("Camera"),
    )
}

/// The effect asked for; off when there is none, or when it makes no sense.
pub fn effect(folder: &Path) -> Effect {
    read(&folder.join(EFFECT), 64)
        .ok()
        .and_then(|bytes| Effect::parse(std::str::from_utf8(&bytes).ok()?))
        .unwrap_or_default()
}

pub fn set_effect(folder: &Path, effect: Effect) -> io::Result<()> {
    write(folder, EFFECT, effect.text().as_bytes())
}

/// The same in the file already there, which keeps its owner: for the setup, whose
/// administrator's file could not be replaced by the user afterwards. Fails without one.
pub fn try_effect(folder: &Path, effect: Effect) -> io::Result<()> {
    let mut file = File::options().write(true).truncate(true).open(folder.join(EFFECT))?;
    file.write_all(effect.text().as_bytes())
}

/// The module says that it films without the effect, the PC being too busy, or with it again.
pub fn set_busy(folder: &Path, busy: bool) {
    let file = folder.join(BUSY);
    // Nothing else to do when it cannot be said: the module's journal has it too.
    let _ = if busy {
        fs::write(file, "")
    } else {
        fs::remove_file(file)
    };
}

/// Whether programs film without the effect asked for, the PC being too busy.
pub fn is_busy(folder: &Path) -> bool {
    folder.join(BUSY).is_file() && !(effect(folder) == Effect::Off && adjust(folder).is_neutral())
}

/// What was adjusted; nothing when there is no such file.
pub fn adjust(folder: &Path) -> Adjust {
    read(&folder.join(ADJUST), 1024)
        .ok()
        .and_then(|bytes| Some(Adjust::parse(std::str::from_utf8(&bytes).ok()?)))
        .unwrap_or_default()
}

pub fn set_adjust(folder: &Path, adjust: &Adjust) -> io::Result<()> {
    write(folder, ADJUST, adjust.text().as_bytes())
}

pub fn picture(folder: &Path) -> Option<Picture> {
    let bytes = read(&folder.join(PICTURE), 8 + PICTURE_WIDTH * PICTURE_HEIGHT * 3 / 2).ok()?;
    let (head, pixels) = bytes.split_at_checked(8)?;
    let number = |at: usize| usize::from(u16::from_le_bytes([head[at], head[at + 1]]));
    let (width, height) = (number(4), number(6));
    let sizes = (2..=PICTURE_WIDTH).contains(&width) && (2..=PICTURE_HEIGHT).contains(&height);
    let even = width.is_multiple_of(2) && height.is_multiple_of(2);
    if &head[..4] != MAGIC || !sizes || !even || pixels.len() != width * height * 3 / 2 {
        return None;
    }
    let (luma, chroma) = pixels.split_at(width * height);
    Some(Picture {
        width,
        height,
        luma: luma.to_vec(),
        chroma: chroma.to_vec(),
    })
}

pub fn set_picture(folder: &Path, picture: &Picture) -> io::Result<()> {
    if picture.width > PICTURE_WIDTH || picture.height > PICTURE_HEIGHT {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "picture too large"));
    }
    let mut bytes = MAGIC.to_vec();
    bytes.extend((picture.width as u16).to_le_bytes());
    bytes.extend((picture.height as u16).to_le_bytes());
    bytes.extend(&picture.luma);
    bytes.extend(&picture.chroma);
    write(folder, PICTURE, &bytes)
}

fn read(path: &Path, most: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?.take(most as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > most {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "too large"));
    }
    Ok(bytes)
}

/// Whole or not at all: the module may be reading.
fn write(folder: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let temporary = folder.join(format!("{name}.{}.tmp", std::process::id()));
    File::create(&temporary)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            // On the disk before it takes the old one's place: a power cut leaves one or the other.
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temporary, folder.join(name)))
        .inspect_err(|_| {
            let _ = fs::remove_file(&temporary);
        })
}

/// The settings as they are now, read again only when their files change.
#[derive(Default)]
pub struct Watched {
    folder: Option<PathBuf>,
    effect_date: Option<SystemTime>,
    adjust_date: Option<SystemTime>,
    picture_date: Option<SystemTime>,
    effect: Effect,
    adjust: Adjust,
    picture: Option<Picture>,
    number: u64,
}

impl Watched {
    pub fn new(folder: Option<PathBuf>) -> Self {
        Self {
            folder,
            ..Self::default()
        }
    }

    /// Looks at the dates of the files: cheap, for about once a second.
    pub fn refresh(&mut self) {
        let Some(folder) = &self.folder else { return };
        let date = |name: &str| fs::metadata(folder.join(name)).and_then(|file| file.modified()).ok();
        let changed = date(EFFECT);
        if changed != self.effect_date {
            self.effect_date = changed;
            self.effect = effect(folder);
        }
        let changed = date(ADJUST);
        if changed != self.adjust_date {
            self.adjust_date = changed;
            self.adjust = adjust(folder);
        }
        // Megabytes: kept only while they are used.
        if self.effect != Effect::Picture {
            self.picture = None;
            self.picture_date = None;
            return;
        }
        let changed = date(PICTURE);
        if changed != self.picture_date {
            self.picture_date = changed;
            self.picture = picture(folder);
            self.number += 1;
        }
    }

    pub fn effect(&self) -> Effect {
        self.effect
    }

    pub fn adjust(&self) -> Adjust {
        self.adjust
    }

    /// With a number that changes with it, for [`Backdrop::apply`](crate::Backdrop::apply).
    pub fn picture(&self) -> Option<(u64, &Picture)> {
        self.picture.as_ref().map(|picture| (self.number, picture))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!("rigsapp-backdrop-{}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn adjustments_are_followed() {
        let folder = Folder::new("adjust");
        assert!(adjust(&folder.0).is_neutral());
        let mut watched = Watched::new(Some(folder.0.clone()));
        let mut asked = Adjust::default();
        asked.set(crate::Adjustment::Mirror, 1);
        set_adjust(&folder.0, &asked).unwrap();
        watched.refresh();
        assert_eq!((watched.adjust(), watched.effect()), (asked, Effect::Off));
        fs::remove_file(folder.0.join(ADJUST)).unwrap();
        watched.refresh();
        assert!(watched.adjust().is_neutral());
    }

    #[test]
    fn a_busy_pc_matters_only_with_an_effect() {
        let folder = Folder::new("busy");
        set_effect(&folder.0, Effect::Blur(50)).unwrap();
        assert!(!is_busy(&folder.0));
        set_busy(&folder.0, true);
        assert!(is_busy(&folder.0));
        set_effect(&folder.0, Effect::Off).unwrap();
        assert!(!is_busy(&folder.0));
        set_effect(&folder.0, Effect::Picture).unwrap();
        set_busy(&folder.0, false);
        assert!(!is_busy(&folder.0));
    }

    #[test]
    fn effects_are_kept_and_nonsense_is_off() {
        let folder = Folder::new("effect");
        assert_eq!(effect(&folder.0), Effect::Off);
        assert!(try_effect(&folder.0, Effect::Picture).is_err());
        set_effect(&folder.0, Effect::Blur(100)).unwrap();
        try_effect(&folder.0, Effect::Picture).unwrap();
        assert_eq!(effect(&folder.0), Effect::Picture);
        for wanted in [Effect::Blur(1), Effect::Blur(100), Effect::Picture, Effect::Off] {
            set_effect(&folder.0, wanted).unwrap();
            assert_eq!(effect(&folder.0), wanted);
        }
        for text in [
            "", "blur", "blur 0", "blur 101", "blur -1", "blur 5 5", "off now", "Blur 5", "\u{0}",
        ] {
            assert_eq!(Effect::parse(text), None, "{text:?}");
        }
        fs::write(folder.0.join(EFFECT), "picture ".repeat(100)).unwrap();
        assert_eq!(effect(&folder.0), Effect::Off);
    }

    #[test]
    fn a_picture_comes_back_and_a_damaged_one_does_not() {
        let folder = Folder::new("picture");
        let kept = Picture::from_rgba(6, 4, &(0..96).collect::<Vec<u8>>()).unwrap();
        assert_eq!(picture(&folder.0), None);
        set_picture(&folder.0, &kept).unwrap();
        assert_eq!(picture(&folder.0), Some(kept));
        let file = folder.0.join(PICTURE);
        let good = fs::read(&file).unwrap();
        for at in 0..8 {
            let mut bytes = good.clone();
            bytes[at] ^= 0xFF;
            fs::write(&file, bytes).unwrap();
            assert_eq!(picture(&folder.0), None);
        }
        fs::write(&file, &good[..good.len() - 1]).unwrap();
        assert_eq!(picture(&folder.0), None);
    }

    #[test]
    fn changes_are_seen_and_the_picture_dropped_when_unused() {
        let folder = Folder::new("watched");
        let mut watched = Watched::new(Some(folder.0.clone()));
        watched.refresh();
        assert_eq!(watched.effect(), Effect::Off);
        set_picture(&folder.0, &Picture::from_rgba(2, 2, &[9; 16]).unwrap()).unwrap();
        set_effect(&folder.0, Effect::Picture).unwrap();
        watched.refresh();
        assert_eq!(watched.effect(), Effect::Picture);
        assert_eq!(watched.picture().unwrap().0, 1);
        // The dates of two files written in a row may be the same.
        std::thread::sleep(std::time::Duration::from_millis(20));
        set_effect(&folder.0, Effect::Blur(30)).unwrap();
        watched.refresh();
        assert_eq!((watched.effect(), watched.picture()), (Effect::Blur(30), None));
    }
}
