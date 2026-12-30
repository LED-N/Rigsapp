//! What a keyboard's lighting follows of the PC ([`Senses`]): the sound it plays, the colours
//! of its screen, and how long nobody has touched it. Each is read only while an effect needs
//! it, and nothing of it is kept. The user's own GIFs and videos come from here too.

#[cfg(windows)]
mod win32;

use std::sync::Arc;
use std::time::Duration;

use rigsapp_audio::SystemSound;
use rigsapp_audio::spectrum::Spectrum;
use rigsapp_core::light_show::{BANDS, Clip, Colour, MIRROR_COLUMNS, MIRROR_ROWS, Sound, clip};

use crate::light_player::{Hear, See, Senses};
use crate::log;

/// How often to look whether Windows plays elsewhere now.
const MOVED_CHECK: Duration = Duration::from_secs(2);
/// The sound has stopped once nothing came for this long.
const SILENCE: Duration = Duration::from_millis(100);

pub fn of_this_pc() -> Senses {
    Senses {
        hear: Box::new(|| {
            let sound = SystemSound::open().map_err(|error| error.to_string())?;
            log::line(format_args!("Lighting: an effect follows the sound of the PC."));
            Ok(Box::new(Listener {
                sound,
                spectrum: Spectrum::default(),
                since_check: Duration::ZERO,
                nothing_for: Duration::ZERO,
            }))
        }),
        see: Box::new(see),
        left_alone: Box::new(left_alone),
        clip: Box::new(clip_reader()),
    }
}

/// Reads the clips the interface kept. The last one stays at hand: each change of its settings
/// asks for it again.
fn clip_reader() -> impl FnMut(&str) -> Option<Arc<Clip>> + Send {
    let mut last: Option<(String, Arc<Clip>)> = None;
    move |id| {
        if let Some((_, clip)) = last.as_ref().filter(|(known, _)| known == id) {
            return Some(Arc::clone(clip));
        }
        match clip::folder().and_then(|folder| clip::load(&folder, id)) {
            Ok(clip) => {
                let clip = Arc::new(clip);
                last = Some((id.to_owned(), Arc::clone(&clip)));
                Some(clip)
            }
            Err(error) => {
                log::line(format_args!("Keyboard lighting: clip {id} was not read ({error})."));
                None
            }
        }
    }
}

struct Listener {
    sound: SystemSound,
    spectrum: Spectrum,
    since_check: Duration,
    nothing_for: Duration,
}

const _: () = assert!(BANDS == rigsapp_audio::spectrum::BANDS);

impl Hear for Listener {
    fn levels(&mut self, since: Duration) -> Result<Sound, String> {
        self.since_check += since;
        if self.since_check >= MOVED_CHECK {
            self.since_check = Duration::ZERO;
            if self.sound.moved() {
                self.sound = SystemSound::open().map_err(|error| error.to_string())?;
            }
        }
        let mut heard = 0;
        self.sound
            .read(|samples| {
                heard += samples.len();
                self.spectrum.push(samples);
            })
            .map_err(|error| error.to_string())?;
        if heard > 0 {
            self.nothing_for = Duration::ZERO;
        } else {
            // Windows gives nothing while nothing plays; one read too early is not silence.
            self.nothing_for += since;
            if self.nothing_for >= SILENCE {
                self.spectrum.push(&[0.0; 2048]);
            }
        }
        Ok(self.spectrum.levels(since))
    }
}

#[cfg(windows)]
fn see() -> Result<Box<dyn See>, String> {
    Ok(Box::new(
        win32::ScreenColours::open().map_err(|error| error.to_string())?,
    ))
}

#[cfg(windows)]
pub(crate) fn left_alone() -> Duration {
    win32::left_alone()
}

#[cfg(not(windows))]
fn see() -> Result<Box<dyn See>, String> {
    Err("only on Windows".to_owned())
}

#[cfg(not(windows))]
pub(crate) fn left_alone() -> Duration {
    Duration::ZERO
}

/// A row of the screen is first shrunk to this many points for each colour, across and down.
const POINTS: usize = 4;
const WIDTH: usize = MIRROR_COLUMNS * POINTS;

/// The part of a screen of `height` lines read for `row`: its first line, and how many. The
/// quarter in the middle of the row: its colours are near enough, and each line read costs.
fn strip(row: usize, height: i32) -> (i32, i32) {
    let (row, rows) = (row as i32, MIRROR_ROWS as i32);
    let lines = (height / rows / 4).max(1);
    let middle = (2 * row + 1) * height / (2 * rows);
    (middle - lines / 2, lines)
}

/// The colours of a picture of [`WIDTH`] by [`POINTS`] points (blue, green, red, nothing).
fn blocks(points: &[[u8; 4]]) -> [Colour; MIRROR_COLUMNS] {
    std::array::from_fn(|block| {
        let mut sums = [0u32; 3];
        for line in points.chunks_exact(WIDTH) {
            for [blue, green, red, _] in &line[block * POINTS..][..POINTS] {
                for (sum, value) in sums.iter_mut().zip([red, green, blue]) {
                    *sum += u32::from(*value);
                }
            }
        }
        Colour(sums.map(|sum| (sum / (POINTS * POINTS) as u32) as u8))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_becomes_blocks() {
        let mut points = vec![[0, 0, 0, 0]; WIDTH * POINTS];
        // The second block, half red.
        for y in 0..POINTS {
            for x in POINTS..POINTS + POINTS / 2 {
                points[y * WIDTH + x] = [0, 0, 200, 0];
            }
        }
        let colours = blocks(&points);
        assert_eq!(colours[1], Colour([100, 0, 0]));
        assert!(colours.iter().filter(|colour| **colour != Colour::BLACK).count() == 1);
    }

    #[test]
    fn each_row_reads_the_middle_of_its_part_of_the_screen() {
        assert_eq!(strip(0, 1080), (51, 33));
        assert_eq!(strip(7, 1080), (996, 33));
        for height in [480, 1080, 1440, 2160] {
            for row in 0..MIRROR_ROWS {
                let (first, lines) = strip(row, height);
                let part = height / MIRROR_ROWS as i32;
                assert!(first >= row as i32 * part && first + lines <= (row as i32 + 1) * part);
            }
        }
    }
}
