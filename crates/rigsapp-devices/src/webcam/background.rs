//! What is behind the person: a blur or a picture, as the user chose it. The choice is kept
//! here (`%APPDATA%\Rigsapp\webcam-background`) and handed to the camera module, which Windows
//! loads into the webcam's own pipeline (`rigsapp_backdrop::settings`): Discord, OBS or a
//! browser then film the usual webcam, with the effect.
//!
//! Until the user has that module installed ([`Module`]), the preview shows the effect by itself
//! ([`Treatment`]) and other programs film without it.

use std::io;
use std::path::{Path, PathBuf};

pub use rigsapp_backdrop::module::{REFUSED, UNCHANGED};
use rigsapp_backdrop::settings::{self, Effect, Watched};
use rigsapp_backdrop::{Adjust, Frame as Planes, Picture};
use rigsapp_core::storage;
use serde::{Deserialize, Serialize};

use super::Camera;
use super::frame::Frame;

const FILE: &str = "choice.json";
const MAX_FILE: u64 = 4096;

/// A wall to put behind, drawn here: soft light on a plain colour, as in a studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wall {
    Charcoal,
    Grey,
    Blue,
    Sand,
    /// For OBS and the like, which replace that green themselves.
    Green,
}

impl Wall {
    pub const ALL: [Self; 5] = [Self::Charcoal, Self::Grey, Self::Blue, Self::Sand, Self::Green];

    pub fn id(self) -> &'static str {
        match self {
            Self::Charcoal => "charcoal",
            Self::Grey => "grey",
            Self::Blue => "blue",
            Self::Sand => "sand",
            Self::Green => "green",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|wall| wall.id() == id)
    }

    /// Red, green, blue and opaque, line by line.
    pub fn draw(self, width: usize, height: usize) -> Vec<u8> {
        let (lit, dark) = match self {
            Self::Charcoal => ([74.0, 76.0, 80.0], [24.0, 25.0, 28.0]),
            Self::Grey => ([214.0, 214.0, 212.0], [146.0, 147.0, 149.0]),
            Self::Blue => ([92.0, 116.0, 138.0], [34.0, 47.0, 62.0]),
            Self::Sand => ([216.0, 198.0, 174.0], [142.0, 120.0, 96.0]),
            Self::Green => ([0.0, 177.0, 64.0], [0.0, 177.0, 64.0]),
        };
        let mut rgba = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                // One lamp, above and to the left, fading towards the corners.
                let (across, down) = (x as f32 / width as f32 - 0.38, y as f32 / height as f32 - 0.34);
                let light = (-(across * across * 3.2 + down * down * 2.4)).exp();
                // Grain, under one step: without it, such slow shades show as bands.
                let grain = ((x * 7919 + y * 104_729 + x * y) % 17) as f32 / 17.0;
                for channel in 0..3 {
                    let value = dark[channel] + (lit[channel] - dark[channel]) * light;
                    rgba.push((value + if lit == dark { 0.0 } else { grain }) as u8);
                }
                rgba.push(255);
            }
        }
        rgba
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    #[default]
    Off,
    Blur,
    Wall,
    /// The user's own picture.
    Own,
}

/// What the user chose, with what they had chosen of the other kinds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Choice {
    pub kind: Kind,
    /// How much blur, from 1 to 100.
    pub strength: u8,
    /// `Wall::id`.
    pub wall: String,
    /// The file name of the user's own picture, which is kept with the choice; none yet if empty.
    pub own: String,
}

impl Default for Choice {
    fn default() -> Self {
        Self {
            kind: Kind::Off,
            strength: 60,
            wall: Wall::Charcoal.id().to_owned(),
            own: String::new(),
        }
    }
}

/// Whether other programs film without the effect now, the PC being too busy for it.
pub fn is_left_out() -> bool {
    settings::folder().is_some_and(|folder| settings::is_busy(&folder))
}

/// Where the camera module says so.
pub fn module_folder() -> Option<PathBuf> {
    settings::folder()
}

/// The two folders: where the choice is kept, and where the camera module looks.
#[derive(Debug, Clone)]
pub struct Store {
    own: PathBuf,
    module: PathBuf,
}

impl Store {
    pub fn new() -> io::Result<Self> {
        let missing = |name: &str| io::Error::other(format!("%{name}% is not set"));
        let roaming = rigsapp_core::user_folders::var("APPDATA").ok_or_else(|| missing("APPDATA"))?;
        Ok(Self {
            own: PathBuf::from(roaming).join("Rigsapp").join("webcam-background"),
            module: settings::folder().ok_or_else(|| missing("ProgramData"))?,
        })
    }

    /// The default (no effect) when nothing was kept, or when it cannot be read.
    pub fn choice(&self) -> Choice {
        let mut choice: Choice = storage::load_mended(&self.own.join(FILE), MAX_FILE);
        choice.strength = choice.strength.clamp(1, 100);
        choice
    }

    /// Keeps the choice and hands it to the module: a program that films follows within a second.
    pub fn choose(&self, choice: &Choice) -> io::Result<()> {
        let effect = match choice.kind {
            Kind::Off => Effect::Off,
            Kind::Blur => Effect::Blur(choice.strength.clamp(1, 100)),
            Kind::Wall => {
                let wall = Wall::from_id(&choice.wall).ok_or_else(|| io::Error::other("unknown background"))?;
                let (width, height) = (1280, 720);
                let picture = Picture::from_rgba(width, height, &wall.draw(width, height)).expect("sizes above");
                settings::set_picture(&self.module, &picture)?;
                Effect::Picture
            }
            Kind::Own => {
                let picture = self
                    .own_picture()
                    .ok_or_else(|| io::Error::other("no picture was chosen"))?;
                settings::set_picture(&self.module, &picture)?;
                Effect::Picture
            }
        };
        // The picture first: the module never puts the one before behind.
        settings::set_effect(&self.module, effect)?;
        std::fs::create_dir_all(&self.own)?;
        storage::save(&self.own.join(FILE), choice)
    }

    /// What Rigsapp adjusts in the pictures.
    pub fn adjust(&self) -> Adjust {
        settings::adjust(&self.own)
    }

    /// Keeps it and hands it to the module, like [`choose`](Self::choose).
    pub fn set_adjust(&self, adjust: &Adjust) -> io::Result<()> {
        settings::set_adjust(&self.module, adjust)?;
        settings::set_adjust(&self.own, adjust)
    }

    /// Keeps a copy of the user's picture, made smaller when it is larger than a webcam films.
    pub fn keep_own(&self, width: usize, height: usize, rgba: &[u8]) -> io::Result<()> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "not a picture");
        let (width, height, smaller) = shrink(width, height, rgba).ok_or_else(invalid)?;
        let picture = Picture::from_rgba(width, height, &smaller).ok_or_else(invalid)?;
        settings::set_picture(&self.own, &picture)
    }

    pub fn own_picture(&self) -> Option<Picture> {
        settings::picture(&self.own)
    }

    /// The effect as the module does it, for the preview.
    pub fn treatment(&self) -> Treatment {
        Treatment {
            watched: Watched::new(Some(self.module.clone())),
            treatment: rigsapp_backdrop::Treatment::default(),
            pictures: 0,
            planes: (Vec::new(), Vec::new()),
        }
    }
}

/// At most what a webcam films, by averaging whole blocks of points. Seen through, a picture is
/// put on black.
fn shrink(width: usize, height: usize, rgba: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    if width < 2 || height < 2 || rgba.len() != width.checked_mul(height)?.checked_mul(4)? {
        return None;
    }
    let scale = (settings::PICTURE_WIDTH as f64 / width as f64)
        .min(settings::PICTURE_HEIGHT as f64 / height as f64)
        .min(1.0);
    let small = |size: usize| ((size as f64 * scale) as usize).max(2);
    let (columns, lines) = (small(width), small(height));
    let mut out = Vec::with_capacity(columns * lines * 4);
    for y in 0..lines {
        let (top, bottom) = (
            y * height / lines,
            ((y + 1) * height / lines).max(y * height / lines + 1),
        );
        for x in 0..columns {
            let (left, right) = (
                x * width / columns,
                ((x + 1) * width / columns).max(x * width / columns + 1),
            );
            let mut sum = [0u32; 3];
            for line in top..bottom {
                for point in rgba[(line * width + left) * 4..(line * width + right) * 4].chunks_exact(4) {
                    for (sum, value) in sum.iter_mut().zip(point) {
                        *sum += u32::from(*value) * u32::from(point[3]);
                    }
                }
            }
            let whole = ((bottom - top) * (right - left)) as u32 * 255;
            out.extend(sum.map(|sum| (sum / whole) as u8));
            out.push(255);
        }
    }
    Some((columns, lines, out))
}

/// A small copy to show, red, green, blue and opaque: its width, height and points.
pub fn thumbnail(picture: &Picture, width: usize) -> (usize, usize, Vec<u8>) {
    let width = width.clamp(1, picture.width);
    let height = (picture.height * width / picture.width).max(1);
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let line = y * picture.height / height;
        for x in 0..width {
            let column = x * picture.width / width;
            let chroma = line / 2 * picture.width + column / 2 * 2;
            rgba.extend(to_rgb(
                picture.luma[line * picture.width + column],
                picture.chroma[chroma],
                picture.chroma[chroma + 1],
            ));
            rgba.push(255);
        }
    }
    (width, height, rgba)
}

/// The usual colours of a webcam's pictures (BT.601, 16 to 235), the inverse of
/// `Picture::from_rgba`.
fn to_rgb(luma: u8, u: u8, v: u8) -> [u8; 3] {
    let (y, u, v) = (
        (f32::from(luma) - 16.0) * 1.164,
        f32::from(u) - 128.0,
        f32::from(v) - 128.0,
    );
    [y + 1.596 * v, y - 0.392 * u - 0.813 * v, y + 2.017 * u].map(|value| value.round().clamp(0.0, 255.0) as u8)
}

/// Puts the effect on the preview's pictures, while the module is not there to do it.
pub struct Treatment {
    watched: Watched,
    treatment: rigsapp_backdrop::Treatment,
    pictures: u32,
    planes: (Vec<u8>, Vec<u8>),
}

impl Treatment {
    pub fn apply(&mut self, frame: &mut Frame) {
        if self.pictures % 4 == 0 {
            self.watched.refresh();
        }
        self.pictures = self.pictures.wrapping_add(1);
        if self.watched.effect() == Effect::Off && self.watched.adjust().is_neutral() {
            self.treatment = rigsapp_backdrop::Treatment::default();
            return;
        }
        let (width, height) = (frame.width as usize, frame.height as usize);
        // The preview is mirrored; other programs are not, and a background is put as they get it.
        flip(width, &mut frame.rgba);
        if let Some(picture) = Picture::from_rgba(width, height, &frame.rgba) {
            self.planes = (picture.luma, picture.chroma);
            let mut planes = Planes {
                width: picture.width,
                height: picture.height,
                stride: picture.width,
                luma: &mut self.planes.0,
                chroma: &mut self.planes.1,
            };
            if self.treatment.apply(&mut planes, &self.watched) {
                let stride = picture.width;
                for (y, line) in frame.rgba.chunks_exact_mut(width * 4).enumerate() {
                    let y = y.min(picture.height - 1);
                    for (x, point) in line.chunks_exact_mut(4).enumerate() {
                        let x = x.min(stride - 1);
                        let chroma = y / 2 * stride + x / 2 * 2;
                        let rgb = to_rgb(
                            self.planes.0[y * stride + x],
                            self.planes.1[chroma],
                            self.planes.1[chroma + 1],
                        );
                        point[..3].copy_from_slice(&rgb);
                    }
                }
            }
        }
        flip(width, &mut frame.rgba);
    }
}

fn flip(width: usize, rgba: &mut [u8]) {
    for line in rgba.chunks_exact_mut(width * 4) {
        for x in 0..width / 2 {
            let (left, right) = (x * 4, (width - 1 - x) * 4);
            for byte in 0..4 {
                line.swap(left + byte, right + byte);
            }
        }
    }
}

/// Whether other programs film with the effect too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Module {
    /// Windows does not load the module for this webcam (never asked, or another USB port).
    Absent,
    Present,
    /// An older one, which works: a newer one comes with this version of Rigsapp.
    Outdated,
}

#[cfg(windows)]
pub fn module(camera: &Camera) -> io::Result<Module> {
    use rigsapp_backdrop::module::{VERSION, class_text};
    use rigsapp_hid::camera_module;

    let class = class_text();
    if !camera_module::attached(&camera.path, &class)? {
        return Ok(Module::Absent);
    }
    let folder = camera_module::installed(&class).and_then(|path| path.parent().map(Path::to_path_buf));
    let current = folder.is_some_and(|folder| folder.ends_with(VERSION.to_string()));
    Ok(if current { Module::Present } else { Module::Outdated })
}

#[cfg(not(windows))]
pub fn module(_: &Camera) -> io::Result<Module> {
    let _: Option<&Path> = None;
    Ok(Module::Absent)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folders(Store);

    impl Folders {
        fn new(tag: &str) -> Self {
            let root = std::env::temp_dir().join(format!("rigsapp-background-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            Self(Store {
                own: root.join("own"),
                module: root.join("module"),
            })
        }
    }

    impl Drop for Folders {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.own.parent().unwrap());
        }
    }

    #[test]
    fn a_choice_is_kept_and_handed_to_the_module() {
        let folders = Folders::new("choice");
        let store = &folders.0;
        assert_eq!(store.choice(), Choice::default());
        let mut choice = Choice {
            kind: Kind::Blur,
            strength: 35,
            ..Choice::default()
        };
        store.choose(&choice).unwrap();
        assert_eq!(settings::effect(&store.module), Effect::Blur(35));
        assert_eq!(store.choice(), choice);

        choice.kind = Kind::Wall;
        choice.wall = "sand".to_owned();
        store.choose(&choice).unwrap();
        assert_eq!(settings::effect(&store.module), Effect::Picture);
        assert_eq!(settings::picture(&store.module).unwrap().width, 1280);

        // Without a picture of one's own, nothing changes.
        choice.kind = Kind::Own;
        assert!(store.choose(&choice).is_err());
        assert_eq!(store.choice().kind, Kind::Wall);
        store.keep_own(4, 4, &[200; 64]).unwrap();
        store.choose(&choice).unwrap();
        assert_eq!(settings::picture(&store.module), store.own_picture());
    }

    #[test]
    fn large_pictures_become_smaller_and_keep_their_shape() {
        let (width, height, rgba) = shrink(4000, 1000, &[100, 150, 200, 255].repeat(4_000_000)).unwrap();
        assert_eq!((width, height), (1920, 480));
        assert!(rgba.chunks(4).all(|point| point == [100, 150, 200, 255]));
        let clear = shrink(2, 2, &[255, 255, 255, 0].repeat(4)).unwrap();
        assert_eq!(clear.2, [0, 0, 0, 255].repeat(4));
        assert!(shrink(2, 2, &[0; 15]).is_none());
        assert!(shrink(1, 9, &[0; 36]).is_none());
    }

    #[test]
    fn colours_come_back() {
        for colour in [[255, 255, 255], [0, 0, 0], [200, 60, 40], [30, 90, 180], [0, 177, 64]] {
            let rgba = [colour[0], colour[1], colour[2], 255].repeat(16);
            let (_, _, back) = thumbnail(&Picture::from_rgba(4, 4, &rgba).unwrap(), 4);
            for (one, other) in back.iter().zip(&rgba) {
                assert!(one.abs_diff(*other) <= 3, "{colour:?} {:?}", &back[..3]);
            }
        }
    }

    #[test]
    fn the_preview_gets_the_background_mirrored() {
        let folders = Folders::new("preview");
        let store = &folders.0;
        // Red on the left, blue on the right.
        let halves: Vec<u8> = (0..64 * 36)
            .flat_map(|at| {
                if at % 64 < 32 {
                    [220, 20, 20, 255]
                } else {
                    [20, 20, 220, 255]
                }
            })
            .collect();
        store.keep_own(64, 36, &halves).unwrap();
        store
            .choose(&Choice {
                kind: Kind::Own,
                ..Choice::default()
            })
            .unwrap();
        let mut frame = Frame {
            width: 160,
            height: 90,
            rgba: vec![128; 160 * 90 * 4],
        };
        store.treatment().apply(&mut frame);
        // Nobody on a plain grey picture: the background is everywhere.
        let at = |x: usize| &frame.rgba[(5 * 160 + x) * 4..][..3];
        assert!(at(10)[2] > 180 && at(150)[0] > 180, "{:?} {:?}", at(10), at(150));

        let mut adjust = Adjust::default();
        adjust.set(rigsapp_backdrop::Adjustment::Mirror, 1);
        store.choose(&Choice::default()).unwrap();
        store.set_adjust(&adjust).unwrap();
        assert_eq!(store.adjust(), adjust);
        let mut mirrored = frame.clone();
        store.treatment().apply(&mut mirrored);
        let at = |x: usize| &mirrored.rgba[(5 * 160 + x) * 4..][..3];
        assert!(at(10)[0] > 180 && at(150)[2] > 180, "{:?} {:?}", at(10), at(150));

        store.set_adjust(&Adjust::default()).unwrap();
        let mut same = frame.clone();
        store.treatment().apply(&mut same);
        assert_eq!(same, frame);
    }

    #[test]
    fn walls_are_told_apart_by_their_names() {
        for wall in Wall::ALL {
            assert_eq!(Wall::from_id(wall.id()), Some(wall));
            assert_eq!(wall.draw(8, 6).len(), 8 * 6 * 4);
        }
        assert_eq!(&Wall::Green.draw(2, 2)[..4], [0, 177, 64, 255]);
    }
}
