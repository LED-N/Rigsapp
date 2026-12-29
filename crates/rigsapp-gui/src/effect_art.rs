//! What a lighting effect does, played in its tile (`EffectPicture` in `ui/parts.slint`) on a few
//! keys, with the engine that lights a real keyboard. A still tile shows its effect at a glance;
//! the one chosen, and the one under the mouse, move.

use std::time::Duration;

use rigsapp_core::light_show::{
    Colour, Echo, Effect, Moment, Motion, Point, Press, Reaction, Show, Sound, Stage, Stop, preset, usual,
};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::view::light::{invented_screen, invented_sound};
use crate::{AppWindow, EffectArt};

/// A key without light, still a key.
const UNLIT: [u8; 3] = [0x25, 0x28, 0x2C];
/// Where a still picture stops the effects that travel.
const STILL: Duration = Duration::from_millis(1_300);
/// A press every so often, for the effects that answer one.
const PRESS_EVERY: Duration = Duration::from_millis(1_200);

pub fn connect(window: &AppWindow) {
    window
        .global::<EffectArt>()
        .on_picture(|effect, first, second, width, height, columns, rows, time| {
            let grid = Grid {
                columns: columns.clamp(1, 80).unsigned_abs() as usize,
                rows: rows.clamp(1, 20).unsigned_abs() as usize,
            };
            let time = u64::try_from(time).ok().map(Duration::from_millis);
            let colours = grid.colours(&effect, [colour(first), colour(second)], time);
            grid.picture(
                &colours,
                width.clamp(0, 2_000).unsigned_abs(),
                height.clamp(0, 400).unsigned_abs(),
            )
        });
    window.global::<EffectArt>().on_numbered(|value| numbered(value).into());
}

fn colour(colour: slint::Color) -> Colour {
    Colour([colour.red(), colour.green(), colour.blue()])
}

/// What an effect does to the keys.
enum Play {
    Motion(Effect),
    Echo(Echo, Colour),
    Rain(Colour),
    Snake(Colour),
    Flash(Colour),
    Still(Colour),
}

fn play(effect: &str, [first, second]: [Colour; 2]) -> Play {
    let motion = |motion| Play::Motion(usual(motion, None));
    let of = |motion, colours: &[(u8, Colour)]| {
        let stops: Vec<Stop> = colours.iter().map(|&(at, colour)| Stop { at, colour }).collect();
        usual(motion, Some(&stops))
    };
    if let Some(id) = effect.strip_prefix("preset:") {
        return preset(id).map_or(Play::Still(first), Play::Motion);
    }
    match effect {
        "off" => Play::Still(Colour::BLACK),
        "breathing" | "pulse" => Play::Motion(of(Motion::Breathing, &[(0, first)])),
        "gradient" => Play::Motion(of(Motion::Gradient, &[(0, first), (100, second)])),
        // Between two colours; `cycle`: every colour.
        "fade" => Play::Motion(of(Motion::Fade, &[(0, first), (50, second)])),
        "cycle" => motion(Motion::Fade),
        "wave" => motion(Motion::Wave),
        "wave-two" => Play::Motion(of(Motion::Wave, &[(0, first), (50, second)])),
        "wave-up" => Play::Motion(Effect {
            angle: 270,
            size: 40,
            ..usual(Motion::Wave, None)
        }),
        "circle" => motion(Motion::Circle),
        "circle-in" => Play::Motion(Effect {
            reverse: true,
            ..usual(Motion::Circle, None)
        }),
        "spiral" => motion(Motion::Spiral),
        // Around the middle, without the arms of a spiral.
        "wheel" => Play::Motion(Effect {
            size: 400,
            ..usual(Motion::Spiral, None)
        }),
        "comet" => Play::Motion(of(
            Motion::Wave,
            &[
                (0, Colour::BLACK),
                (55, Colour::BLACK),
                (88, first),
                (92, Colour::BLACK),
            ],
        )),
        "starlight" => Play::Motion(of(Motion::Stars, &[(0, Colour::BLACK), (100, first)])),
        "spectrum" => motion(Motion::Spectrum),
        "mirror" => motion(Motion::Mirror),
        "reactive" => Play::Echo(Echo::Fade, first),
        "line" => Play::Echo(Echo::Line, first),
        "ripple" => Play::Echo(Echo::Ripple, first),
        "rain" => Play::Rain(first),
        "snake" => Play::Snake(first),
        "flash" => Play::Flash(first),
        _ => Play::Still(first),
    }
}

struct Grid {
    columns: usize,
    rows: usize,
}

impl Grid {
    fn len(&self) -> usize {
        self.columns * self.rows
    }

    /// The colour of each key; `time`: since the tile moves, `None` for a still one.
    fn colours(&self, effect: &str, colours: [Colour; 2], time: Option<Duration>) -> Vec<Colour> {
        let seconds = time.unwrap_or(STILL).as_secs_f32();
        match play(effect, colours) {
            Play::Still(colour) => vec![colour; self.len()],
            // Every key together: a still picture shows one round of it from left to right.
            Play::Motion(effect) if time.is_none() && matches!(effect.motion, Motion::Breathing | Motion::Fade) => {
                self.round(&effect)
            }
            // A tile that starts to move starts lit.
            Play::Motion(effect) if effect.motion == Motion::Breathing => {
                let lit = Duration::from_millis(u64::from(effect.period_ms) / 2);
                self.motion(effect, time.unwrap_or(STILL) + lit)
            }
            Play::Motion(effect) => self.motion(effect, time.unwrap_or(STILL)),
            Play::Echo(echo, colour) => self.echo(echo, colour, time),
            Play::Rain(colour) => self.each(|column, row| {
                // Each column has its own delay; a drop has a tail of light behind it.
                let start = (column as f32 * 0.618).fract() * 1.7;
                let drop = ((seconds * 0.8 + start) % 1.7) * (self.rows as f32 + 2.0);
                let behind = drop - row as f32;
                fade(colour, if behind < 0.0 { 0.0 } else { 1.0 - behind / 3.0 })
            }),
            Play::Snake(colour) => self.each(|column, row| {
                let along = if row % 2 == 0 {
                    column
                } else {
                    self.columns - 1 - column
                };
                let place = row * self.columns + along;
                let head = (seconds * 22.0) as usize % self.len();
                let behind = (head + self.len() - place) % self.len();
                fade(colour, 1.0 - behind as f32 / 9.0)
            }),
            Play::Flash(colour) => {
                let on = time.is_none() || seconds.fract() < 0.5;
                self.each(|column, _| {
                    let lit = if time.is_none() {
                        (column * 6 / self.columns).is_multiple_of(2)
                    } else {
                        on
                    };
                    if lit { colour } else { Colour::BLACK }
                })
            }
        }
    }

    fn each(&self, colour: impl Fn(usize, usize) -> Colour) -> Vec<Colour> {
        (0..self.len())
            .map(|key| colour(key % self.columns, key / self.columns))
            .collect()
    }

    fn stage(&self, show: &Show) -> Stage {
        let point = |key: usize| Point {
            x: (key % self.columns) as f32,
            y: (key / self.columns) as f32,
        };
        // One name for all: they all do the same.
        Stage::new((0..self.len()).map(|key| (EVERY, point(key), Colour::BLACK)), show)
    }

    fn round(&self, effect: &Effect) -> Vec<Colour> {
        let one = Grid { columns: 1, rows: 1 };
        // Breathing takes a round for each colour.
        let rounds = if effect.motion == Motion::Breathing {
            effect.stops.len()
        } else {
            1
        };
        let whole = Duration::from_millis(u64::from(effect.period_ms)) * u32::try_from(rounds).unwrap_or(1);
        let stage = one.stage(&every(effect.clone()));
        let line: Vec<Colour> = (0..self.columns)
            .map(|column| {
                let time = whole.mul_f32((column as f32 + 0.5) / self.columns as f32);
                stage.frame(&moment(time, &[], None))[0]
            })
            .collect();
        self.each(|column, _| line[column])
    }

    fn motion(&self, effect: Effect, time: Duration) -> Vec<Colour> {
        let screen = (effect.motion == Motion::Mirror).then(|| invented_screen(time.as_secs_f32()));
        let sound = effect.motion == Motion::Spectrum;
        let stage = self.stage(&every(effect));
        stage.frame(&Moment {
            sound: if sound {
                invented_sound(time.as_secs_f32())
            } else {
                Sound::default()
            },
            ..moment(time, &[], screen.as_deref())
        })
    }

    fn echo(&self, echo: Echo, colour: Colour, time: Option<Duration>) -> Vec<Colour> {
        let lasts_ms = 1_100;
        let stage = self.stage(&Show {
            reaction: Some(Reaction { echo, colour, lasts_ms }),
            ..Show::default()
        });
        let press = |turn: u128, age: Duration| Press {
            key: (usize::try_from(turn).unwrap_or(0) * 37 + self.len() / 2) % self.len(),
            age,
        };
        let presses = match time {
            Some(time) => {
                let every = PRESS_EVERY.as_millis();
                vec![press(
                    time.as_millis() / every,
                    Duration::from_millis((time.as_millis() % every) as u64),
                )]
            }
            // One key is one key: several of them, to be seen.
            None if echo == Echo::Fade => (0..5)
                .map(|turn| press(turn, Duration::from_millis(60 * turn as u64)))
                .collect(),
            None => vec![Press {
                key: self.rows / 2 * self.columns + self.columns / 2,
                age: Duration::from_millis(330),
            }],
        };
        stage.frame(&moment(time.unwrap_or(STILL), &presses, None))
    }

    /// Every key, a little apart from the next, `width` by `height` pixels of the screen in all.
    fn picture(&self, colours: &[Colour], width: u32, height: u32) -> Image {
        if width == 0 || height == 0 {
            return Image::default();
        }
        let mut picture = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
        let gap = (height as usize / self.rows / 6).max(1);
        // The key at a pixel, or none between two keys.
        let at = |pixel: usize, pixels: usize, count: usize| {
            let key = pixel * count / pixels;
            let end = ((key + 1) * pixels).div_ceil(count);
            (key + 1 == count || pixel + gap < end).then_some(key)
        };
        let columns: Vec<Option<usize>> = (0..width as usize)
            .map(|x| at(x, width as usize, self.columns))
            .collect();
        for (y, line) in picture.make_mut_slice().chunks_exact_mut(width as usize).enumerate() {
            let Some(row) = at(y, height as usize, self.rows) else {
                continue;
            };
            for (pixel, column) in line.iter_mut().zip(&columns) {
                if let Some(column) = column {
                    let Colour(light) = colours[row * self.columns + column];
                    let [red, green, blue] = std::array::from_fn(|part| light[part].max(UNLIT[part]));
                    *pixel = Rgba8Pixel::new(red, green, blue, 0xFF);
                }
            }
        }
        Image::from_rgba8(picture)
    }
}

const EVERY: &str = "every";

fn every(effect: Effect) -> Show {
    let mut show = Show::default();
    show.set_effect(&[EVERY.to_owned()], Some(effect));
    show
}

fn moment<'a>(time: Duration, presses: &'a [Press], mirrored: Option<&'a [Colour]>) -> Moment<'a> {
    Moment {
        time,
        presses,
        idle: false,
        sound: Sound::default(),
        mirrored,
        game: None,
    }
}

fn fade(colour: Colour, light: f32) -> Colour {
    Colour::BLACK.toward(colour, light.clamp(0.0, 1.0))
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

    const GRID: Grid = Grid { columns: 16, rows: 4 };
    const COLOURS: [Colour; 2] = [Colour([0xB0, 0x82, 0xF7]), Colour([0x00, 0xD2, 0xFF])];
    const ALL: [&str; 24] = [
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
        "reactive",
        "line",
        "ripple",
        "rain",
        "snake",
        "flash",
        "preset:drain",
        "preset:alarm",
        "fixed",
    ];

    #[test]
    fn a_still_tile_tells_its_effect_from_the_others() {
        let pictures: Vec<_> = ALL.iter().map(|effect| GRID.colours(effect, COLOURS, None)).collect();
        for (index, picture) in pictures.iter().enumerate() {
            assert_eq!(picture.len(), GRID.len());
            assert!(
                picture.iter().any(|&colour| colour != Colour::BLACK),
                "{} is dark",
                ALL[index]
            );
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
            let at = |ms| GRID.colours(effect, COLOURS, Some(Duration::from_millis(ms)));
            let moves = [400, 700, 1_000].iter().any(|&ms| at(ms) != at(100));
            assert_eq!(moves, !matches!(effect, "fixed" | "gradient"), "{effect}");
        }
    }

    #[test]
    fn numbered_effects_have_a_known_picture() {
        for value in 0..1_100 {
            let effect = numbered(value);
            assert!(
                matches!(effect, "" | "off" | "fixed")
                    || matches!(
                        play(effect, COLOURS),
                        Play::Motion(_) | Play::Echo(..) | Play::Rain(_) | Play::Snake(_) | Play::Flash(_)
                    ),
                "{value}: {effect}"
            );
        }
    }

    /// What a moving tile costs: `cargo test --release -p rigsapp-gui tile_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measure"]
    fn tile_cost() {
        let grid = Grid { columns: 18, rows: 5 };
        let start = std::time::Instant::now();
        for frame in 0..1_000 {
            let colours = grid.colours("spiral", COLOURS, Some(Duration::from_millis(frame * 80)));
            std::hint::black_box(grid.picture(&colours, 150, 45));
        }
        println!("{:.3} ms a picture", start.elapsed().as_secs_f64());
    }
}
