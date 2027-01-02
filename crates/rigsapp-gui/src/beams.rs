//! The light that rises from behind a keyboard (`ui/light-board.slint`), in the colours its first
//! row has now. Where each beam goes is worked out once per size: a picture is then a mix a point.

use std::cell::RefCell;

use slint::{ComponentHandle, Image, Model, ModelExt, ModelRc, Rgba8Pixel, SharedPixelBuffer};

use crate::{AppWindow, Drawings, KeyCap};

/// Between two beams, and how wide each is, for a drawing 800 wide.
const STEP: f32 = 19.0;
const WIDE: f32 = 10.5;
/// How much wider they are at the top than at the foot.
const SPREAD: f32 = 1.045;
/// At the foot; nothing is left at the top.
const STRONG: f32 = 0.62;

/// A point of a beam: where it is, which beam, how much light.
struct Point {
    at: usize,
    beam: usize,
    light: f32,
}

struct Fan {
    size: (u32, u32),
    beams: usize,
    points: Vec<Point>,
}

thread_local! {
    static FAN: RefCell<Option<Fan>> = const { RefCell::new(None) };
}

impl Fan {
    fn new(width: u32, height: u32) -> Self {
        let (wide, high) = (width as f32, height as f32);
        // The picture is as much wider than the keyboard as the beams open.
        let board = wide / SPREAD;
        let scale = board / 800.0;
        let beams = (board / (STEP * scale)) as usize;
        let step = board / beams as f32;
        let half = WIDE * scale / 2.0;
        let middle = wide / 2.0;
        let mut points = Vec::new();
        for y in 0..height {
            let up = 1.0 - (y as f32 + 0.5) / high;
            let open = 1.0 + (SPREAD - 1.0) * up;
            let light = STRONG * (1.0 - up).powf(1.25);
            for beam in 0..beams {
                let foot = (beam as f32 + 0.5) * step - board / 2.0;
                let centre = middle + foot * open;
                let (left, right) = (centre - half, centre + half);
                for x in left.floor().max(0.0) as u32..(right.ceil() as u32).min(width) {
                    let covered = (right.min(x as f32 + 1.0) - left.max(x as f32)).clamp(0.0, 1.0);
                    if covered > 0.0 {
                        points.push(Point {
                            at: (y * width + x) as usize,
                            beam,
                            light: light * covered,
                        });
                    }
                }
            }
        }
        Self {
            size: (width, height),
            beams,
            points,
        }
    }

    fn picture(&self, colours: &[[f32; 3]]) -> SharedPixelBuffer<Rgba8Pixel> {
        let mut picture = SharedPixelBuffer::<Rgba8Pixel>::new(self.size.0, self.size.1);
        let pixels = picture.make_mut_slice();
        for point in &self.points {
            let [red, green, blue] = colours[point.beam].map(|channel| (channel * point.light) as u8);
            // A key that is off lights nothing.
            let strongest = colours[point.beam].into_iter().fold(0.0, f32::max);
            pixels[point.at] = Rgba8Pixel {
                r: red,
                g: green,
                b: blue,
                a: (strongest * point.light) as u8,
            };
        }
        picture
    }
}

/// The colours of the keys of the first row, each at its middle, from left to right.
fn first_row(keys: &ModelRc<KeyCap>) -> Vec<(f32, [f32; 3])> {
    keys.model_tracker().track_row_count_changes();
    let placed = |key: &KeyCap| key.placed;
    let top = keys.iter().filter(placed).map(|key| key.y).fold(f32::MAX, f32::min);
    let mut row: Vec<_> = (0..keys.row_count())
        .filter(|at| keys.row_data(*at).is_some_and(|key| key.placed && key.y < top + 0.5))
        // Only these are followed: the others may change without a new picture.
        .filter_map(|at| keys.row_data_tracked(at))
        .map(|key| {
            let colour = [key.colour.red(), key.colour.green(), key.colour.blue()];
            (key.x + key.w / 2.0, colour.map(f32::from))
        })
        .collect();
    row.sort_by(|one, next| one.0.total_cmp(&next.0));
    row
}

/// The colour of this row at `x`, between two keys.
fn at(row: &[(f32, [f32; 3])], x: f32) -> [f32; 3] {
    let next = row.partition_point(|(middle, _)| *middle < x);
    match (next.checked_sub(1).and_then(|before| row.get(before)), row.get(next)) {
        (Some((from, one)), Some((to, other))) => {
            let along = (x - from) / (to - from).max(0.01);
            std::array::from_fn(|channel| one[channel] + (other[channel] - one[channel]) * along)
        }
        (Some((_, colour)), None) | (None, Some((_, colour))) => *colour,
        (None, None) => [0.0; 3],
    }
}

pub fn connect(window: &AppWindow) {
    window.global::<Drawings>().on_beams(|keys, columns, width, height| {
        let (width, height) = (width.clamp(0, 4_000) as u32, height.clamp(0, 400) as u32);
        if width < 40 || height < 4 {
            return Image::default();
        }
        let row = first_row(&keys);
        FAN.with_borrow_mut(|fan| {
            let fan = match fan {
                Some(fan) if fan.size == (width, height) => fan,
                _ => fan.insert(Fan::new(width, height)),
            };
            let colours: Vec<_> = (0..fan.beams)
                .map(|beam| at(&row, (beam as f32 + 0.5) / fan.beams as f32 * columns))
                .collect();
            Image::from_rgba8_premultiplied(fan.picture(&colours))
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_beam_takes_the_colour_of_the_keys_under_it() {
        let row = [(1.0, [0.0; 3]), (3.0, [200.0, 100.0, 0.0])];
        assert_eq!(at(&row, 0.0), [0.0; 3]);
        assert_eq!(at(&row, 2.0), [100.0, 50.0, 0.0]);
        assert_eq!(at(&row, 9.0), [200.0, 100.0, 0.0]);
        assert_eq!(at(&[], 1.0), [0.0; 3]);
    }

    #[test]
    fn they_fade_upwards_and_a_dark_key_lights_nothing() {
        let fan = Fan::new(400, 30);
        assert!(fan.beams > 30);
        let mut colours = vec![[0.0; 3]; fan.beams];
        assert!(fan.picture(&colours).as_slice().iter().all(|pixel| pixel.a == 0));
        colours.fill([255.0, 120.0, 0.0]);
        let picture = fan.picture(&colours);
        let strongest = |line: usize| {
            let line = &picture.as_slice()[line * 400..][..400];
            line.iter().map(|pixel| pixel.a).max().unwrap_or(0)
        };
        assert!(strongest(0) < 8 && strongest(29) > 130);
        // Premultiplied: no colour is stronger than its opacity.
        assert!(
            picture
                .as_slice()
                .iter()
                .all(|pixel| pixel.r <= pixel.a && pixel.g <= pixel.a)
        );
    }
}
