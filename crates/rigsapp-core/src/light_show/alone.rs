//! The effects of a keyboard that has to play them by itself: a Fnatic STREAK blinks at each
//! picture it is sent (seen on a real one: still colours are steady, effects sent
//! picture by picture are not). Only with firmware 2: one with firmware 1, which describes a picture
//! in another way, is documented (leddy) as driven at 60 pictures a second. It knows a few
//! effects. The others get one that looks like them, or a still picture: its fade gives every
//! key the same colour at once, which is nothing like flames or a wave.

use super::{Colour, Echo, Effect, MAX_BRIGHTNESS, Motion, Reaction, Stop, usual};
use crate::onboard_profile::{MAX_COLOURS, OnboardDirection, OnboardEffect, OnboardLight, OnboardStyle};

/// The keyboard plays `effect` as Rigsapp would, at full brightness.
pub fn is_faithful(effect: &Effect) -> bool {
    match effect.motion {
        Motion::Gradient | Motion::Fade => true,
        Motion::Breathing => effect.stops.len() <= MAX_COLOURS / 2,
        Motion::Wave => is_rainbow(&effect.stops) && effect.angle % 90 == 0,
        _ => false,
    }
}

/// `effect` on every key as the keyboard plays it, or one of its own that looks like it; `None`:
/// a still picture is nearer, with the colour of each key. `dimmed`: a colour at `brightness`, which the
/// keyboard has no setting for.
pub fn nearest(effect: &Effect, brightness: u8, dimmed: impl Fn(Colour) -> Colour) -> Option<OnboardLight> {
    let mut light = OnboardLight {
        effect: OnboardEffect::Fade,
        style: OnboardStyle::Chosen,
        stops: effect.stops.clone(),
        speed: speed(usual(effect.motion, None).period_ms, effect.period_ms),
        direction: match (effect.angle + 45) / 90 % 4 {
            0 => OnboardDirection::Right,
            1 => OnboardDirection::Down,
            2 => OnboardDirection::Left,
            _ => OnboardDirection::Up,
        },
        on_release: false,
    };
    match effect.motion {
        Motion::Gradient | Motion::Clip => return None,
        // The colours of the screen: any.
        Motion::Mirror => light.stops = usual(Motion::Fade, None).stops,
        Motion::Breathing if effect.stops.len() > 1 => {
            // One colour after the other, through black.
            let shown = effect.stops.len().min(MAX_COLOURS / 2);
            let place = |turn: usize| (turn * 100 / (2 * shown)) as u8;
            light.stops = (0..shown)
                .flat_map(|turn| {
                    let colour = effect.stops[turn].colour;
                    [
                        Stop {
                            at: place(2 * turn),
                            colour: Colour::BLACK,
                        },
                        Stop {
                            at: place(2 * turn + 1),
                            colour,
                        },
                    ]
                })
                .collect();
        }
        Motion::Stars | Motion::Rain | Motion::Fireworks => {
            // Drops: the nearest it has to keys that light up at random. They fall on black: the
            // first colour, the background, is left out.
            let lit: Vec<_> = (effect.stops.iter().skip(1))
                .filter(|stop| stop.colour != Colour::BLACK)
                .collect();
            light.effect = OnboardEffect::Rain;
            light.direction = OnboardDirection::Down;
            match lit.as_slice() {
                [one, rest @ ..] if rest.is_empty() || !is_mixed(&effect.stops[1..]) => {
                    light.stops = vec![Stop {
                        at: 0,
                        colour: dimmed(one.colour),
                    }];
                    return Some(light);
                }
                // Its random colours cannot be dimmed either.
                [_, ..] if brightness >= MAX_BRIGHTNESS => {
                    light.style = OnboardStyle::Random;
                    return Some(light);
                }
                _ => return None,
            }
        }
        _ => {}
    }
    let turns = matches!(
        effect.motion,
        Motion::Wave | Motion::Circle | Motion::Spiral | Motion::Mirror
    );
    if turns && is_rainbow(&light.stops) && brightness >= MAX_BRIGHTNESS {
        // Its rainbow has no colours to dim.
        (light.effect, light.style) = (OnboardEffect::Wave, OnboardStyle::Rainbow);
        return Some(light);
    }
    match effect.motion {
        // Lit keys that move among dark ones: its wave of a single colour.
        Motion::Wave | Motion::Scanner => {
            light.effect = OnboardEffect::Wave;
            light.stops = vec![Stop {
                at: 0,
                colour: band(&effect.stops)?,
            }];
        }
        // The same colour on every key, for Rigsapp too. Without the PC's sound or screen, a
        // picture would be dark.
        Motion::Fade | Motion::Breathing | Motion::Spectrum | Motion::Mirror => {
            if light.stops.len() == 1 {
                if effect.motion == Motion::Fade {
                    return None;
                }
                light.effect = OnboardEffect::Pulse;
            }
        }
        _ => return None,
    }
    light.stops.truncate(MAX_COLOURS);
    for stop in &mut light.stops {
        stop.colour = dimmed(stop.colour);
    }
    Some(light)
}

/// What the keys do when they are pressed. The keyboard has nothing below it: the other keys
/// stay dark.
pub fn answer(reaction: Reaction, dimmed: impl Fn(Colour) -> Colour) -> OnboardLight {
    OnboardLight {
        effect: match reaction.echo {
            Echo::Fade => OnboardEffect::Reactive,
            Echo::Glow | Echo::Line | Echo::Ripple => OnboardEffect::Ripple,
        },
        stops: vec![Stop {
            at: 0,
            colour: dimmed(reaction.colour),
        }],
        speed: speed(600, reaction.lasts_ms),
        ..OnboardLight::default()
    }
}

/// How fast its speeds are is not documented: the usual one is taken for the middle of its
/// scale, four times faster for the end of it.
fn speed(usual_ms: u32, ms: u32) -> u8 {
    let faster = (f64::from(usual_ms) / f64::from(ms.max(1))).log2();
    (50.0 + 25.0 * faster).clamp(1.0, 100.0) as u8
}

/// The colour of `stops` when they are only that one, more or less bright, and the dark.
fn band(stops: &[Stop]) -> Option<Colour> {
    const DARK: u8 = 0x20;
    let brightest = |colour: Colour| colour.0.into_iter().max().unwrap_or(0);
    let (dark, lit): (Vec<Colour>, Vec<Colour>) =
        (stops.iter().map(|stop| stop.colour)).partition(|&colour| brightest(colour) < DARK);
    let main = lit.iter().copied().max_by_key(|&colour| brightest(colour))?;
    // Each channel, had both the same brightness.
    let alike = |colour: &Colour| {
        let part = |colour: Colour, at: usize| u32::from(colour.0[at]) * 255 / u32::from(brightest(colour));
        (0..3).all(|at| part(*colour, at).abs_diff(part(main, at)) < 0x30)
    };
    (!dark.is_empty() && lit.iter().all(alike)).then_some(main)
}

/// Red (0), green (1) or blue (2) stands out in one of the colours.
fn leads(stops: &[Stop], channel: usize) -> bool {
    stops.iter().any(|stop| {
        let mut rest = stop.colour.0.map(u16::from);
        let this = std::mem::take(&mut rest[channel]);
        rest.iter().all(|other| this > 2 * other)
    })
}

/// Colours of every kind, that random ones can stand for.
fn is_mixed(stops: &[Stop]) -> bool {
    (0..3).filter(|&channel| leads(stops, channel)).count() > 1
}

/// Red, green and blue each have their part, and nothing is dark.
fn is_rainbow(stops: &[Stop]) -> bool {
    (0..3).all(|channel| leads(stops, channel))
        && stops
            .iter()
            .all(|stop| stop.colour.0.iter().any(|&value| value >= 0x80))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::light_show::{PRESETS, Painted, SCENES};

    #[test]
    fn what_a_keyboard_plays_by_itself() {
        let faithful: Vec<_> = PRESETS.iter().filter(|preset| is_faithful(&preset.effect())).collect();
        assert!(faithful.iter().any(|preset| preset.id == "rainbow"));
        assert!(
            !faithful
                .iter()
                .any(|preset| ["drain", "disco", "mirror"].contains(&preset.id))
        );
        // What it plays instead is what it takes, at every brightness. Its fade, one colour for
        // every key, only stands for what gives them all the same.
        for preset in PRESETS {
            let effect = preset.effect();
            for brightness in 1..=MAX_BRIGHTNESS {
                if let Some(light) = nearest(&effect, brightness, |colour| colour) {
                    light.check().unwrap();
                    assert!(
                        light.effect != OnboardEffect::Fade
                            || matches!(
                                effect.motion,
                                Motion::Fade | Motion::Breathing | Motion::Spectrum | Motion::Mirror
                            ),
                        "{}",
                        preset.id
                    );
                }
            }
        }
    }

    /// A look keeps its lit and its dark keys: never one colour for all of them. It has no
    /// colour the user did not see either: its own ones only, or a true mix of them.
    #[test]
    fn no_look_becomes_a_single_colour() {
        let mut plays = Vec::new();
        for scene in SCENES {
            for brightness in 1..=MAX_BRIGHTNESS {
                let show = Painted::new(scene).show([("a", None)], 4_000, |colour| colour);
                let effect = &show.layers[0].effect;
                let light = nearest(effect, brightness, |colour| colour);
                let Some(light) = light else { continue };
                light.check().unwrap();
                assert!(
                    matches!(light.effect, OnboardEffect::Rain | OnboardEffect::Wave),
                    "{}",
                    scene.id
                );
                if brightness == MAX_BRIGHTNESS {
                    plays.push(scene.id);
                }
                if light.style == OnboardStyle::Chosen {
                    let own = |stop: &Stop| effect.stops.iter().any(|known| known.colour == stop.colour);
                    assert!(
                        light.stops.iter().all(|stop| stop.colour == Colour::BLACK || own(stop)),
                        "{}",
                        scene.id
                    );
                } else {
                    assert!(is_mixed(&effect.stops), "{}", scene.id);
                }
            }
            answer(scene.reaction(), |colour| colour).check().unwrap();
        }
        assert_eq!(
            plays,
            ["code", "blossom", "scan", "fireworks", "autumn", "snow", "hazard"]
        );
    }

    #[test]
    fn the_nearest_effect() {
        let nearest = |effect: &Effect, brightness| nearest(effect, brightness, |colour| colour).unwrap();
        let mut wave = usual(Motion::Wave, None);
        (wave.angle, wave.period_ms) = (180, wave.period_ms / 2);
        let light = nearest(&wave, MAX_BRIGHTNESS);
        assert_eq!(
            (light.effect, light.style),
            (OnboardEffect::Wave, OnboardStyle::Rainbow)
        );
        assert_eq!((light.speed, light.direction), (75, OnboardDirection::Left));
        assert_eq!(
            super::nearest(&wave, 1, |colour| colour),
            None,
            "its rainbow cannot be dimmed: a picture"
        );
        for motion in [Motion::Circle, Motion::Spiral, Motion::Mirror] {
            let light = nearest(&usual(motion, None), MAX_BRIGHTNESS);
            assert_eq!(
                (light.effect, light.style),
                (OnboardEffect::Wave, OnboardStyle::Rainbow)
            );
        }

        // Stars of one hue keep it; those of every colour are its random ones.
        let light = nearest(&usual(Motion::Stars, None), 3);
        assert_eq!((light.effect, light.style), (OnboardEffect::Rain, OnboardStyle::Chosen));
        let disco = PRESETS.iter().find(|preset| preset.id == "disco").unwrap().effect();
        let light = nearest(&disco, 3);
        assert_eq!((light.effect, light.style), (OnboardEffect::Rain, OnboardStyle::Random));
        // Rain keeps the colour of its drops, not the one behind them.
        let sky = [(0, [0, 0, 0x30]), (100, [0x40, 0x90, 0xFF])].map(|(at, colour)| Stop {
            at,
            colour: Colour(colour),
        });
        let light = nearest(&usual(Motion::Rain, Some(&sky)), 3);
        assert_eq!((light.effect, light.style), (OnboardEffect::Rain, OnboardStyle::Chosen));
        assert_eq!(light.stops.len(), 1);
        assert_eq!(light.stops[0].colour, sky[1].colour);
        let pressed = Reaction {
            echo: Echo::Fade,
            colour: Colour([0xFF; 3]),
            lasts_ms: 600,
        };
        let light = answer(pressed, |colour| colour);
        assert_eq!((light.effect, light.speed), (OnboardEffect::Reactive, 50));
        light.check().unwrap();

        let one = usual(Motion::Breathing, None);
        assert_eq!(nearest(&one, 3).effect, OnboardEffect::Pulse);
        let (red, blue) = (Colour([0xFF, 0, 0]), Colour([0, 0, 0xFF]));
        let two = [Stop { at: 0, colour: red }, Stop { at: 100, colour: blue }];
        let light = nearest(&usual(Motion::Breathing, Some(&two)), 3);
        assert_eq!(light.effect, OnboardEffect::Fade);
        let stops: Vec<_> = light.stops.iter().map(|stop| (stop.at, stop.colour)).collect();
        assert_eq!(stops, [(0, Colour::BLACK), (25, red), (50, Colour::BLACK), (75, blue)]);
    }
}
