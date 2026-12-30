use super::*;

const RED: Colour = Colour([255, 0, 0]);
const BLUE: Colour = Colour([0, 0, 255]);

/// Two rows of eleven keys, a unit apart: "k0" to "k21".
fn stage(show: &Show, still: Colour) -> Stage {
    let ids: Vec<String> = (0..22).map(|key| format!("k{key}")).collect();
    let keys = ids.iter().enumerate().map(|(key, id)| {
        let point = Point {
            x: (key % 11) as f32,
            y: (key / 11) as f32,
        };
        (id.as_str(), point, still)
    });
    Stage::new(keys, show)
}

fn all() -> Vec<String> {
    (0..22).map(|key| format!("k{key}")).collect()
}

fn two(motion: Motion) -> Effect {
    Effect {
        motion,
        stops: vec![Stop { at: 0, colour: RED }, Stop { at: 100, colour: BLUE }],
        period_ms: 1_000,
        angle: 0,
        size: 100,
        reverse: false,
        film: None,
    }
}

fn on_all(effect: Effect) -> Show {
    let mut show = Show::default();
    show.set_effect(&all(), Some(effect));
    show
}

fn at(time: u64, presses: &[Press], idle: bool) -> Moment<'_> {
    Moment {
        time: ms(time),
        presses,
        idle,
        ..Moment::default()
    }
}

const fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

#[test]
fn colours_are_written_as_hexadecimal() {
    assert_eq!("#fc4C02".parse(), Ok(Colour([0xFC, 0x4C, 2])));
    assert_eq!(Colour([1, 0xAB, 0]).to_string(), "01AB00");
    for wrong in ["", "12345", "GG0000", "12345é"] {
        assert!(wrong.parse::<Colour>().is_err());
    }
}

#[test]
fn a_gradient_is_still_and_goes_from_end_to_end() {
    let show = on_all(two(Motion::Gradient));
    let stage = stage(&show, Colour::BLACK);
    assert!(!stage.moves(false));
    let frame = stage.frame(&at(0, &[], false));
    assert_eq!((frame[0], frame[10]), (RED, BLUE));
    assert_eq!(frame[5], Colour([128, 0, 128]));
    assert_eq!(frame, stage.frame(&at(700, &[], false)));

    // Down: the rows differ, the keys of a row do not.
    let mut down = two(Motion::Gradient);
    down.angle = 90;
    let frame = self::stage(&on_all(down), Colour::BLACK).frame(&at(0, &[], false));
    assert_eq!((frame[0], frame[10], frame[11], frame[21]), (RED, RED, BLUE, BLUE));
}

#[test]
fn a_wave_travels_and_comes_back_after_its_period() {
    let effect = Effect {
        stops: vec![Stop { at: 0, colour: RED }, Stop { at: 50, colour: BLUE }],
        ..two(Motion::Wave)
    };
    let stage = stage(&on_all(effect), Colour::BLACK);
    assert!(stage.moves(false));
    let start = stage.frame(&at(0, &[], false));
    assert_eq!(start[5], RED);
    let later = stage.frame(&at(100, &[], false));
    assert_eq!(later[6], start[5], "one key to the right after a tenth");
    assert_eq!(later[1], start[0]);
    assert_eq!(stage.frame(&at(1_000, &[], false)), start);
}

#[test]
fn breathing_goes_dark_between_two_colours() {
    let stage = stage(&on_all(two(Motion::Breathing)), Colour::BLACK);
    let key = |time| stage.frame(&at(time, &[], false))[3];
    let black = Colour::BLACK;
    assert_eq!([key(0), key(500), key(1_000), key(1_500)], [black, RED, black, BLUE]);
    assert_eq!(key(2_500), RED);
}

#[test]
fn circles_and_spirals_go_both_ways() {
    let mut effect = Effect {
        stops: vec![Stop { at: 0, colour: RED }, Stop { at: 50, colour: BLUE }],
        ..two(Motion::Circle)
    };
    let out = stage(&on_all(effect.clone()), Colour::BLACK).frame(&at(200, &[], false));
    assert_eq!(out[0], out[10], "the same distance from the middle");
    effect.reverse = true;
    let back = stage(&on_all(effect.clone()), Colour::BLACK).frame(&at(800, &[], false));
    assert_eq!(out, back, "the other way, from the end");
    effect.motion = Motion::Spiral;
    let spiral = stage(&on_all(effect), Colour::BLACK).frame(&at(0, &[], false));
    assert_ne!(spiral[0], spiral[10]);
}

#[test]
fn stars_shine_on_some_keys_only() {
    let mut effect = two(Motion::Stars);
    effect.size = 30;
    let stage = stage(&on_all(effect), Colour::BLACK);
    let mut lit = 0;
    for time in (0..20_000).step_by(100) {
        lit += stage
            .frame(&at(time, &[], false))
            .iter()
            .filter(|&&colour| colour != RED)
            .count();
    }
    let share = lit as f32 / (200.0 * 22.0);
    assert!((0.2..0.4).contains(&share), "{share}");
}

#[test]
fn each_key_has_one_effect_at_most() {
    let mut show = on_all(two(Motion::Wave));
    let some = vec!["k1".to_owned(), "k2".to_owned()];
    show.set_effect(&some, Some(two(Motion::Fade)));
    assert_eq!(show.layers.len(), 2);
    assert_eq!(show.effect_of("k1").unwrap().motion, Motion::Fade);
    assert_eq!(show.effect_of("k3").unwrap().motion, Motion::Wave);
    assert!(show.check(|_| true).is_ok());
    assert!(show.check(|key| key != "k3").is_err());

    // The same effect again: in the same group.
    show.set_effect(&some, Some(two(Motion::Wave)));
    assert_eq!(show.layers.len(), 1);

    let mut light = Light {
        brightness: 3,
        show,
        ..Light::default()
    };
    light.set_colour(&some, BLUE);
    assert_eq!(light.show.effect_of("k1"), None);
    let frame = stage(&light.show, BLUE).frame(&at(0, &[], false));
    assert_eq!(frame[1], BLUE);
    light.set_colour(&all(), BLUE);
    assert!(light.show.is_empty());
}

#[test]
fn a_press_lights_its_key_its_row_or_a_ring() {
    let react = |echo| Show {
        reaction: Some(Reaction {
            echo,
            colour: RED,
            lasts_ms: 1_000,
        }),
        ..Show::default()
    };
    let press = |age| [Press { key: 5, age: ms(age) }];
    let lit = |stage: &Stage, age| -> Vec<usize> {
        stage
            .frame(&at(0, &press(age), false))
            .iter()
            .enumerate()
            .filter(|(_, colour)| **colour != Colour::BLACK)
            .map(|(key, _)| key)
            .collect()
    };

    let fade = stage(&react(Echo::Fade), Colour::BLACK);
    assert!(!fade.moves(false), "nothing to send between presses");
    assert_eq!(fade.frame(&at(0, &press(0), false))[5], RED);
    assert_eq!(fade.frame(&at(0, &press(500), false))[5], Colour([128, 0, 0]));
    assert_eq!(lit(&fade, 500), [5]);
    assert!(lit(&fade, 1_000).is_empty());

    let line = stage(&react(Echo::Line), Colour::BLACK);
    let row = lit(&line, 300);
    assert!(
        row.contains(&2) && row.contains(&8) && row.iter().all(|&key| key < 11),
        "{row:?}"
    );

    let ripple = stage(&react(Echo::Ripple), Colour::BLACK);
    let ring = lit(&ripple, 500);
    assert!(ring.contains(&2) && ring.contains(&8) && ring.contains(&13), "{ring:?}");
    assert!(!ring.contains(&5), "the middle is out again");
}

#[test]
fn presses_are_forgotten_once_out() {
    let reaction = Some(Reaction {
        echo: Echo::Fade,
        colour: RED,
        lasts_ms: 200,
    });
    let mut presses = Presses::default();
    for key in 0..MAX_PRESSES + 3 {
        presses.add(key, ms(0));
    }
    assert_eq!(presses.at(ms(100), reaction).len(), MAX_PRESSES);
    assert!(presses.at(ms(200), reaction).is_empty());
    assert!(presses.is_empty());
    presses.add(1, ms(300));
    assert!(presses.at(ms(300), None).is_empty(), "no reaction, nothing kept");
}

#[test]
fn the_idle_lighting_takes_every_key() {
    let mut show = on_all(two(Motion::Wave));
    show.idle = Some(Idle {
        after_s: 60,
        effect: None,
    });
    let stage = stage(&show, BLUE);
    assert!(stage.moves(false) && !stage.moves(true));
    assert!(
        stage
            .frame(&at(0, &[], true))
            .iter()
            .all(|&colour| colour == Colour::BLACK)
    );
    // No idle lighting: the usual one stays.
    let stage = self::stage(&on_all(two(Motion::Wave)), BLUE);
    assert!(stage.moves(true));
    assert_eq!(stage.frame(&at(0, &[], true)), stage.frame(&at(0, &[], false)));
}

#[test]
fn what_is_out_of_range_is_refused() {
    assert!(two(Motion::Wave).check().is_ok());
    let wrong: [fn(&mut Effect); 6] = [
        |effect| effect.stops.clear(),
        |effect| effect.stops.reverse(),
        |effect| effect.stops[1].at = 101,
        |effect| effect.period_ms = 10,
        |effect| effect.angle = 360,
        |effect| effect.size = 0,
    ];
    for change in wrong {
        let mut effect = two(Motion::Wave);
        change(&mut effect);
        assert!(effect.check().is_err());
    }
    let show = Show {
        idle: Some(Idle {
            after_s: 1,
            effect: None,
        }),
        ..Show::default()
    };
    assert!(show.check(|_| true).is_err());
}

#[test]
fn the_presets_are_fit_to_play() {
    let mut ids = std::collections::BTreeSet::new();
    for preset in PRESETS {
        assert!(ids.insert(preset.id));
        preset
            .effect()
            .check()
            .unwrap_or_else(|error| panic!("{}: {error}", preset.id));
    }
    for motion in Motion::ALL {
        usual(motion, None).check().unwrap();
        // One colour, or two at the same place: no division by zero.
        for stops in [
            vec![Stop { at: 40, colour: RED }],
            vec![Stop { at: 100, colour: RED }, Stop { at: 100, colour: BLUE }],
        ] {
            let stage = stage(&on_all(usual(motion, Some(&stops))), BLUE);
            for time in 0..50 {
                stage.frame(&at(time * 97, &[], false));
            }
        }
    }
}

#[test]
fn a_show_survives_its_file() {
    let mut show = on_all(preset("ice").unwrap());
    show.reaction = Some(Reaction {
        echo: Echo::Ripple,
        colour: BLUE,
        lasts_ms: 700,
    });
    show.idle = Some(Idle {
        after_s: 300,
        effect: preset("haze"),
    });
    let text = toml::to_string(&show).unwrap();
    assert_eq!(toml::from_str::<Show>(&text).unwrap(), show);
}

#[test]
fn a_spectrum_follows_the_sound() {
    let mut effect = two(Motion::Spectrum);
    effect.angle = 270;
    let stage = stage(&on_all(effect), Colour::BLACK);
    assert!(stage.moves(false) && stage.hears(false));
    let mut sound = [0.0; BANDS];
    let frame = |sound| {
        stage.frame(&Moment {
            sound,
            ..Moment::default()
        })
    };
    let quiet = frame(sound);
    assert!(quiet.iter().all(|colour| colour.0.iter().all(|&light| light < 20)));
    // Low and half as loud as can be: the bottom row, on the left, in the first colour.
    sound[0] = 0.5;
    let low = frame(sound);
    assert_eq!((low[11], low[0], low[21]), (RED, quiet[0], quiet[21]));
    // Loud everywhere: every key.
    let loud = frame([1.0; BANDS]);
    assert_eq!((loud[0], loud[10], loud[11]), (BLUE, BLUE, RED));
}

#[test]
fn a_clip_plays_on_every_key_and_a_missing_one_leaves_the_still_colours() {
    let film = Film {
        id: "0123456789abcdef".to_owned(),
        whole: true,
        vivid: false,
    };
    let effect = presets::clip(film, 1_000);
    effect.check().unwrap();
    assert!(
        Effect {
            film: None,
            ..effect.clone()
        }
        .check()
        .is_err()
    );
    assert!(
        Effect {
            motion: Motion::Wave,
            ..effect.clone()
        }
        .check()
        .is_err()
    );
    let read: Effect = toml::from_str(&toml::to_string(&effect).unwrap()).unwrap();
    assert_eq!(read, effect);

    let show = on_all(effect);
    let still = stage(&show, BLUE);
    // Nothing to play: one picture is enough.
    assert!(!still.moves(false) && !still.flows(false));
    assert!(still.frame(&Moment::default()).iter().all(|&colour| colour == BLUE));

    // Red, then green for the second half.
    let picture = |at_ms, colour| clip::Picture {
        at_ms,
        points: vec![colour; 32 * 16],
    };
    let about = clip::About {
        width: 20,
        height: 10,
        length_ms: 1_000,
        ..Default::default()
    };
    let clip = Clip::new(about, &[picture(0, [255, 0, 0]), picture(500, [0, 255, 0])]).unwrap();
    let playing = stage(&show, BLUE).with_clips(|_| Some(Arc::new(clip.clone())));
    assert!(playing.moves(false) && playing.flows(false));
    let photo = stage(&show, BLUE).with_clips(|_| Clip::photo(20, 10, |_, _| [255, 0, 0]).map(Arc::new));
    assert!(!photo.moves(false) && !photo.flows(false));
    for (ms, right) in [(0, [255, 0, 0]), (600, [0, 255, 0]), (1_100, [255, 0, 0])] {
        let frame = playing.frame(&Moment {
            time: Duration::from_millis(ms),
            ..Moment::default()
        });
        assert!(frame.iter().all(|&colour| colour == Colour(right)), "{ms}");
    }
}

/// A key of `stage` that changes at some moment of these twenty seconds.
fn changing(stage: &Stage) -> bool {
    let first = stage.frame(&at(0, &[], false));
    (0..200).any(|step| stage.frame(&at(step * 100, &[], false)) != first)
}

#[test]
fn every_scenery_moves_and_two_programs_show_the_same() {
    for motion in Motion::ALL.into_iter().filter(|motion| motion.has_period()) {
        let effect = usual(motion, None);
        let (one, other) = (stage(&on_all(effect.clone()), BLUE), stage(&on_all(effect), BLUE));
        assert!(one.moves(false) && changing(&one), "{motion:?}");
        // Days later too.
        for time in [0, 12_345, 400_000_000] {
            assert_eq!(one.frame(&at(time, &[], false)), other.frame(&at(time, &[], false)));
        }
    }
}

#[test]
fn flames_are_hotter_at_the_bottom_and_drops_fall() {
    let heat = |colour: &Colour| u32::from(colour.0[0]) + u32::from(colour.0[1]);
    let fire = stage(&on_all(usual(Motion::Fire, None)), Colour::BLACK);
    let (mut top, mut bottom) = (0, 0);
    for time in (0..10_000).step_by(100) {
        let frame = fire.frame(&at(time, &[], false));
        top += frame[..11].iter().map(heat).sum::<u32>();
        bottom += frame[11..].iter().map(heat).sum::<u32>();
    }
    assert!(bottom > top * 5 / 4, "{bottom} {top}");

    // Whenever a key of the top row is at its brightest, the one below follows.
    let rain = stage(&on_all(usual(Motion::Rain, None)), Colour::BLACK);
    let blue = |time: u64, key: usize| rain.frame(&at(time, &[], false))[key].0[2];
    let falls = (0..200u64).filter(|step| {
        let time = step * 50;
        blue(time, 4) > 200 && blue(time + 50, 4) < blue(time, 4) && blue(time + 200, 15) > 100
    });
    assert!(falls.count() > 0);
}

#[test]
fn lightning_is_rare_and_a_scanner_comes_back() {
    let storm = stage(&on_all(usual(Motion::Storm, None)), Colour::BLACK);
    let struck = (0..600u64)
        .filter(|step| storm.frame(&at(step * 50, &[], false)).iter().any(|key| key.0[0] > 100))
        .count();
    assert!((10..150).contains(&struck), "{struck}");

    let scan = stage(&on_all(two(Motion::Scanner)), Colour::BLACK);
    let brightest = |time| {
        let frame = scan.frame(&at(time, &[], false));
        (0..11).max_by_key(|&key| frame[key].0[2]).unwrap()
    };
    assert_eq!(
        (brightest(1), brightest(251), brightest(501), brightest(751)),
        (0, 5, 10, 5)
    );
}

#[test]
fn a_glow_reaches_the_neighbours_only() {
    let show = Show {
        reaction: Some(Reaction {
            echo: Echo::Glow,
            colour: RED,
            lasts_ms: 1_000,
        }),
        ..Show::default()
    };
    let press = [Press { key: 5, age: ms(0) }];
    let frame = stage(&show, Colour::BLACK).frame(&at(0, &press, false));
    assert_eq!(
        (frame[5], frame[4], frame[3]),
        (RED, Colour([128, 0, 0]), Colour::BLACK)
    );
}

#[test]
fn the_scenes_are_fit_to_play_on_any_keyboard() {
    let keys = |groups: bool| {
        let named = ["z", "space", "esc", "f1", "up", "7"];
        let of = ["letters", "", "", "function", "arrows", "numbers"];
        named
            .into_iter()
            .zip(of)
            .map(move |(key, group)| (key, (groups && !group.is_empty()).then_some(group)))
    };
    let mut ids = std::collections::BTreeSet::new();
    for one in SCENES {
        assert!(ids.insert(one.id));
        for groups in [true, false] {
            let show = Painted::new(one).show(keys(groups), one.ground().period_ms, |colour| colour);
            show.check(|key| keys(groups).any(|(known, _)| known == key))
                .unwrap_or_else(|error| panic!("{}: {error}", one.id));
            // Every key does something.
            assert_eq!(show.layers.iter().map(|layer| layer.keys.len()).sum::<usize>(), 6);
        }
        let colours: usize = std::iter::once(one.ground())
            .chain(one.accents())
            .map(|effect| effect.stops.len())
            .sum();
        assert_eq!(
            Painted::new(one).colours().len(),
            colours,
            "{} has too many colours",
            one.id
        );
        // A pressed key is seen.
        assert!(one.reaction().lasts_ms >= 500);
    }
    assert!(scene("red-night").is_some() && scene("nothing").is_none());
}
