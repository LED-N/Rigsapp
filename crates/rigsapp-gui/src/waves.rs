//! The sound that goes through a headset or a microphone, as a sheet of thin lines
//! (`ui/stage.slint`): each one a little behind the one before.

use slint::{Color, ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::{AppWindow, Drawings};

const LINES: usize = 15;
/// How thick a line is, in pixels.
const THICK: f32 = 1.3;

/// What to draw: where the sheet is in its course, how loud it is (0 to 1), how ragged (0 to 1),
/// and its colours from one side to the other.
struct Sheet {
    course: f32,
    loud: f32,
    rough: f32,
    colours: [[f32; 3]; 2],
}

impl Sheet {
    /// How far from the middle this line goes at `across` (0 to 1), from -1 to 1.
    fn height(&self, line: usize, across: f32) -> f32 {
        let behind = line as f32 / LINES as f32;
        let at = across * 7.0 - self.course + behind * 2.3;
        let swell = at.sin() * 0.62 + (at * 0.47 + 1.3).sin() * 0.38;
        // A voice as it is: small teeth, never twice the same.
        let teeth = ((across * 190.0 + self.course * 9.0 + behind * 31.0).sin()
            * (across * 83.0 - self.course * 5.0).sin())
            * self.rough
            * 0.45;
        (swell + teeth) / (1.0 + self.rough * 0.45) * (1.0 - behind * 0.75) * (0.3 + 0.7 * self.loud)
    }

    fn picture(&self, width: u32, height: u32) -> SharedPixelBuffer<Rgba8Pixel> {
        let mut picture = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
        let pixels = picture.make_mut_slice();
        let (wide, middle) = (width as f32, height as f32 / 2.0);
        let reach = middle - 2.0;
        for line in 0..LINES {
            let faint = 0.75 - 0.5 * line as f32 / LINES as f32;
            let mut last = middle + reach * self.height(line, 0.0);
            for x in 0..width {
                let across = (x as f32 + 1.0) / wide;
                let next = middle + reach * self.height(line, across);
                let (top, foot) = (last.min(next) - THICK / 2.0, last.max(next) + THICK / 2.0);
                // Nothing at either end: it comes from nowhere.
                let light = faint * (across.min(1.0 - across) * 5.0).min(1.0) * (THICK / (foot - top)).max(0.35);
                let colour: [f32; 3] = std::array::from_fn(|at| {
                    self.colours[0][at] + (self.colours[1][at] - self.colours[0][at]) * across
                });
                for y in top.floor().max(0.0) as u32..(foot.ceil().max(0.0) as u32).min(height) {
                    let covered = (foot.min(y as f32 + 1.0) - top.max(y as f32)).clamp(0.0, 1.0) * light;
                    let pixel = &mut pixels[(y * width + x) as usize];
                    let under = 1.0 - covered;
                    *pixel = Rgba8Pixel {
                        r: (colour[0] * covered + f32::from(pixel.r) * under) as u8,
                        g: (colour[1] * covered + f32::from(pixel.g) * under) as u8,
                        b: (colour[2] * covered + f32::from(pixel.b) * under) as u8,
                        // Never less than a colour it goes with.
                        a: (255.0 * covered + f32::from(pixel.a) * under).ceil() as u8,
                    };
                }
                last = next;
            }
        }
        picture
    }
}

fn channels(colour: Color) -> [f32; 3] {
    [colour.red(), colour.green(), colour.blue()].map(f32::from)
}

const BLADES: f32 = 7.0;

/// A fan from the front, `size` pixels wide: its blades, turned by `turn` degrees, in a ring of
/// this colour.
fn fan(turn: f32, size: u32, ring: [f32; 3]) -> SharedPixelBuffer<Rgba8Pixel> {
    let mut picture = SharedPixelBuffer::<Rgba8Pixel>::new(size, size);
    let half = size as f32 / 2.0;
    // From 0 outside to 1 inside, over a pixel.
    let within = |far: f32, edge: f32| ((edge - far) * half + 0.5).clamp(0.0, 1.0);
    let turn = turn.to_radians();
    for (at, pixel) in picture.make_mut_slice().iter_mut().enumerate() {
        let x = ((at as u32 % size) as f32 + 0.5 - half) / half;
        let y = ((at as u32 / size) as f32 + 0.5 - half) / half;
        let far = x.hypot(y);
        if far > 1.05 {
            continue;
        }
        // Petals, narrow at both ends.
        let apart = std::f32::consts::TAU / BLADES;
        let round = (y.atan2(x) - turn).rem_euclid(apart) - apart / 2.0;
        let along = ((far - 0.12) / 0.66).clamp(0.0, 1.0);
        let wide = 0.17 * (std::f32::consts::PI * along).sin().max(0.0).powf(0.8);
        let blade = ((wide - round.abs() * far) * half + 0.5).clamp(0.0, 1.0) * within(far, 0.79);
        let hub = within(far, 0.2);
        let circle = within(far, 0.96) - within(far, 0.88);
        let well = within(far, 0.96);
        let mut colour = [14.0, 26.0, 27.0];
        for (over, part) in [(blade, 0.55), (hub, 1.0), (circle, 1.0)] {
            for (one, ring) in colour.iter_mut().zip(ring) {
                *one += (ring - *one) * over * part;
            }
        }
        *pixel = Rgba8Pixel {
            r: (colour[0] * well) as u8,
            g: (colour[1] * well) as u8,
            b: (colour[2] * well) as u8,
            a: (255.0 * well).ceil() as u8,
        };
    }
    picture
}

pub fn connect(window: &AppWindow) {
    window.global::<Drawings>().on_fan(|turn, size, ring| {
        if size < 8 {
            return Image::default();
        }
        Image::from_rgba8_premultiplied(fan(turn, size.min(600) as u32, channels(ring)))
    });
    window
        .global::<Drawings>()
        .on_waves(|course, loud, rough, from, to, width, height| {
            if width < 20 || height < 10 {
                return Image::default();
            }
            let sheet = Sheet {
                course,
                loud: loud.clamp(0.0, 1.0),
                rough: rough.clamp(0.0, 1.0),
                colours: [channels(from), channels(to)],
            };
            Image::from_rgba8_premultiplied(sheet.picture(width.min(3_000) as u32, height.min(1_000) as u32))
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(loud: f32, course: f32) -> (u32, SharedPixelBuffer<Rgba8Pixel>) {
        let sheet = Sheet {
            course,
            loud,
            rough: 0.5,
            colours: [[255.0, 180.0, 80.0], [255.0, 90.0, 90.0]],
        };
        let picture = sheet.picture(200, 100);
        let rows = (0..100).filter(|y| picture.as_slice()[y * 200..][..200].iter().any(|p| p.a > 0));
        (rows.count() as u32, picture)
    }

    #[test]
    fn a_louder_sound_goes_further_and_time_moves_it() {
        let (quiet, _) = lit(0.0, 0.0);
        let (loud, first) = lit(1.0, 0.0);
        assert!(quiet > 3 && loud > 2 * quiet, "{quiet} {loud}");
        assert_ne!(first.as_slice(), lit(1.0, 0.6).1.as_slice());
    }

    #[test]
    fn its_ends_are_clear_and_no_colour_is_stronger_than_its_opacity() {
        let (_, picture) = lit(1.0, 2.0);
        for (at, pixel) in picture.as_slice().iter().enumerate() {
            assert!(pixel.r <= pixel.a && pixel.g <= pixel.a && pixel.b <= pixel.a);
            assert!(at % 200 != 199 || pixel.a == 0);
        }
    }

    #[test]
    fn a_fan_turns_inside_a_ring_that_stays() {
        let at = |turn: f32| fan(turn, 80, [80.0, 220.0, 190.0]);
        let (first, later) = (at(0.0), at(20.0));
        assert_ne!(first.as_slice(), later.as_slice());
        let ring = |picture: &SharedPixelBuffer<Rgba8Pixel>| picture.as_slice()[40 * 80 + 2];
        assert_eq!(ring(&first), ring(&later));
        assert!(ring(&first).g > 180 && first.as_slice()[0].a == 0);
        // A whole turn of one blade: the same picture, give or take a rounding.
        let next = at(360.0 / BLADES);
        let most = (first.as_slice().iter().zip(next.as_slice()))
            .map(|(a, b)| a.g.abs_diff(b.g))
            .max();
        assert!(most.unwrap() < 12, "{most:?}");
    }
}
