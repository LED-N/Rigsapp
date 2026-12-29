//! The wallpaper of the user's main screen, as Windows shows it, in a small copy: for the
//! window's background when the user wants it. Read only when someone looks at it, and made again
//! only when Windows shows something else. The copy stays in memory: it is never written, logged nor sent.
//! Also reads a picture the user chose for the window alone, with the same decoders.

#[cfg(windows)]
mod win32;

/// No picture is made larger than this, whatever the shape of the wallpaper.
const MOST_PIXELS: u64 = 16_000_000;

/// Red, green and blue for each pixel, from the top left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// How Windows lays the picture on the screen ("Choose a fit", in its settings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fit {
    Centre,
    Tile,
    Stretch,
    Whole,
    Fill,
    /// One picture over all the screens.
    Span,
}

/// Left, top, width and height.
type Area = [f64; 4];

/// Where the picture goes in the copy, in its pixels: it may be larger, never where it repeats.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Placed {
    x: i64,
    y: i64,
    width: u32,
    height: u32,
    repeats: bool,
}

/// `screen`: the main one; `desktop`: all of them together. Both in the same pixels.
fn place(fit: Fit, picture: (u32, u32), screen: Area, desktop: Area, copy: (u32, u32)) -> Option<Placed> {
    let (wide, high) = (f64::from(picture.0), f64::from(picture.1));
    if [wide, high, screen[2], screen[3], desktop[2], desktop[3]]
        .iter()
        .any(|&length| length < 1.0)
    {
        return None;
    }
    let within = |[x, y, width, height]: Area, scale: f64| {
        let (w, h) = (wide * scale, high * scale);
        [x + (width - w) / 2.0, y + (height - h) / 2.0, w, h]
    };
    let whole = [0.0, 0.0, screen[2], screen[3]];
    let covers = |area: Area| (area[2] / wide).max(area[3] / high);
    let [x, y, width, height] = match fit {
        Fit::Centre => within(whole, 1.0),
        Fit::Tile => [0.0, 0.0, wide, high],
        Fit::Stretch => whole,
        Fit::Whole => within(whole, (whole[2] / wide).min(whole[3] / high)),
        Fit::Fill => within(whole, covers(whole)),
        Fit::Span => {
            let all = [desktop[0] - screen[0], desktop[1] - screen[1], desktop[2], desktop[3]];
            within(all, covers(all))
        }
    };
    // The copy shows the middle of a screen that is not of its shape.
    let (copy_width, copy_height) = (f64::from(copy.0), f64::from(copy.1));
    let scale = (copy_width / screen[2]).max(copy_height / screen[3]);
    let left = (copy_width - screen[2] * scale) / 2.0;
    let top = (copy_height - screen[3] * scale) / 2.0;
    // Edges, not lengths: no line is left empty at the end.
    let edge = |at: f64| at.round() as i64;
    let (x, right) = (edge(left + x * scale), edge(left + (x + width) * scale));
    let (y, bottom) = (edge(top + y * scale), edge(top + (y + height) * scale));
    let (width, height) = ((right - x).max(1) as u64, (bottom - y).max(1) as u64);
    (width.saturating_mul(height) <= MOST_PIXELS).then_some(Placed {
        x,
        y,
        width: width as u32,
        height: height as u32,
        repeats: fit == Fit::Tile,
    })
}

/// A picture as its file holds it: red, green, blue and opacity.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Picture {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

/// Whether this orientation (the EXIF number, 1 to 8) lays the picture on its side.
fn on_its_side(orientation: u16) -> bool {
    (5..=8).contains(&orientation)
}

/// The picture upright: a phone writes it as its sensor saw it, and says how it was held.
fn upright(picture: Picture, orientation: u16) -> Picture {
    if !(2..=8).contains(&orientation) {
        return picture;
    }
    let (w, h) = (picture.width as usize, picture.height as usize);
    let (width, height) = if on_its_side(orientation) { (h, w) } else { (w, h) };
    let mut pixels = Vec::with_capacity(picture.pixels.len());
    for y in 0..height {
        for x in 0..width {
            let (from_x, from_y) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            let at = (from_y * w + from_x) * 4;
            pixels.extend_from_slice(&picture.pixels[at..at + 4]);
        }
    }
    Picture {
        width: width as u32,
        height: height as u32,
        pixels,
    }
}

/// The copy: the colour of the desktop, and the picture over it.
fn compose((width, height): (u32, u32), ground: [u8; 3], picture: Option<(&Picture, Placed)>) -> Copy {
    let mut pixels = ground.repeat(width as usize * height as usize);
    if let Some((picture, placed)) = picture {
        let source = (i64::from(picture.width), i64::from(picture.height));
        let from = |at: i64, start: i64, length: i64| {
            let at = at - start;
            if placed.repeats {
                Some(at.rem_euclid(length))
            } else {
                (0..length).contains(&at).then_some(at)
            }
        };
        for (y, line) in (0..).zip(pixels.chunks_exact_mut(width as usize * 3)) {
            let Some(from_y) = from(y, placed.y, source.1) else {
                continue;
            };
            for (x, pixel) in (0..).zip(line.chunks_exact_mut(3)) {
                let Some(from_x) = from(x, placed.x, source.0) else {
                    continue;
                };
                let at = (from_y * source.0 + from_x) as usize * 4;
                let over = &picture.pixels[at..at + 4];
                let opacity = u32::from(over[3]);
                for (under, over) in pixel.iter_mut().zip(over) {
                    *under = ((u32::from(*over) * opacity + u32::from(*under) * (255 - opacity)) / 255) as u8;
                }
            }
        }
    }
    Copy { width, height, pixels }
}

/// What a look at the wallpaper gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// As the last time.
    Same,
    /// Another one, or another size asked.
    New(Copy),
    /// Windows does not say, or its picture cannot be read: why, without the name of the file.
    Unknown(String),
}

/// Looks at the wallpaper. Made and used on one thread of the caller's own: a large picture
/// takes a few tens of milliseconds.
#[cfg(windows)]
pub use win32::Wallpaper;

#[cfg(not(windows))]
pub struct Wallpaper(());

#[cfg(not(windows))]
impl Wallpaper {
    pub fn open() -> Result<Self, String> {
        Err("only on Windows".to_owned())
    }

    pub fn look(&mut self, _size: (u32, u32)) -> Seen {
        Seen::Same
    }

    pub fn picture(&self, _file: &std::path::Path, _size: (u32, u32)) -> Result<Copy, String> {
        Err("only on Windows".to_owned())
    }
}

/// A desktop of one colour, without a picture.
pub fn plain(size: (u32, u32), colour: [u8; 3]) -> Copy {
    compose(size, colour, None)
}

/// `--demo`: a wallpaper that nobody chose, hills at dusk, treated as a real one.
pub fn made_up((width, height): (u32, u32)) -> Copy {
    const SKY: [[f32; 3]; 2] = [[58.0, 66.0, 132.0], [240.0, 160.0, 130.0]];
    const HILLS: [([f32; 3], f32, f32, f32); 3] = [
        ([126.0, 92.0, 132.0], 0.62, 5.0, 0.4),
        ([78.0, 62.0, 108.0], 0.74, 7.5, 2.1),
        ([38.0, 36.0, 66.0], 0.86, 4.0, 4.4),
    ];
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            let (across, down) = (x as f32 / width as f32, y as f32 / height as f32);
            let hill = HILLS.iter().rev().find(|(_, top, waves, shift)| {
                down > top + 0.05 * (across * waves + shift).sin() + 0.02 * (across * waves * 2.7 + shift).sin()
            });
            let colour = match hill {
                Some((colour, ..)) => *colour,
                None => std::array::from_fn(|at| SKY[0][at] + (SKY[1][at] - SKY[0][at]) * (down / 0.7).min(1.0)),
            };
            pixels.extend(colour.map(|value| value as u8));
            pixels.push(255);
        }
    }
    let picture = Picture { width, height, pixels };
    let placed = Placed {
        x: 0,
        y: 0,
        width,
        height,
        repeats: false,
    };
    compose((width, height), [0; 3], Some((&picture, placed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_HD: Area = [0.0, 0.0, 1920.0, 1080.0];

    fn filled(width: u32, height: u32, colour: [u8; 4]) -> Picture {
        Picture {
            width,
            height,
            pixels: colour.repeat((width * height) as usize),
        }
    }

    fn placed(fit: Fit, picture: (u32, u32), screen: Area, desktop: Area) -> [i64; 4] {
        let placed = place(fit, picture, screen, desktop, (320, 180)).unwrap();
        [placed.x, placed.y, placed.width.into(), placed.height.into()]
    }

    #[test]
    fn every_fit_of_windows_is_kept() {
        let on = |fit, picture| placed(fit, picture, FULL_HD, FULL_HD);
        assert_eq!(on(Fit::Fill, (3840, 2160)), [0, 0, 320, 180]);
        // Square: cut above and below, or bands on its sides, or out of shape.
        assert_eq!(on(Fit::Fill, (1000, 1000)), [0, -70, 320, 320]);
        assert_eq!(on(Fit::Whole, (1000, 1000)), [70, 0, 180, 180]);
        assert_eq!(on(Fit::Stretch, (1000, 1000)), [0, 0, 320, 180]);
        // At its own size, a sixth of the screen.
        assert_eq!(on(Fit::Centre, (960, 540)), [80, 45, 160, 90]);
        assert_eq!(on(Fit::Tile, (480, 270)), [0, 0, 80, 45]);
    }

    #[test]
    fn a_picture_over_two_screens_shows_the_part_of_the_main_one() {
        // The main screen at the right of another one.
        let desktop = [-1920.0, 0.0, 3840.0, 1080.0];
        assert_eq!(placed(Fit::Span, (3840, 1080), FULL_HD, desktop), [-320, 0, 640, 180]);
    }

    #[test]
    fn a_wide_screen_shows_its_middle() {
        let wide = [0.0, 0.0, 3440.0, 1440.0];
        assert_eq!(placed(Fit::Fill, (3440, 1440), wide, wide), [-55, 0, 430, 180]);
    }

    #[test]
    fn a_picture_out_of_all_proportion_is_refused() {
        assert_eq!(place(Fit::Fill, (1, 60_000), FULL_HD, FULL_HD, (320, 180)), None);
        assert_eq!(place(Fit::Fill, (0, 100), FULL_HD, FULL_HD, (320, 180)), None);
    }

    #[test]
    fn a_small_picture_repeats_and_a_transparent_one_shows_the_ground() {
        let mut picture = filled(2, 1, [0, 0, 0, 0]);
        picture.pixels[..4].copy_from_slice(&[60, 0, 0, 255]);
        let placed = Placed {
            x: 0,
            y: 0,
            width: 2,
            height: 1,
            repeats: true,
        };
        let copy = compose((4, 2), [0, 0, 60], Some((&picture, placed)));
        assert_eq!(
            copy.pixels,
            [[60, 0, 0], [0, 0, 60], [60, 0, 0], [0, 0, 60]].concat().repeat(2)
        );
    }

    #[test]
    fn a_phone_picture_is_set_upright() {
        // Two pixels side by side: 1 then 2.
        let picture = || Picture {
            width: 2,
            height: 1,
            pixels: vec![1, 1, 1, 1, 2, 2, 2, 2],
        };
        let seen = |orientation| {
            let turned = upright(picture(), orientation);
            (turned.width, turned.height, turned.pixels[0])
        };
        assert_eq!(seen(1), (2, 1, 1));
        assert_eq!(seen(3), (2, 1, 2));
        assert_eq!(seen(6), (1, 2, 1));
        assert_eq!(seen(8), (1, 2, 2));
        // What no camera writes.
        assert_eq!(seen(77), (2, 1, 1));
    }
}
