//! The moving picture of each lighting effect (`EffectPicture` in `ui/parts.slint`), painted by
//! `effect_paint.rs`: which picture, in which colours. A still tile stops at the moment that tells its
//! effect best; the one chosen, and the one under the mouse, move.

use std::time::Duration;

use rigsapp_core::light_show::{Colour, Effect, Motion, Painted, Point, preset, usual};
use rigsapp_core::light_sync::Look;
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::effect_paint::{Kind, Paint};
use crate::{AppWindow, EffectArt, scene_art};

pub fn connect(window: &AppWindow) {
    window
        .global::<EffectArt>()
        .on_picture(|effect, first, second, width, height, time| {
            let time = u64::try_from(time).ok().map(Duration::from_millis);
            let size = (width.clamp(0, 600).unsigned_abs(), height.clamp(0, 200).unsigned_abs());
            if matches!(effect.as_str(), "rainbow" | "preset:rainbow" | "wave") {
                return rainbow(size, time.unwrap_or_default());
            }
            if let Some(scene) = scene_art::asked(&effect) {
                return strip(&scene, size, time);
            }
            picture(
                &paint(&effect, [colour(first), colour(second)]),
                width.clamp(0, 2_000).unsigned_abs(),
                height.clamp(0, 600).unsigned_abs(),
                time,
            )
        });
    window.global::<EffectArt>().on_numbered(|value| numbered(value).into());
}

/// A look as the devices show it, in so many squares that run into each other.
fn strip(scene: &Painted, (width, height): (u32, u32), time: Option<Duration>) -> Image {
    const ACROSS: usize = 48;
    const DOWN: usize = 10;
    if width == 0 || height == 0 {
        return Image::default();
    }
    let size = ((ACROSS - 1) as f32, (DOWN - 1) as f32);
    let period = Look::of_scene(scene.scene(), 100).period_ms;
    let canvas = scene.canvas(period.into(), |colour| colour, size);
    let ms = canvas.still_ms() + time.unwrap_or_default().as_millis() as u64;
    let squares: Vec<[f32; 3]> = (0..ACROSS * DOWN)
        .map(|at| {
            let point = Point {
                x: (at % ACROSS) as f32,
                y: (at / ACROSS) as f32,
            };
            canvas.at(at, point, ms).0.map(f32::from)
        })
        .collect();
    rounded(width, height, |x, y| {
        let place = |at: u32, of: u32, count: usize| {
            let place = at as f32 / (of - 1).max(1) as f32 * (count - 1) as f32;
            let first = (place as usize).min(count - 2);
            (first, place - first as f32)
        };
        let ((column, right), (row, below)) = (place(x, width, ACROSS), place(y, height, DOWN));
        let at = |down: usize, part: usize| {
            let here = (row + down) * ACROSS + column;
            squares[here][part] * (1.0 - right) + squares[here + 1][part] * right
        };
        std::array::from_fn(|part| (at(0, part) * (1.0 - below) + at(1, part) * below) as u8)
    })
}

/// Half of a rainbow, as soft as on the drawings (`light_stage.rs`).
fn rainbow((width, height): (u32, u32), time: Duration) -> Image {
    if width == 0 || height == 0 {
        return Image::default();
    }
    rounded(width, height, |x, y| {
        let (across, down) = (x as f32 / width as f32, y as f32 / height as f32);
        let turn = (0.5 - across * 0.45 - down * 0.06 + time.as_secs_f32() * 0.09).rem_euclid(1.0) * 6.0;
        [0.0, 2.0, 4.0].map(|middle: f32| {
            let far = (turn - middle).abs();
            (88.0 + 160.0 * (2.0 - far.min(6.0 - far)).clamp(0.0, 1.0)) as u8
        })
    })
}

/// A picture whose corners are round.
fn rounded(width: u32, height: u32, colour: impl Fn(u32, u32) -> [u8; 3]) -> Image {
    let mut picture = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    let radius = (height as f32 * 0.1).clamp(3.0, 9.0);
    // How far a pixel is into a corner's square, along one side.
    let into = |at: u32, of: u32| (radius - (at.min(of - 1 - at) as f32 + 0.5)).max(0.0);
    for (at, pixel) in picture.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (at as u32 % width, at as u32 / width);
        let inside = (radius + 0.5 - into(x, width).hypot(into(y, height))).clamp(0.0, 1.0);
        let [red, green, blue] = colour(x, y);
        *pixel = Rgba8Pixel::new(red, green, blue, (inside * 255.0) as u8);
    }
    Image::from_rgba8(picture)
}

fn colour(colour: slint::Color) -> Colour {
    Colour([colour.red(), colour.green(), colour.blue()])
}

/// What an effect a device plays by itself gives each of so many points, `ms` after it began;
/// `None`: nobody knows. `turn`: how long one round lasts, in ms; 0: as usual.
pub fn on_keys(
    effect: &str,
    first: slint::Color,
    direction: &str,
    (across, down): (usize, usize),
    ms: u64,
    turn: u64,
) -> Option<Vec<[u8; 3]>> {
    let effect = match effect {
        "off" | "breathing" | "cycle" | "wave" | "starlight" | "rain" => effect,
        // Keys here and there, as somebody types.
        "reactive" | "ripple" => "starlight",
        _ => return None,
    };
    let mut paint = paint(effect, [colour(first), Colour::BLACK]);
    if turn > 0 {
        paint.period = turn as f32 / 1000.0;
    }
    if effect == "wave" {
        paint.angle = match direction {
            "left" => 180.0,
            "up" => 270.0,
            "down" => 90.0,
            _ => 0.0,
        };
        if direction == "outwards" {
            paint.kind = Kind::Circle;
        }
    }
    Some(paint.picture(across, down, ms as f32 / 1000.0))
}

fn paint(effect: &str, [first, second]: [Colour; 2]) -> Paint {
    if let Some(effect) = effect.strip_prefix("preset:").and_then(preset) {
        return of(&effect);
    }
    let own = |kind, colours: &[(f32, Colour)]| Paint {
        kind,
        stops: colours.iter().map(|&(at, Colour(colour))| (at, colour)).collect(),
        period: 4.0,
        angle: 0.0,
        reverse: false,
    };
    let usual = |motion| of(&usual(motion, None));
    match effect {
        "off" => own(Kind::Off, &[(0.0, first)]),
        "breathing" | "pulse" => own(Kind::Breathing, &[(0.0, first)]),
        "gradient" => own(Kind::Gradient, &[(0.0, first), (1.0, second)]),
        // Between two colours; `cycle`: every colour.
        "fade" => own(Kind::Fade, &[(0.0, first), (0.5, second)]),
        "cycle" => usual(Motion::Fade),
        "wave" => usual(Motion::Wave),
        "wave-two" => own(Kind::Wave, &[(0.0, first), (0.5, second)]),
        "wave-up" => Paint {
            angle: 270.0,
            ..usual(Motion::Wave)
        },
        "circle" => usual(Motion::Circle),
        "circle-in" => Paint {
            reverse: true,
            ..usual(Motion::Circle)
        },
        "spiral" => usual(Motion::Spiral),
        // Around the middle, without the arms of a spiral.
        "wheel" => Paint {
            kind: Kind::Wheel,
            ..usual(Motion::Spiral)
        },
        "comet" => Paint {
            period: 2.4,
            ..own(Kind::Comet, &[(0.0, first)])
        },
        "starlight" => own(Kind::Stars, &[(0.0, Colour::BLACK), (1.0, first)]),
        "spectrum" => usual(Motion::Spectrum),
        "mirror" => usual(Motion::Mirror),
        "fire" => usual(Motion::Fire),
        "smoke" => usual(Motion::Smoke),
        "storm" => usual(Motion::Storm),
        "fireworks" => usual(Motion::Fireworks),
        "bulbs" => usual(Motion::Bulbs),
        "scanner" => usual(Motion::Scanner),
        "reactive" => own(Kind::Key, &[(0.0, first)]),
        "glow" => own(Kind::Halo, &[(0.0, first)]),
        "line" => own(Kind::Row, &[(0.0, first)]),
        "ripple" => own(Kind::Ripple, &[(0.0, first)]),
        "rain" => own(Kind::Rain, &[(0.0, first)]),
        "snake" => own(Kind::Snake, &[(0.0, first)]),
        "flash" => own(Kind::Flash, &[(0.0, first)]),
        _ => own(Kind::Steady, &[(0.0, first)]),
    }
}

/// An effect of the engine, with its own colours and speed.
/// The picture of an effect that does not move.
pub fn still(effect: &Effect) -> Image {
    picture(&of(effect), 120, 54, Some(Duration::ZERO))
}

/// Still colours, side by side.
pub fn colours(colours: &[Colour]) -> Image {
    let last = colours.len().saturating_sub(1).max(1) as f32;
    let paint = Paint {
        kind: if colours.is_empty() { Kind::Off } else { Kind::Gradient },
        stops: (0u8..)
            .zip(colours)
            .map(|(at, &Colour(colour))| (f32::from(at) / last, colour))
            .collect(),
        period: 4.0,
        angle: 0.0,
        reverse: false,
    };
    picture(&paint, 120, 54, None)
}

fn of(effect: &Effect) -> Paint {
    let kind = match effect.motion {
        Motion::Gradient => Kind::Gradient,
        Motion::Breathing => Kind::Breathing,
        Motion::Fade => Kind::Fade,
        Motion::Wave => Kind::Wave,
        Motion::Circle => Kind::Circle,
        Motion::Spiral => Kind::Spiral,
        // Every colour at once: the keys themselves, as they light up.
        Motion::Stars if effect.stops.len() > 4 => Kind::Keys,
        Motion::Stars => Kind::Stars,
        Motion::Spectrum => Kind::Spectrum,
        Motion::Mirror | Motion::Clip => Kind::Mirror,
        Motion::Smoke => Kind::Smoke,
        Motion::Fire => Kind::Fire,
        Motion::Rain => Kind::Rain,
        Motion::Storm => Kind::Storm,
        Motion::Fireworks => Kind::Fireworks,
        Motion::Bulbs => Kind::Bulbs,
        Motion::Scanner => Kind::Scanner,
    };
    Paint {
        kind,
        stops: effect
            .stops
            .iter()
            .map(|stop| (f32::from(stop.at) / 100.0, stop.colour.0))
            .collect(),
        period: effect.period_ms as f32 / 1_000.0,
        angle: f32::from(effect.angle),
        reverse: effect.reverse,
    }
}

/// Where a picture begins, and stays while it is still: its best moment.
fn begins(paint: &Paint) -> f32 {
    match paint.kind {
        Kind::Breathing => paint.period / 2.0,
        Kind::Comet => paint.period * 0.62,
        Kind::Scanner => paint.period * 0.3,
        Kind::Flash => 0.0,
        Kind::Key => 0.2,
        Kind::Halo => 0.25,
        Kind::Row => 0.22,
        Kind::Ripple => 0.35,
        // Just as it strikes.
        Kind::Storm => 1.92,
        Kind::Fireworks => paint.period,
        _ => 1.3,
    }
}

/// `width` by `height` pixels of the screen, its corners round; `time`: since it moves.
fn picture(paint: &Paint, width: u32, height: u32, time: Option<Duration>) -> Image {
    if width == 0 || height == 0 {
        return Image::default();
    }
    let time = begins(paint) + time.unwrap_or_default().as_secs_f32();
    let pixels = paint.picture(width as usize, height as usize, time);
    rounded(width, height, |x, y| pixels[(y * width + x) as usize])
}

/// The effects some makers only number (`LogitechText.effect`), as near as their names tell; empty:
/// nothing to show.
fn numbered(value: i32) -> &'static str {
    match value {
        0 | 100 | 219 | 310 | 340 | 370 | 400 | 500 | 900 | 940 | 1000 => "off",
        1 | 101 | 206 | 311 | 320 | 341 | 371 | 401 | 501 | 901 | 1001 => "fixed",
        2
        | 102
        | 205
        | 312
        | 321
        | 342
        | 377
        | 405
        | 425
        | 502..=505
        | 902
        | 904
        | 946
        | 1002
        | 1016
        | 1023
        | 1029
        | 1047
        | 387 => "breathing",
        4 | 204 | 314 | 322 | 343 | 378 | 412 | 506..=508 | 942 | 1003 | 111 | 130 => "cycle",
        5
        | 7
        | 103
        | 201
        | 202
        | 303
        | 315
        | 324
        | 328
        | 344
        | 350
        | 352
        | 356
        | 380
        | 386
        | 388
        | 406
        | 407
        | 413
        | 415
        | 426
        | 427
        | 449
        | 509..=514
        | 905
        | 941
        | 1004
        | 1010
        | 1018
        | 1027
        | 1033
        | 113
        | 121
        | 133 => "wave",
        6 | 116 | 120 | 212 | 414 | 381 => "wave-up",
        8 | 9 | 218 | 355 | 379 | 383 | 416 | 417 | 1042 | 117 | 211 | 137 => "circle",
        349 => "circle-in",
        3 | 11 | 118 | 213 | 351 | 408..=411 | 419 | 1012 | 1020 | 135 | 138 => "spiral",
        10 | 12 | 13 | 106 | 115 | 203 | 382 | 418 | 420..=422 | 1011 | 1046 => "wheel",
        14 | 15 | 17 | 105 | 329 | 346 | 357 | 375 | 423 | 424 | 428 | 432 | 1007 | 1015 | 1031 | 132 => "rain",
        18 | 104 | 112 | 207 | 304 | 323 | 348 | 372 | 431 | 433 | 434 | 1005 | 139 => "reactive",
        19 | 20 | 209 | 435..=440 | 354 | 1014 | 1026 | 134 | 136 => "line",
        21 | 22 | 107 | 208 | 325 | 345 | 385 | 441..=444 | 1006 | 1017 | 1019 | 1021 => "ripple",
        108 | 119 | 210 | 215 | 326 | 374 | 446..=448 | 537..=542 | 1009 | 1037 | 1038 | 1044 => "starlight",
        110 | 347 | 515..=520 | 1008 | 1043 => "snake",
        305 | 358 | 1022 | 1028 | 1030 | 114 | 216 | 521..=523 | 131 => "comet",
        313 | 903 | 943 | 945 | 1024 | 1025 => "flash",
        525..=534 | 403 | 404 => "gradient",
        1032 => "fade",
        1041 => "wave-two",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLOURS: [Colour; 2] = [Colour([0xB0, 0x82, 0xF7]), Colour([0x00, 0xD2, 0xFF])];
    const ALL: [&str; 32] = [
        "breathing",
        "gradient",
        "fade",
        "cycle",
        "wave",
        "wave-two",
        "wave-up",
        "circle",
        "circle-in",
        "spiral",
        "wheel",
        "comet",
        "starlight",
        "spectrum",
        "mirror",
        "fire",
        "smoke",
        "storm",
        "fireworks",
        "bulbs",
        "scanner",
        "reactive",
        "glow",
        "line",
        "ripple",
        "rain",
        "snake",
        "flash",
        "preset:drain",
        "preset:alarm",
        "off",
        "fixed",
    ];

    /// What a tile shows `ms` after it began to move.
    fn shown(effect: &str, ms: u64) -> Vec<[u8; 3]> {
        let paint = paint(effect, COLOURS);
        paint.picture(75, 24, begins(&paint) + Duration::from_millis(ms).as_secs_f32())
    }

    #[test]
    fn a_still_tile_tells_its_effect_from_the_others() {
        let pictures: Vec<_> = ALL.iter().map(|effect| shown(effect, 0)).collect();
        for (index, picture) in pictures.iter().enumerate() {
            let light = picture.iter().flatten().copied().max().unwrap_or(0);
            assert!(ALL[index] == "off" || light > 0x90, "{} is dark: {light}", ALL[index]);
            assert!(
                !pictures[..index].contains(picture),
                "{} looks like another",
                ALL[index]
            );
        }
    }

    #[test]
    fn a_moving_tile_moves() {
        for effect in ALL {
            let moves = [400, 700, 1_000]
                .iter()
                .any(|&ms| shown(effect, ms) != shown(effect, 100));
            assert_eq!(moves, !matches!(effect, "off" | "fixed" | "gradient"), "{effect}");
        }
    }

    #[test]
    fn a_picture_shows_the_colours_it_is_given() {
        let red = [Colour([0xFF, 0x00, 0x00]), Colour([0x80, 0x00, 0x00])];
        for effect in ["breathing", "gradient", "fade", "wave-two", "fixed", "snake", "flash"] {
            let paint = paint(effect, red);
            let light = paint
                .picture(75, 24, begins(&paint))
                .iter()
                .fold([0_u32; 3], |sum, pixel| {
                    std::array::from_fn(|part| sum[part] + u32::from(pixel[part]))
                });
            assert!(
                light[0] > light[1] * 3 / 2 && light[0] > light[2] * 3 / 2,
                "{effect}: {light:?}"
            );
        }
    }

    #[test]
    fn numbered_effects_have_a_known_picture() {
        for value in 0..1_100 {
            let effect = numbered(value);
            assert!(
                matches!(effect, "" | "fixed") || paint(effect, COLOURS).kind != Kind::Steady,
                "{value}: {effect}"
            );
        }
    }

    /// What moving tiles cost: `cargo test --release -p rigsapp-gui tile_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measure"]
    fn tile_cost() {
        for effect in ALL {
            let paint = paint(effect, COLOURS);
            let start = std::time::Instant::now();
            for frame in 0..100 {
                std::hint::black_box(picture(&paint, 150, 48, Some(Duration::from_millis(frame * 50))));
            }
            println!("{effect}: {:.2} ms a picture", start.elapsed().as_secs_f64() * 10.0);
        }
    }
}
