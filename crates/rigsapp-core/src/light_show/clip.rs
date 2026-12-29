//! A photo, a GIF or a short video on the keys ([`Motion::Clip`](super::Motion::Clip)). The
//! interface reads the file the user chose, whatever its kind, and keeps it here as a few large
//! points per picture: the service has nothing to decode, and the file may go.
//!
//! `%APPDATA%\Rigsapp\clips\<id>.clip`: what it is ([`About`]) as one line of JSON, then every
//! picture, 20 a second, three bytes for each point.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use super::{Colour, Point};
use crate::storage;

const MAGIC: &[u8] = b"RIGSAPP CLIP 1\n";
/// How much of a file is played, at most.
pub const LONGEST_MS: u32 = 12_000;
/// The least it lasts: a shorter one is repeated.
const SHORTEST_MS: u32 = 500;
/// Twenty pictures a second: a key is one large point, more would not be seen.
const PICTURE_MS: u32 = 50;
/// How many points across a picture is kept. About one and a half for each key.
const COLUMNS: usize = 32;
const MAX_ROWS: usize = 64;
/// Points of the file looked at for one kept, across and down: enough for a fair average.
const LOOKS: usize = 8;
/// A clip nothing uses any more is deleted after this.
const UNUSED: Duration = Duration::from_secs(7 * 24 * 3600);

/// The clip an effect plays, and how.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Film {
    /// Its file's name.
    pub id: String,
    /// The whole picture, out of shape; otherwise it fills the keyboard, its edges cut off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
    /// Colours far from grey, which a key shows better.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub vivid: bool,
}

impl Film {
    pub(super) fn check(&self) -> Result<(), String> {
        if is_id(&self.id) {
            Ok(())
        } else {
            Err(format!("\"{}\" is not the name of a clip", self.id))
        }
    }
}

/// Where a clip comes from. It stays on this PC.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    /// The name of the file, without its folder.
    pub name: String,
    /// The file itself, to take another part of it; it may be gone.
    pub source: PathBuf,
    /// How long the file lasts, and where the part kept begins.
    pub source_ms: u32,
    pub start_ms: u32,
    /// How long that part lasts, at its own speed.
    pub length_ms: u32,
    /// The size of the file's pictures: their shape.
    pub width: u32,
    pub height: u32,
}

/// One picture of a file, made small by [`shrunk`], and when it comes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub at_ms: u32,
    pub points: Vec<[u8; 3]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub about: About,
    columns: usize,
    rows: usize,
    /// Every picture, one after the other.
    points: Vec<[u8; 3]>,
    /// They are all the same: a photo.
    still: bool,
}

/// How many points, across and down, a picture of this size is kept as.
pub fn grid(width: u32, height: u32) -> (usize, usize) {
    let rows = COLUMNS as f32 * height as f32 / width.max(1) as f32;
    (COLUMNS, (rows.round() as usize).clamp(1, MAX_ROWS))
}

/// A picture of `width` by `height` points as those of its [`grid`]. `point`: the colour at a
/// place, across then down.
pub fn shrunk(width: u32, height: u32, point: impl Fn(usize, usize) -> [u8; 3]) -> Vec<[u8; 3]> {
    let (columns, rows) = grid(width, height);
    let (width, height) = (width as usize, height as usize);
    // The points looked at for the kept one at `index` of `count`.
    let looks = |index: usize, count: usize, size: usize| {
        let (from, to) = (index * size / count, ((index + 1) * size).div_ceil(count));
        (from..to.min(size)).step_by((to - from).div_ceil(LOOKS).max(1))
    };
    let mut small = Vec::with_capacity(columns * rows);
    for row in 0..rows {
        for column in 0..columns {
            let (mut sum, mut count) = ([0u32; 3], 0u32);
            for y in looks(row, rows, height) {
                for x in looks(column, columns, width) {
                    for (sum, part) in sum.iter_mut().zip(point(x, y)) {
                        *sum += u32::from(part);
                    }
                    count += 1;
                }
            }
            small.push(sum.map(|sum| (sum / count.max(1)) as u8));
        }
    }
    small
}

impl Clip {
    /// `pictures`: those of the part to keep, in order, their times since its beginning;
    /// `about.length_ms`: how long it lasts. `None`: there is none.
    pub fn new(mut about: About, pictures: &[Picture]) -> Option<Self> {
        let (columns, rows) = grid(about.width, about.height);
        if pictures.is_empty() || pictures.iter().any(|one| one.points.len() != columns * rows) {
            return None;
        }
        let once = about.length_ms.clamp(1, LONGEST_MS);
        about.length_ms = once * SHORTEST_MS.div_ceil(once);
        let count = about.length_ms.div_ceil(PICTURE_MS);
        let mut points = Vec::with_capacity(count as usize * columns * rows);
        for index in 0..count {
            let at = (index * PICTURE_MS) % once;
            // The last one that came by then; before the first, that one.
            let shown = pictures.partition_point(|picture| picture.at_ms <= at).max(1) - 1;
            points.extend_from_slice(&pictures[shown].points);
        }
        Some(Self {
            about,
            columns,
            rows,
            still: all_same(&points, columns * rows),
            points,
        })
    }

    /// One picture that stays. `point`: as for [`shrunk`].
    pub fn photo(width: u32, height: u32, point: impl Fn(usize, usize) -> [u8; 3]) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let about = About {
            width,
            height,
            ..About::default()
        };
        let points = shrunk(width, height, point);
        Self::new(about, &[Picture { at_ms: 0, points }])
    }

    /// It never changes: shown once, there is nothing more to do.
    pub fn is_still(&self) -> bool {
        self.still
    }

    /// The colour of a key at `turn` (0 to 1) of the clip. `from_middle`: its place on the
    /// keyboard; `size`: the keyboard's, both in key units.
    pub(super) fn colour(&self, film: &Film, turn: f32, from_middle: Point, size: (f32, f32)) -> Colour {
        let one = self.columns * self.rows;
        let count = self.points.len() / one;
        let picture = &self.points[((turn * count as f32) as usize).min(count - 1) * one..][..one];
        // The share of the picture the keyboard shows, across and down.
        let shape = (self.about.width as f32 / self.about.height as f32) / (size.0 / size.1);
        let (across, down) = match film.whole {
            true => (1.0, 1.0),
            false => ((1.0 / shape).min(1.0), shape.min(1.0)),
        };
        let place = |from_middle: f32, size: f32, share: f32, count: usize| {
            let at = (0.5 + from_middle / size * share) * count as f32 - 0.5;
            let at = at.clamp(0.0, (count - 1) as f32);
            (at as usize, (at as usize + 1).min(count - 1), at.fract())
        };
        let (left, right, x) = place(from_middle.x, size.0, across, self.columns);
        let (top, bottom, y) = place(from_middle.y, size.1, down, self.rows);
        let at = |row: usize, column: usize| Colour(picture[row * self.columns + column]);
        let above = at(top, left).toward(at(top, right), x);
        let colour = above.toward(at(bottom, left).toward(at(bottom, right), x), y);
        if film.vivid { vivid(colour) } else { colour }
    }

    fn bytes(&self) -> io::Result<Vec<u8>> {
        let mut bytes = MAGIC.to_vec();
        serde_json::to_writer(&mut bytes, &self.about)?;
        bytes.push(b'\n');
        bytes.extend(self.points.as_flattened());
        Ok(bytes)
    }

    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let rest = bytes.strip_prefix(MAGIC)?;
        let end = rest.iter().position(|&byte| byte == b'\n')?;
        let about: About = serde_json::from_slice(&rest[..end]).ok()?;
        let (columns, rows) = grid(about.width, about.height);
        let points = rest[end + 1..].chunks_exact(3);
        let points: Vec<[u8; 3]> = points.map(|point| [point[0], point[1], point[2]]).collect();
        let count = (about.length_ms.div_ceil(PICTURE_MS)) as usize;
        let fits = about.width > 0
            && about.height > 0
            && (1..=LONGEST_MS).contains(&about.length_ms)
            && points.len() == count * columns * rows
            && (rest.len() - end - 1) % 3 == 0;
        fits.then(|| Self {
            about,
            columns,
            rows,
            still: all_same(&points, columns * rows),
            points,
        })
    }
}

/// Every picture of `one` points is the first again.
fn all_same(points: &[[u8; 3]], one: usize) -> bool {
    points.chunks_exact(one).all(|picture| picture == &points[..one])
}

/// Further from its own grey, as light as it was.
fn vivid(Colour(parts): Colour) -> Colour {
    const MORE: f32 = 1.7;
    let [red, green, blue] = parts.map(f32::from);
    let grey = 0.299 * red + 0.587 * green + 0.114 * blue;
    Colour(parts.map(|part| (grey + (f32::from(part) - grey) * MORE).round() as u8))
}

/// Sixteen letters and digits: nothing that could lead out of the folder.
fn is_id(id: &str) -> bool {
    id.len() == 16
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn folder() -> io::Result<PathBuf> {
    Ok(storage::folder()?.join("clips"))
}

fn file(folder: &Path, id: &str) -> io::Result<PathBuf> {
    if is_id(id) {
        Ok(folder.join(format!("{id}.clip")))
    } else {
        Err(io::Error::from(io::ErrorKind::InvalidInput))
    }
}

/// Keeps it. Its id is made of what it holds: the same one chosen twice is kept once.
pub fn save(folder: &Path, clip: &Clip) -> io::Result<String> {
    let bytes = clip.bytes()?;
    // FNV-1a, 64 bits.
    let hash = bytes.iter().fold(0xCBF2_9CE4_8422_2325_u64, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
    });
    let id = format!("{hash:016x}");
    // Written again when it is there: `latest` finds the last one chosen.
    storage::atomic(&file(folder, &id)?, &bytes)?;
    Ok(id)
}

pub fn load(folder: &Path, id: &str) -> io::Result<Clip> {
    let path = file(folder, id)?;
    let largest = 64 * 1024 + (LONGEST_MS / PICTURE_MS) as usize * COLUMNS * MAX_ROWS * 3;
    if fs::metadata(&path)?.len() > largest as u64 {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Clip::from_bytes(&fs::read(path)?).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
}

/// The clips there are, and when each was chosen.
fn kept(folder: &Path) -> io::Result<Vec<(String, SystemTime)>> {
    let mut kept = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let id = name.to_str().and_then(|name| name.strip_suffix(".clip"));
        if let Some(id) = id.filter(|id| is_id(id)) {
            kept.push((id.to_owned(), entry.metadata()?.modified()?));
        }
    }
    Ok(kept)
}

/// The last clip chosen.
pub fn latest(folder: &Path) -> Option<String> {
    let kept = kept(folder).ok()?;
    kept.into_iter().max_by_key(|(_, chosen)| *chosen).map(|(id, _)| id)
}

/// Deletes the clips chosen more than a week before `now` that none of the user's `settings`
/// names (a profile, a game, a keyboard), except the last one. A setting that cannot be read
/// may name any: nothing is deleted.
pub fn tidy(folder: &Path, settings: &Path, now: SystemTime) -> io::Result<usize> {
    let last = latest(folder);
    let mut unused: Vec<String> = kept(folder)?
        .into_iter()
        .filter(|(_, chosen)| now.duration_since(*chosen).is_ok_and(|age| age > UNUSED))
        .map(|(id, _)| id)
        .filter(|id| Some(id) != last.as_ref())
        .collect();
    if !unused.is_empty() {
        forget_named(settings, folder, &mut unused)?;
    }
    for id in &unused {
        fs::remove_file(file(folder, id)?)?;
    }
    Ok(unused.len())
}

/// Takes off `ids` those a file of `settings` names.
fn forget_named(settings: &Path, clips: &Path, ids: &mut Vec<String>) -> io::Result<()> {
    for entry in fs::read_dir(settings)? {
        let path = entry?.path();
        if path.is_dir() {
            if path != clips {
                forget_named(&path, clips, ids)?;
            }
        } else if path
            .extension()
            .is_some_and(|kind| kind == "toml" || kind == "json" || kind == "bak")
        {
            let text = fs::read(&path)?;
            ids.retain(|id| !text.windows(id.len()).any(|part| part == id.as_bytes()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];

    fn about(width: u32, height: u32, length_ms: u32) -> About {
        About {
            name: "waves.gif".to_owned(),
            width,
            height,
            length_ms,
            source_ms: length_ms,
            ..About::default()
        }
    }

    fn film() -> Film {
        Film {
            id: "0123456789abcdef".to_owned(),
            whole: false,
            vivid: false,
        }
    }

    fn at(x: f32, y: f32) -> Point {
        Point { x, y }
    }

    /// Left half red, right half blue.
    fn halves(width: u32, height: u32) -> Vec<[u8; 3]> {
        shrunk(width, height, |x, _| if x < width as usize / 2 { RED } else { BLUE })
    }

    #[test]
    fn a_picture_is_made_of_large_points() {
        assert_eq!(grid(1920, 1080), (32, 18));
        assert_eq!(grid(1080, 1920), (32, 57));
        assert_eq!(grid(10, 4000), (32, 64));
        assert_eq!(grid(4000, 10), (32, 1));
        for (width, height) in [(1920, 1080), (640, 480), (20, 10), (1, 1), (33, 7)] {
            let grey = shrunk(width, height, |x, y| {
                assert!(x < width as usize && y < height as usize);
                [90; 3]
            });
            let (columns, rows) = grid(width, height);
            assert_eq!(grey, vec![[90; 3]; columns * rows]);
        }
        let halves = halves(1920, 1080);
        assert_eq!((halves[15], halves[16]), (RED, BLUE));
    }

    #[test]
    fn it_plays_at_its_own_pace() {
        let picture = |at_ms, colour| Picture {
            at_ms,
            points: vec![colour; 32 * 32],
        };
        let pictures = [picture(0, RED), picture(300, BLUE)];
        let clip = Clip::new(about(8, 8, 400), &pictures).unwrap();
        // Too short: twice.
        assert_eq!(clip.about.length_ms, 800);
        let colour = |ms: f32| clip.colour(&film(), ms / 800.0, at(0.0, 0.0), (18.0, 6.0)).0;
        for (ms, right) in [(0.0, RED), (290.0, RED), (310.0, BLUE), (410.0, RED), (790.0, BLUE)] {
            assert_eq!(colour(ms), right, "{ms}");
        }
        assert_eq!(Clip::new(about(8, 8, 400), &[]), None);
        assert_eq!(Clip::new(about(16, 9, 400), &pictures), None);
    }

    #[test]
    fn a_photo_stays_as_it_is() {
        let photo = Clip::photo(640, 480, |x, _| if x < 320 { RED } else { BLUE }).unwrap();
        assert!(photo.is_still());
        assert!(Clip::from_bytes(&photo.bytes().unwrap()).unwrap().is_still());
        for turn in [0.0, 0.5, 0.99] {
            assert_eq!(photo.colour(&film(), turn, at(-8.0, 0.0), (18.0, 6.0)).0, RED);
        }
        assert_eq!(Clip::photo(0, 480, |_, _| RED), None);
        let picture = |at_ms, colour| Picture {
            at_ms,
            points: vec![colour; 32 * 32],
        };
        let moving = Clip::new(about(8, 8, 1000), &[picture(0, RED), picture(900, BLUE)]).unwrap();
        assert!(!moving.is_still());
    }

    #[test]
    fn it_fills_the_keyboard_or_shows_whole() {
        // A square: a red band at the top and the bottom, a quarter each.
        let points = shrunk(64, 64, |_, y| if (16..48).contains(&y) { BLUE } else { RED });
        let square = Clip::new(about(64, 64, 1000), &[Picture { at_ms: 0, points }]).unwrap();
        let size = (18.0, 6.0);
        let top = at(0.0, -2.5);
        assert_eq!(square.colour(&film(), 0.0, top, size).0, BLUE);
        let whole = Film { whole: true, ..film() };
        assert_eq!(square.colour(&whole, 0.0, top, size).0, RED);

        // Wider than the keyboard: its sides are cut off, not its middle.
        let points = halves(1000, 100);
        let wide = Clip::new(about(1000, 100, 1000), &[Picture { at_ms: 0, points }]).unwrap();
        for one in [&film(), &whole] {
            assert_eq!(wide.colour(one, 0.0, at(-8.5, 0.0), size).0, RED);
            assert_eq!(wide.colour(one, 0.99, at(8.5, 2.5), size).0, BLUE);
        }
    }

    #[test]
    fn vivid_colours_leave_grey_alone() {
        assert_eq!(vivid(Colour([80; 3])), Colour([80; 3]));
        let Colour([red, green, blue]) = vivid(Colour([150, 100, 100]));
        assert!(red > 170 && green < 95 && blue < 95, "{red} {green} {blue}");
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!("rigsapp-clips-{}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(path.join("clips")).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn plain(name: &str) -> Clip {
        let points = vec![RED; 32 * 32];
        let mut about = about(8, 8, 1000);
        about.name = name.to_owned();
        Clip::new(about, &[Picture { at_ms: 0, points }]).unwrap()
    }

    #[test]
    fn it_is_kept_and_read_again() {
        let folder = Folder::new("kept");
        let clips = folder.0.join("clips");
        let clip = plain("a \"b\"\n.gif");
        let id = save(&clips, &clip).unwrap();
        assert_eq!(save(&clips, &clip).unwrap(), id);
        assert_eq!(load(&clips, &id).unwrap(), clip);
        assert!(load(&clips, "../../secret").is_err());

        let bytes = clip.bytes().unwrap();
        for length in (0..bytes.len()).step_by(97) {
            assert_eq!(Clip::from_bytes(&bytes[..length]), None, "{length}");
        }
    }

    #[test]
    fn only_clips_nothing_names_are_deleted() {
        let folder = Folder::new("tidy");
        let clips = folder.0.join("clips");
        let used = save(&clips, &plain("used")).unwrap();
        let unused = save(&clips, &plain("unused")).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let last = save(&clips, &plain("last")).unwrap();
        fs::create_dir(folder.0.join("profiles")).unwrap();
        fs::write(folder.0.join("profiles").join("game.toml"), format!("id = \"{used}\"")).unwrap();

        assert_eq!(latest(&clips).as_ref(), Some(&last));
        assert_eq!(tidy(&clips, &folder.0, SystemTime::now()).unwrap(), 0);
        let later = SystemTime::now() + UNUSED + Duration::from_secs(60);
        assert_eq!(tidy(&clips, &folder.0, later).unwrap(), 1);
        assert!(load(&clips, &unused).is_err());
        assert!(load(&clips, &used).is_ok() && load(&clips, &last).is_ok());
    }
}
