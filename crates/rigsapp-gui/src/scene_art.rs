//! A ready-made light (`rigsapp_core::light_show::SCENES`), shown two ways: as a picture of what it
//! is about, one file each in `scenes/`, for the tiles of the gallery; and on a keyboard nobody has,
//! as many keys as there is room for, for the devices of the lights page.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use flate2::read::DeflateDecoder;
use rigsapp_core::light_show::senses::{self, Felt, feel};
use rigsapp_core::light_show::{Colour, Moment, Motion, Painted, Point, Press, SCENES, Stage, scene};
use slint::{ComponentHandle, Image, SharedString};

use crate::app_icon::Picture;
use crate::view::light;
use crate::{AppWindow, SceneArt};

// `PICTURES`: their names, in order, and what is in them, packed (build.rs).
include!(concat!(env!("OUT_DIR"), "/scenes.rs"));

/// Between two presses nobody makes.
const PRESS_EVERY: u64 = 620;

/// Looks whose picture is kept: the most a gallery shows.
const KEPT: usize = 100;

/// In pixels of the screen; `radius`: of the two corners at the top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Size {
    width: u32,
    height: u32,
    radius: u32,
}

thread_local! {
    /// By look: the size last asked for, and the picture there is until it is drawn.
    static DRAWN: RefCell<HashMap<String, (Size, Image)>> = RefCell::default();
}

/// The drawings follow a music and a screen that do not exist: only the service listens and looks.
fn invented(motion: Motion, ms: u64) -> Felt {
    let time = ms as f32 / 1000.0;
    match motion {
        Motion::Mirror => Felt {
            mirrored: Some(Arc::new(light::invented_screen(time))),
            ..Felt::default()
        },
        _ => Felt {
            sound: light::invented_sound(time),
            mirrored: None,
        },
    }
}

/// Each is drawn once, on a thread of its own: thirty of them would hold the window still.
pub fn connect(window: &AppWindow) {
    senses::come_from(invented);
    let (ask, asked) = mpsc::channel::<(String, Size)>();
    let weak = window.as_weak();
    // Fails only without its thread: the tiles keep their names alone then.
    let _ = std::thread::Builder::new().name("looks".into()).spawn(move || {
        while let Ok(first) = asked.recv() {
            // While the window is resized, only the last size of each counts.
            let mut wanted = vec![first];
            for (look, size) in asked.try_iter() {
                wanted.retain(|(known, _)| *known != look);
                wanted.push((look, size));
            }
            for (look, size) in wanted {
                let Some(picture) = draw(&look, size) else { continue };
                let told = weak.upgrade_in_event_loop(move |window| {
                    let drawn = DRAWN.with_borrow_mut(|drawn| match drawn.get_mut(&look) {
                        Some((asked, image)) if *asked == size => {
                            *image = Image::from_rgba8_premultiplied(picture);
                            true
                        }
                        _ => false,
                    });
                    if drawn {
                        let art = window.global::<SceneArt>();
                        art.set_drawn(art.get_drawn().wrapping_add(1));
                    }
                });
                if told.is_err() {
                    return;
                }
            }
        }
    });
    window
        .global::<SceneArt>()
        .on_picture(move |look: SharedString, width, height, radius, _| {
            let pixels = |pixels: i32| pixels.clamp(0, 1_000).unsigned_abs();
            let size = Size {
                width: pixels(width),
                height: pixels(height),
                radius: pixels(radius),
            };
            if size.width == 0 || size.height == 0 {
                return Image::default();
            }
            DRAWN.with_borrow_mut(|drawn| {
                if drawn.len() >= KEPT && !drawn.contains_key(look.as_str()) {
                    drawn.clear();
                }
                // Until the new one is there, the one it had, stretched.
                let (asked, image) = drawn
                    .entry(look.to_string())
                    .or_insert_with(|| (Size { width: 0, ..size }, Image::default()));
                if *asked != size {
                    *asked = size;
                    // The pictures of the tests are taken at once.
                    if cfg!(test) {
                        *image = draw(&look, size)
                            .map(Image::from_rgba8_premultiplied)
                            .unwrap_or_default();
                    } else {
                        let _ = ask.send((look.into(), size));
                    }
                }
                image.clone()
            })
        });
}

/// Its picture, in its colours, cut to fill its size.
fn draw(look: &str, size: Size) -> Option<Picture> {
    let painted = asked(look)?;
    let svg = drawing(painted.scene().id)?;
    let head = format!(
        "<svg width=\"{}\" height=\"{}\" preserveAspectRatio=\"xMidYMid slice\" ",
        size.width, size.height
    );
    let sized = coloured(&svg, painted.colours()).replacen("<svg ", &head, 1);
    let mut picture = Image::load_from_svg_data(sized.as_bytes())
        .ok()?
        .to_rgba8_premultiplied()?;
    round_top(&mut picture, size.radius);
    Some(picture)
}

fn drawing(id: &str) -> Option<String> {
    let at = PICTURES.binary_search_by_key(&id, |(name, _)| name).ok()?;
    let mut svg = String::new();
    DeflateDecoder::new(PICTURES[at].1).read_to_string(&mut svg).ok()?;
    Some(svg)
}

/// `{n}` in the drawing is the look's colour number n.
fn coloured(svg: &str, colours: &[Colour]) -> String {
    let mut parts = svg.split('{');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (place, rest) = part.split_once('}').unwrap_or((part, ""));
        let Colour([red, green, blue]) = place
            .parse()
            .ok()
            .and_then(|place: usize| colours.get(place))
            .copied()
            .unwrap_or_default();
        out += &format!("#{red:02x}{green:02x}{blue:02x}{rest}");
    }
    out
}

/// The tile under it is round there, and the software renderer only cuts straight.
fn round_top(picture: &mut Picture, radius: u32) {
    let (width, radius) = (picture.width() as usize, radius.min(picture.width() / 2) as usize);
    let pixels = picture.make_mut_slice();
    for row in 0..radius.min(pixels.len() / width.max(1)) {
        for column in 0..radius {
            let far = |at: usize| radius as f32 - at as f32 - 0.5;
            let inside = (radius as f32 + 0.5 - far(row).hypot(far(column))).clamp(0.0, 1.0);
            for pixel in [row * width + column, row * width + width - 1 - column] {
                for part in [
                    &mut pixels[pixel].r,
                    &mut pixels[pixel].g,
                    &mut pixels[pixel].b,
                    &mut pixels[pixel].a,
                ] {
                    *part = (f32::from(*part) * inside) as u8;
                }
            }
        }
    }
}

/// What a tile is asked for: `scene:<id>`, or `scene:<Painted, in JSON>` for
/// one the user changed.
pub fn asked(effect: &str) -> Option<Painted> {
    let asked = effect.strip_prefix("scene:")?;
    match scene(asked) {
        Some(scene) => Some(Painted::new(scene)),
        None => serde_json::from_str(asked).ok(),
    }
}

/// The name `asked` takes for it.
pub fn name(painted: &Painted) -> String {
    let own = SCENES
        .iter()
        .find(|scene| **scene == *painted.scene() && Painted::new(scene) == *painted);
    match own {
        Some(scene) => format!("scene:{}", scene.id),
        None => format!("scene:{}", serde_json::to_string(painted).unwrap_or_default()),
    }
}

/// The key at a place of the picture, and its group in the device base.
fn key(column: usize, row: usize, columns: usize, rows: usize) -> (&'static str, Option<&'static str>) {
    // As a keyboard without a numeric pad: its last keys are the arrows, under six others.
    let beside = columns * 5 / 6;
    let line = row * 6 / rows.max(1);
    if column >= beside {
        return if line >= 4 {
            ("", Some("arrows"))
        } else if row == 0 {
            ("", Some("function"))
        } else {
            ("", Some("navigation"))
        };
    }
    let first = 1 + usize::from(columns >= 18);
    let upper = (rows - 1) / 2;
    match line {
        0 if column == 0 => ("esc", Some("function")),
        0 => ("", Some("function")),
        _ if row + 1 == rows && (columns / 5..columns * 3 / 5).contains(&column) => ("space", None),
        _ if row + 1 == rows => ("", Some("modifiers")),
        _ if row == upper && column == first + 1 => ("z", Some("letters")),
        _ if row == upper + 1 && column == first => ("q", Some("letters")),
        _ if row == upper + 1 && column == first + 1 => ("s", Some("letters")),
        _ if row == upper + 1 && column == first + 2 => ("d", Some("letters")),
        _ if row == 1 => ("", Some("numbers")),
        _ if column == 0 => ("", Some("modifiers")),
        _ => ("", Some("letters")),
    }
}

/// Which keys are pressed at `time`: here and there, as one types.
fn presses(time: Duration, lasts_ms: u32, columns: usize, rows: usize) -> Vec<Press> {
    let now = time.as_millis() as u64;
    let last = now / PRESS_EVERY;
    let first = last.saturating_sub(u64::from(lasts_ms) / PRESS_EVERY);
    (first..=last)
        .map(|turn| {
            // Far from the one before, never twice the same way.
            let across = (turn as f32 * 0.618 + 0.35).fract() * 0.72 + 0.06;
            let down = (turn as f32 * 0.414 + 0.45).fract() * 0.7 + 0.2;
            Press {
                key: (rows as f32 * down) as usize * columns + (columns as f32 * across) as usize,
                age: Duration::from_millis(now - turn * PRESS_EVERY),
            }
        })
        .collect()
}

/// Its keys, row by row, `time` after the lights began, one round in `period_ms`.
pub fn keyboard(
    painted: &Painted,
    period_ms: u32,
    (columns, rows): (usize, usize),
    time: Duration,
    dim: impl Fn(Colour) -> Colour,
) -> Vec<Colour> {
    let presses = painted
        .press
        .map(|reaction| presses(time, reaction.lasts_ms, columns, rows));
    let presses = presses.as_deref().unwrap_or_default();
    frame(painted, period_ms, (columns, rows), time, presses, dim)
}

fn frame(
    painted: &Painted,
    period_ms: u32,
    (columns, rows): (usize, usize),
    time: Duration,
    presses: &[Press],
    dim: impl Fn(Colour) -> Colour,
) -> Vec<Colour> {
    let keys = || (0..columns * rows).map(|at| (at, key(at % columns, at / columns, columns, rows)));
    // Each key has a name of its own, but those the scenes know.
    let names: Vec<String> = keys()
        .map(|(at, (name, _))| {
            if name.is_empty() {
                format!("k{at}")
            } else {
                name.to_owned()
            }
        })
        .collect();
    let groups = keys().map(|(_, (_, group))| group);
    let show = painted.show(names.iter().map(String::as_str).zip(groups), period_ms, dim);
    let place = |at: usize| Point {
        x: (at % columns) as f32,
        y: (at / columns) as f32,
    };
    let stage = Stage::new(
        names
            .iter()
            .enumerate()
            .map(|(at, name)| (name.as_str(), place(at), Colour::BLACK)),
        &show,
    );
    let felt = feel(painted.scene().ground().motion, time.as_millis() as u64);
    stage.frame(&Moment {
        time,
        presses,
        sound: felt.sound,
        mirrored: felt.mirrored.as_ref().map(|colours| colours.as_slice()),
        ..Moment::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_scene_is_asked_for_as_it_is() {
        let mut painted = Painted::new(&SCENES[0]);
        assert_eq!(name(&painted), "scene:red-night");
        assert_eq!(asked(&name(&painted)), Some(painted));
        painted.set_colour(1, Colour([1, 2, 3]));
        painted.press = None;
        assert_eq!(asked(&name(&painted)), Some(painted));
        assert_eq!((asked("wave"), asked("scene:nothing")), (None, None));
    }

    #[test]
    fn every_look_has_its_picture_in_its_colours() {
        assert_eq!(PICTURES.len(), SCENES.len());
        for scene in SCENES {
            let svg = drawing(scene.id).unwrap_or_else(|| panic!("no picture of {}", scene.id));
            let mut painted = Painted::new(scene);
            for place in 0..painted.colours().len() {
                assert!(svg.contains(&format!("{{{place}}}")), "{}: colour {place}", scene.id);
            }
            let past = format!("{{{}}}", painted.colours().len());
            assert!(!svg.contains(&past), "{}: {past}", scene.id);
            let drawn = |painted: &Painted| {
                let size = Size {
                    width: 60,
                    height: 40,
                    radius: 4,
                };
                draw(&name(painted), size).unwrap_or_else(|| panic!("{} cannot be drawn", scene.id))
            };
            let own = drawn(&painted);
            assert_eq!((own.width(), own.height()), (60, 40), "{}", scene.id);
            assert_eq!((own.as_slice()[0].a, own.as_slice()[30].a), (0, 255), "{}", scene.id);
            for place in 0..painted.colours().len() {
                painted.set_colour(place, Colour([90, 200, 30]));
            }
            assert_ne!(own.as_slice(), drawn(&painted).as_slice(), "{}", scene.id);
        }
    }

    #[test]
    fn a_small_keyboard_has_every_key_the_scenes_set_apart() {
        for (columns, rows) in [(24, 6), (18, 4), (17, 4), (14, 4)] {
            let keys: Vec<_> = (0..columns * rows)
                .map(|at| key(at % columns, at / columns, columns, rows))
                .collect();
            for name in ["esc", "space", "z", "q", "s", "d"] {
                assert!(keys.iter().any(|key| key.0 == name), "{name}, {columns} x {rows}");
            }
            for group in ["function", "numbers", "letters", "navigation", "arrows"] {
                assert!(
                    keys.iter().any(|key| key.1 == Some(group)),
                    "{group}, {columns} x {rows}"
                );
            }
        }
    }

    #[test]
    fn a_pressed_key_stands_out() {
        let painted = Painted::new(scene("red-night").unwrap());
        let mut quiet = painted;
        quiet.press = None;
        let at = |painted| keyboard(painted, 2_600, (24, 6), Duration::from_millis(1_250), |colour| colour);
        let (pressed, quiet) = (at(&painted), at(&quiet));
        let lit = pressed.iter().zip(&quiet).filter(|(one, other)| one != other).count();
        assert!((1..=3).contains(&lit), "{lit} keys");
        assert!(pressed.iter().any(|Colour(parts)| parts.iter().all(|&part| part > 200)));
    }
}
