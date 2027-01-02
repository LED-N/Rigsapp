//! The person the webcam page draws while the camera is off (`ui/webcam.slint`): someone at their
//! desk, as the settings would show them, with what is put behind them. It is made from two
//! drawings, kept once painted, then framed, lit and coloured at the size asked for.

use std::cell::RefCell;

use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::{AppWindow, Sitting, Webcam};

type Picture = SharedPixelBuffer<Rgba8Pixel>;

/// The room, 1560 wide and 800 high, its corner this far before that of the picture.
const ROOM: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="780" height="400" viewBox="-260 -150 1560 800"><path fill="#8E9A94" d="M-260-150h1560v800h-1560z"/><path fill="#C9D6D8" d="M90 50h230v250H90z"/><path fill="#A9BCC0" d="M90 190h230v110H90z"/><path fill="#F0ECE2" d="M84 44h8v262h-8zM318 44h8v262h-8zM84 44h242v8H84zM200 44h8v262h-8zM76 300h258v12H76z"/><path fill="#6B4A33" d="M700 170h290v12H700zM700 300h290v12H700z"/><path fill="#B5533C" d="M716 90h24v80h-24zM904 226h28v74h-28z"/><path fill="#D8B46A" d="M742 74h18v96h-18zM934 204h18v96h-18z"/><path fill="#3F5C66" d="M762 86h30v84h-30zM880 212h22v88h-22z"/><path fill="#E6DDCB" d="M796 98h20v72h-20z"/><g fill="#4C6B4A"><ellipse cy="-36" rx="12" ry="40" transform="translate(770 292) rotate(-40)"/><ellipse cy="-36" rx="12" ry="40" transform="translate(786 280) rotate(-11)"/><ellipse cy="-36" rx="12" ry="40" transform="translate(802 286) rotate(23)"/><ellipse cy="-36" rx="12" ry="40" transform="translate(790 300) rotate(52)"/></g><path fill="#C27B52" d="M764 262h50v38h-50z"/></svg>"##;

const PERSON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="1040" height="640" viewBox="0 0 1040 640"><path fill="#2F3E46" d="M300 640V520C310 400 400 372 460 360H580C640 372 730 400 740 520V640Z"/><path fill="#B97F5E" d="M474 290H566L572 364Q520 412 468 364Z"/><ellipse cx="520" cy="220" rx="80" ry="104" fill="#CF9472"/><path fill="#3A2A22" d="M434 236C416 90 500 84 540 92C620 96 622 170 606 236C604 190 590 172 560 164C510 176 462 166 448 190ZM480 212h24v6h-24zM538 212h24v6h-24zM487 231a6 6 0 1 0 12 0a6 6 0 1 0-12 0zM544 231a6 6 0 1 0 12 0a6 6 0 1 0-12 0z"/><path fill="none" stroke="#9C6446" stroke-width="5" stroke-linecap="round" d="M521 234L516 262L526 264M494 286Q520 300 548 284"/></svg>"##;

const CORNER: (f32, f32) = (-260.0, -150.0);
/// The pixels of the room's picture in one of its measures.
const ROOM_SCALE: f32 = 0.5;

thread_local! {
    static ROOMS: RefCell<Vec<(u32, Picture)>> = const { RefCell::new(Vec::new()) };
    static SITTER: Option<Picture> = painted(PERSON);
}

fn painted(svg: &str) -> Option<Picture> {
    Image::load_from_svg_data(svg.as_bytes()).ok()?.to_rgba8_premultiplied()
}

/// The room, out of focus by this much; the sharp one and the last one asked for are kept.
fn room(blur: u32) -> Option<Picture> {
    ROOMS.with_borrow_mut(|rooms| {
        if rooms.is_empty() {
            rooms.push((0, painted(ROOM)?));
        }
        if let Some((_, known)) = rooms.iter().find(|(known, _)| *known == blur) {
            return Some(known.clone());
        }
        let mut picture = rooms[0].1.clone();
        let (width, height) = (picture.width() as usize, picture.height() as usize);
        let radius = blur as usize;
        let pixels = picture.make_mut_slice();
        // Two passes of a plain average look like a soft lens.
        for _ in 0..2 {
            for row in 0..height {
                average(pixels, row * width, 1, width, radius);
            }
            for column in 0..width {
                average(pixels, column, width, height, radius);
            }
        }
        rooms.truncate(2);
        rooms.insert(1, (blur, picture.clone()));
        Some(picture)
    })
}

/// Each of these pixels becomes the average of those around it.
fn average(pixels: &mut [Rgba8Pixel], first: usize, step: usize, count: usize, radius: usize) {
    let line: Vec<[u32; 3]> = (0..count)
        .map(|at| {
            let pixel = pixels[first + at * step];
            [pixel.r, pixel.g, pixel.b].map(u32::from)
        })
        .collect();
    let mut total = [0; 3];
    let held = |at: isize| line[at.clamp(0, count as isize - 1) as usize];
    let radius = radius as isize;
    for at in -radius..=radius {
        for (sum, one) in total.iter_mut().zip(held(at)) {
            *sum += one;
        }
    }
    let share = (2 * radius + 1) as u32;
    for at in 0..count {
        let pixel = &mut pixels[first + at * step];
        [pixel.r, pixel.g, pixel.b] = total.map(|sum| (sum / share) as u8);
        let (new, old) = (held(at as isize + radius + 1), held(at as isize - radius));
        for (sum, (new, old)) in total.iter_mut().zip(new.into_iter().zip(old)) {
            *sum = *sum + new - old;
        }
    }
}

/// The colour here, between its four pixels.
fn sample(picture: &Picture, x: f32, y: f32) -> [f32; 4] {
    let (width, height) = (picture.width() as i32, picture.height() as i32);
    let (x, y) = (x - 0.5, y - 0.5);
    let (left, top) = (x.floor(), y.floor());
    let (across, down) = (x - left, y - top);
    let pixels = picture.as_slice();
    let at = |dx: i32, dy: i32| {
        let x = (left as i32 + dx).clamp(0, width - 1);
        let y = (top as i32 + dy).clamp(0, height - 1);
        let pixel = pixels[(y * width + x) as usize];
        [pixel.r, pixel.g, pixel.b, pixel.a].map(f32::from)
    };
    let (a, b, c, d) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
    std::array::from_fn(|one| {
        (a[one] * (1.0 - across) + b[one] * across) * (1.0 - down) + (c[one] * (1.0 - across) + d[one] * across) * down
    })
}

/// What a light of this colour, this strong, makes of a channel (`soft-light`).
fn tinted(base: f32, light: f32, strength: f32) -> f32 {
    let lit = if light <= 0.5 {
        base - (1.0 - 2.0 * light) * base * (1.0 - base)
    } else {
        let curve = if base <= 0.25 {
            ((16.0 * base - 12.0) * base + 4.0) * base
        } else {
            base.sqrt()
        };
        base + (2.0 * light - 1.0) * (curve - base)
    };
    base + (lit - base) * strength
}

fn picture(sitting: &Sitting, wall: &Image, width: u32, height: u32) -> Option<Picture> {
    let behind = match sitting.behind.as_str() {
        "off" => room(0)?,
        // A lens blurs more than it seems: half the measure, in the pixels of the room.
        "blur" => room((sitting.blur * 0.1).round().max(1.0) as u32)?,
        _ => wall.to_rgba8()?,
    };
    let in_room = matches!(sitting.behind.as_str(), "off" | "blur");
    SITTER.with(|sitter| {
        let sitter = sitter.as_ref()?;
        // Drawn larger then averaged: a small picture keeps its lines.
        let times = (1040 / width).clamp(1, 8);
        let scale = 1040.0 / width as f32;
        let tall = scale * height as f32;
        let from = ((500.0 - tall) * 0.35).max(0.0);
        let zoom = sitting.zoom.max(1.0);
        let mut made = Picture::new(width, height);
        let light = 0.55 + sitting.light * 0.009;
        let contrast = 0.7 + sitting.contrast * 0.006;
        let colours = sitting.colours / 50.0;
        let warm = sitting.warmth;
        let (shine, strength) = if warm > 0.0 {
            ([1.0, 0.59, 0.16], (warm * 1.6).min(0.8))
        } else {
            ([0.16, 0.51, 1.0], (-warm * 1.6).min(0.8))
        };
        for (at, pixel) in made.make_mut_slice().iter_mut().enumerate() {
            let (column, row) = ((at as u32 % width) as f32, (at as u32 / width) as f32);
            let mut total = [0.0; 3];
            for part in 0..times * times {
                let inside = |part: u32| (part as f32 + 0.5) / times as f32;
                let mut x = (column + inside(part % times)) * scale - 520.0;
                let mut y = from + (row + inside(part / times)) * scale - 240.0;
                if sitting.upside_down {
                    (x, y) = (-x, -y);
                }
                if sitting.mirror {
                    x = -x;
                }
                let (x, y) = (x / zoom + 520.0 + sitting.across, y / zoom + 240.0 - sitting.up);
                let back = if in_room {
                    sample(&behind, (x - CORNER.0) * ROOM_SCALE, (y - CORNER.1) * ROOM_SCALE)
                } else {
                    // A wall fills the picture, whatever its shape.
                    let (wide, high) = (behind.width() as f32, behind.height() as f32);
                    let fit = (wide / 1040.0).min(high / tall);
                    sample(
                        &behind,
                        wide / 2.0 + (x - 520.0) * fit,
                        high / 2.0 + (y - from - tall / 2.0) * fit,
                    )
                };
                let who = sample(sitter, (x - sitting.sway).clamp(0.0, 1039.0), y.clamp(0.0, 639.0));
                for channel in 0..3 {
                    total[channel] += who[channel] + back[channel] * (1.0 - who[3] / 255.0);
                }
            }
            let mut colour = total.map(|sum| {
                let value = sum / (times * times) as f32 / 255.0 * light;
                (value.min(1.0) - 0.5) * contrast + 0.5
            });
            let grey = colour[0] * 0.2126 + colour[1] * 0.7152 + colour[2] * 0.0722;
            for (one, shine) in colour.iter_mut().zip(shine) {
                *one = tinted((grey + (*one - grey) * colours).clamp(0.0, 1.0), shine, strength);
            }
            let [r, g, b] = colour.map(|one| (one.clamp(0.0, 1.0) * 255.0) as u8);
            *pixel = Rgba8Pixel { r, g, b, a: 255 };
        }
        Some(made)
    })
}

pub fn connect(window: &AppWindow) {
    window.global::<Webcam>().on_sitter(|sitting, wall, width, height| {
        if width < 8 || height < 8 {
            return Image::default();
        }
        picture(&sitting, &wall, width.min(1_600) as u32, height.min(1_200) as u32)
            .map(Image::from_rgba8)
            .unwrap_or_default()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> Sitting {
        Sitting {
            behind: "off".into(),
            light: 50.0,
            contrast: 50.0,
            colours: 50.0,
            zoom: 1.0,
            ..Sitting::default()
        }
    }

    fn drawn(sitting: &Sitting) -> Vec<Rgba8Pixel> {
        picture(sitting, &Image::default(), 104, 50)
            .unwrap()
            .as_slice()
            .to_vec()
    }

    #[test]
    fn each_setting_shows() {
        let as_is = drawn(&plain());
        for (what, changed) in [
            (
                "blur",
                Sitting {
                    behind: "blur".into(),
                    blur: 60.0,
                    ..plain()
                },
            ),
            ("light", Sitting { light: 80.0, ..plain() }),
            ("zoom", Sitting { zoom: 1.5, ..plain() }),
            (
                "mirror",
                Sitting {
                    mirror: true,
                    ..plain()
                },
            ),
            ("warmth", Sitting { warmth: 0.3, ..plain() }),
        ] {
            assert_ne!(drawn(&changed), as_is, "{what}");
        }
        let grey = drawn(&Sitting {
            colours: 0.0,
            ..plain()
        });
        assert!(grey.iter().all(|p| p.r.abs_diff(p.g) < 3 && p.g.abs_diff(p.b) < 3));
    }

    #[test]
    fn a_wall_hides_the_room_and_not_the_person() {
        let wall = Image::from_rgba8(Picture::clone_from_slice(&[0_u8, 200, 0, 255].repeat(64), 16, 4));
        let made = picture(
            &Sitting {
                behind: "green".into(),
                ..plain()
            },
            &wall,
            104,
            50,
        )
        .unwrap();
        let at = |x: usize, y: usize| made.as_slice()[y * 104 + x];
        assert!(at(4, 4).g > 180 && at(4, 4).r < 20);
        assert!(at(52, 26).r > 150);
    }
}
