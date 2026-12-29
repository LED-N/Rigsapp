//! The icon of a program, for the mixer: read once from its file, then made the size it is drawn
//! at (the software renderer does not smooth what it scales).

use slint::{Rgba8Pixel, SharedPixelBuffer};

#[cfg(windows)]
mod win32;

/// The side of an icon in the window, before the display's scale: `Theme` has no say here, the
/// `AppIcon` of `volumes.slint` draws it at this size.
const SIDE: f32 = 28.0;
/// The size nearly every program has an icon of, enough up to a scale of 200%.
const USUAL: usize = 48;
#[cfg(windows)]
const LARGE: usize = 256;

/// Ready to be drawn, colours multiplied by their opacity. A copy shares the same pixels.
pub type Picture = SharedPixelBuffer<Rgba8Pixel>;

/// Pixels on a side, on a display of this scale.
pub fn side(scale: f32) -> u32 {
    (SIDE * scale).round().clamp(16.0, 128.0) as u32
}

/// The icon of a running program's file; `None`: Windows does not say which file, or it has none.
#[cfg(windows)]
pub fn read(file: &std::path::Path, side: u32) -> Option<Picture> {
    let from = if side as usize <= USUAL { USUAL } else { LARGE };
    let (mut pixels, mask) = win32::icon(file, from)?;
    apply_mask(&mut pixels, &mask);
    Some(shrink(&pixels, from, side))
}

#[cfg(windows)]
pub use win32::program_file;

/// Windows gives blue, green, red, opacity. Old icons have no opacity: their mask, white where
/// nothing is drawn, says it instead.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn apply_mask(pixels: &mut [[u8; 4]], mask: &[[u8; 4]]) {
    let no_opacity = pixels.iter().all(|pixel| pixel[3] == 0);
    for (pixel, mask) in pixels.iter_mut().zip(mask) {
        pixel.swap(0, 2);
        if no_opacity {
            pixel[3] = if mask[0] == 0 { 255 } else { 0 };
        }
    }
}

/// A square picture `from` pixels wide, made `to` pixels wide: each pixel is the average of
/// those it covers.
pub fn shrink(pixels: &[[u8; 4]], from: usize, to: u32) -> Picture {
    let mut picture = Picture::new(to, to);
    let ratio = from as f32 / to as f32;
    // The pixels one covers on a line, and how much of each.
    let covered: Vec<Vec<(usize, f32)>> = (0..to)
        .map(|place| {
            let (start, end) = (place as f32 * ratio, (place + 1) as f32 * ratio);
            (start as usize..from)
                .map(|at| (at, end.min((at + 1) as f32) - start.max(at as f32)))
                .take_while(|(_, part)| *part > 0.0)
                .collect()
        })
        .collect();
    let places = covered
        .iter()
        .flat_map(|line| covered.iter().map(move |column| (line, column)));
    for (target, (line, column)) in picture.make_mut_slice().iter_mut().zip(places) {
        let (mut sum, mut area) = ([0.0; 4], 0.0);
        for (y, down) in line {
            for (x, across) in column {
                let part = down * across;
                let pixel = pixels[y * from + x];
                let opacity = f32::from(pixel[3]) / 255.0;
                for channel in 0..3 {
                    sum[channel] += f32::from(pixel[channel]) * opacity * part;
                }
                sum[3] += f32::from(pixel[3]) * part;
                area += part;
            }
        }
        let [red, green, blue, opacity] = sum.map(|value| (value / area).round() as u8);
        *target = Rgba8Pixel::new(red, green, blue, opacity);
    }
    picture
}

/// The colour an icon is known by, bright enough for the window; `None`: it is grey, black or
/// white. The hues are counted by parts of the wheel, a strong colour more than a pale one.
pub fn hue(picture: &Picture) -> Option<[u8; 3]> {
    const PARTS: usize = 36;
    let mut weights = [0.0_f32; PARTS];
    let mut seen = 0.0;
    for pixel in picture.as_slice() {
        let [r, g, b] = [pixel.r, pixel.g, pixel.b].map(f32::from);
        let (high, low) = (r.max(g).max(b), r.min(g).min(b));
        seen += f32::from(pixel.a);
        let span = high - low;
        if span < 1.0 {
            continue;
        }
        let turn = if high == r {
            ((g - b) / span).rem_euclid(6.0)
        } else if high == g {
            (b - r) / span + 2.0
        } else {
            (r - g) / span + 4.0
        };
        weights[(turn * PARTS as f32 / 6.0) as usize % PARTS] += span;
    }
    // With its two neighbours: a colour seldom falls in one part only.
    let around = |at: usize| weights[at] + weights[(at + 1) % PARTS] + weights[(at + PARTS - 1) % PARTS];
    let best = (0..PARTS).max_by(|a, b| around(*a).total_cmp(&around(*b)))?;
    if around(best) <= seen * 0.06 {
        return None;
    }
    let turn = (best as f32 + 0.5) * 6.0 / PARTS as f32;
    // Saturation and brightness of the window's own colours.
    let part = |shift: f32| {
        let away = ((turn + shift).rem_euclid(6.0) - 3.0).abs() - 1.0;
        ((0.36 + 0.64 * away.clamp(0.0, 1.0)) * 228.0).round() as u8
    };
    Some([part(0.0), part(4.0), part(2.0)])
}

/// `--demo`: a disc with a hole, no real program's icon.
pub fn made_up(colour: [u8; 3], side: u32) -> Picture {
    let middle = USUAL as f32 / 2.0 - 0.5;
    let pixels: Vec<[u8; 4]> = (0..USUAL * USUAL)
        .map(|at| {
            let (x, y) = ((at % USUAL) as f32 - middle, (at / USUAL) as f32 - middle);
            let ring = (8.0..23.0).contains(&x.hypot(y));
            [colour[0], colour[1], colour[2], if ring { 255 } else { 0 }]
        })
        .collect();
    shrink(&pixels, USUAL, side)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_follows_the_display() {
        assert_eq!([1.0, 1.25, 1.5, 2.0, 0.0].map(side), [28, 35, 42, 56, 16]);
    }

    #[test]
    fn colours_turn_to_red_first_and_the_mask_serves_only_an_icon_without_opacity() {
        let mask = [[0; 4], [255; 4]];
        let mut old = [[1, 2, 3, 0], [1, 2, 3, 0]];
        apply_mask(&mut old, &mask);
        assert_eq!(old, [[3, 2, 1, 255], [3, 2, 1, 0]]);
        let mut recent = [[1, 2, 3, 0], [1, 2, 3, 128]];
        apply_mask(&mut recent, &mask);
        assert_eq!(recent, [[3, 2, 1, 0], [3, 2, 1, 128]]);
    }

    #[test]
    fn a_smaller_picture_averages_what_is_seen() {
        // Red beside nothing: half as opaque, and no other colour bleeds in.
        let half = [[255, 0, 0, 255], [0, 255, 0, 0], [255, 0, 0, 255], [0, 255, 0, 0]];
        assert_eq!(shrink(&half, 2, 1).as_slice(), [Rgba8Pixel::new(128, 0, 0, 128)]);
        // Any scale keeps a plain picture plain.
        for to in [24, 30, 36, 48, 60] {
            let plain = shrink(&[[10, 20, 30, 255]; USUAL * USUAL], USUAL, to);
            assert_eq!(plain.as_slice().len(), (to * to) as usize);
            assert!(plain.as_slice().iter().all(|p| *p == Rgba8Pixel::new(10, 20, 30, 255)));
        }
    }

    #[test]
    fn an_icon_is_known_by_its_strongest_colour() {
        let [r, g, b] = hue(&made_up([30, 215, 96], 28)).unwrap();
        assert!(g == 228 && r < 120 && b < 180, "{r} {g} {b}");
        let [r, g, b] = hue(&made_up([200, 30, 20], 28)).unwrap();
        assert!(r == 228 && g < 120 && b < 120, "{r} {g} {b}");
        assert_eq!(hue(&made_up([90, 90, 92], 28)), None);
        assert_eq!(hue(&Picture::new(28, 28)), None);
    }

    #[test]
    fn the_same_pixels_are_the_same_image() {
        // The mixer's list compares its rows: an unchanged icon must not redraw one.
        let picture = made_up([200, 100, 50], 24);
        let image = |picture: &Picture| slint::Image::from_rgba8_premultiplied(picture.clone());
        assert!(image(&picture) == image(&picture));
        assert!(image(&picture) != image(&made_up([200, 100, 50], 24)));
    }
}
