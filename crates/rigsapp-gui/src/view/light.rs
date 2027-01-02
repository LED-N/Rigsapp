//! The keyboard's lighting as the Colours tab shows and changes it: the effect of the keys
//! chosen, what a key press does, the lighting when nobody uses the PC; and the drawing playing
//! them ([`Preview`]), with an invented sound and an invented screen: only the service listens
//! and looks, while the effect is really on. No window and no service here.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use rigsapp_core::light_show::{
    self, BANDS, Clip, Colour, Echo, Effect, Film, Idle, Light, MAX_STOPS, MIRROR_COLUMNS, MIRROR_ROWS, Moment, Motion,
    Point, Presses, Reaction, Sound, Stage, Stop,
};
use rigsapp_core::matches::{Game, Look, Match, Painting};
use rigsapp_ipc::{KeyboardDetails, KeyboardEdit};
use slint::{Color, SharedString};

use crate::{KeyCap, LightCard, LightPreset, LightStop, LightStrip};

/// How long between two pictures of the drawing.
pub const FRAME: Duration = Duration::from_millis(33);
/// How long the keys take to light up, from left to right, when the page opens.
pub const RISE: Duration = Duration::from_millis(750);
/// How long between two invented key presses, while the user settles what they do.
const PRESS_EVERY: Duration = Duration::from_millis(800);

/// What the tab shows: everyday or a game's, the keys chosen are the keyboard page's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layer {
    #[default]
    Background,
    Presses,
    Away,
    /// A match of a game.
    Match,
}

impl Layer {
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Presses,
            2 => Self::Away,
            3 => Self::Match,
            _ => Self::Background,
        }
    }
}

/// The effects the page shows before the user asks for the others: as different as can be.
pub const FIRST: [&str; 9] = [
    "rainbow", "tide", "embers", "aurora", "ice", "dusk", "disco", "spectrum", "mirror",
];

/// The moment of the invented match that a still drawing shows.
pub const MATCH_STILL: Duration = Duration::from_secs(16);

#[derive(Debug, Default)]
pub struct LightView {
    pub layer: Layer,
    /// The game whose choices are shown; `None`: the first one found on this PC.
    pub game: Option<Game>,
    /// The colour chosen on the effect's scale.
    stop: usize,
}

/// The names of the kinds of effects, as in the files.
fn motion_name(motion: Motion) -> &'static str {
    match motion {
        Motion::Gradient => "gradient",
        Motion::Breathing => "breathing",
        Motion::Fade => "fade",
        Motion::Wave => "wave",
        Motion::Circle => "circle",
        Motion::Spiral => "spiral",
        Motion::Stars => "stars",
        Motion::Spectrum => "spectrum",
        Motion::Mirror => "mirror",
        Motion::Clip => "clip",
        Motion::Fire => "fire",
        Motion::Smoke => "smoke",
        Motion::Rain => "rain",
        Motion::Storm => "storm",
        Motion::Fireworks => "fireworks",
        Motion::Bulbs => "bulbs",
        Motion::Scanner => "scanner",
    }
}

fn echo_name(echo: Echo) -> &'static str {
    match echo {
        Echo::Fade => "fade",
        Echo::Glow => "glow",
        Echo::Line => "line",
        Echo::Ripple => "ripple",
    }
}

pub fn shown(Colour([red, green, blue]): Colour) -> Color {
    Color::from_rgb_u8(red, green, blue)
}

/// The everyday lighting, as a game's would be written.
pub fn everyday(details: &KeyboardDetails) -> Light {
    Light {
        brightness: details.brightness.unwrap_or(details.max_brightness),
        keys: details
            .keys
            .iter()
            .filter_map(|key| Some((key.key.clone(), key.color.parse().ok()?)))
            .filter(|(_, colour)| *colour != Colour::BLACK)
            .collect(),
        show: details.show.clone(),
    }
}

/// Makes `edit` on a game's lighting, as the service makes it on the everyday one.
pub fn apply(light: &mut Light, edit: &KeyboardEdit) {
    match edit {
        KeyboardEdit::Colour { keys, color } => {
            if let Ok(colour) = color.parse() {
                light.set_colour(keys, colour);
            }
        }
        KeyboardEdit::Brightness { level } => light.brightness = *level,
        KeyboardEdit::Effect { keys, effect } => light.show.set_effect(keys, effect.clone()),
        KeyboardEdit::Reaction { reaction } => light.show.reaction = *reaction,
        KeyboardEdit::Idle { idle } => light.show.idle.clone_from(idle),
        // A match is shown the same way in every lighting.
        KeyboardEdit::Match { .. } | KeyboardEdit::EndTrial | KeyboardEdit::OwnLighting | KeyboardEdit::Unknown => {}
    }
}

/// Seconds rounded as they are shown: to the minute from one, to the quarter from an hour.
fn while_away(seconds: f32) -> u32 {
    let step = match seconds {
        ..60.0 => 5.0,
        ..3600.0 => 60.0,
        _ => 900.0,
    };
    let seconds = ((seconds / step).round() * step) as u32;
    seconds.clamp(*light_show::IDLE.start(), *light_show::IDLE.end())
}

impl LightView {
    /// The effect shown: that of `keys` (the first one's; `true`: they do not all do the
    /// same), or of the idle lighting.
    fn effect<'a>(&self, light: &'a Light, keys: &[String]) -> (Option<&'a Effect>, bool) {
        if self.layer == Layer::Away {
            let idle = light.show.idle.as_ref();
            return (idle.and_then(|idle| idle.effect.as_ref()), false);
        }
        let mut effects = keys.iter().map(|key| light.show.effect_of(key));
        let first = effects.next().flatten();
        (first, effects.any(|effect| effect != first))
    }

    fn set_effect(&self, light: &Light, keys: &[String], effect: Option<Effect>) -> Option<KeyboardEdit> {
        if self.layer == Layer::Away {
            let idle = Idle {
                effect,
                ..light.show.idle.clone()?
            };
            return Some(KeyboardEdit::Idle { idle: Some(idle) });
        }
        (!keys.is_empty()).then(|| KeyboardEdit::Effect {
            keys: keys.to_vec(),
            effect,
        })
    }

    /// Changes the effect shown.
    pub fn change(&self, light: &Light, keys: &[String], change: impl FnOnce(&mut Effect)) -> Option<KeyboardEdit> {
        let mut effect = self.effect(light, keys).0?.clone();
        change(&mut effect);
        self.set_effect(light, keys, Some(effect))
    }

    pub fn use_preset(&mut self, light: &Light, keys: &[String], id: &str) -> Option<KeyboardEdit> {
        self.stop = 0;
        self.set_effect(light, keys, Some(light_show::preset(id)?))
    }

    /// Another kind of effect, in the colours there were; "still": the keys' own colours.
    pub fn set_motion(&mut self, light: &Light, keys: &[String], motion: &str) -> Option<KeyboardEdit> {
        self.stop = 0;
        let before = self.effect(light, keys).0;
        let Some(motion) = Motion::ALL.into_iter().find(|&known| motion_name(known) == motion) else {
            // Keys that never had a colour would all go dark: they take one of the effect's.
            let lit = keys.iter().any(|key| light.keys.contains_key(key));
            let colour = before
                .iter()
                .flat_map(|effect| &effect.stops)
                .map(|stop| stop.colour)
                .find(|colour| *colour != Colour::BLACK);
            return match colour {
                Some(colour) if !lit && self.layer == Layer::Background => Some(KeyboardEdit::Colour {
                    keys: keys.to_vec(),
                    color: colour.to_string(),
                }),
                _ => self.set_effect(light, keys, None),
            };
        };
        let stops = before
            .filter(|effect| effect.motion.has_colours())
            .map(|effect| &effect.stops[..]);
        self.set_effect(light, keys, Some(light_show::usual(motion, stops)))
    }

    /// Plays a clip of `length_ms`, at its own speed.
    pub fn play_clip(&mut self, light: &Light, keys: &[String], id: String, length_ms: u32) -> Option<KeyboardEdit> {
        self.stop = 0;
        // Filled or whole, vivid or not: as the last one was.
        let before = self.effect(light, keys).0.and_then(|effect| effect.film.clone());
        let film = Film {
            id,
            ..before.unwrap_or(Film {
                id: String::new(),
                whole: false,
                vivid: true,
            })
        };
        self.set_effect(light, keys, Some(light_show::presets::clip(film, length_ms)))
    }

    /// Changes how the clip shown is played.
    pub fn change_film(&self, light: &Light, keys: &[String], change: impl FnOnce(&mut Film)) -> Option<KeyboardEdit> {
        self.change(light, keys, |effect| {
            if let Some(film) = &mut effect.film {
                change(film);
            }
        })
    }

    /// The effect that plays a clip on the keys shown.
    pub fn film<'a>(&self, light: &'a Light, keys: &[String]) -> Option<&'a Effect> {
        self.effect(light, keys).0.filter(|effect| effect.film.is_some())
    }

    pub fn select_stop(&mut self, index: usize) {
        self.stop = index;
    }

    /// Moves a colour on the scale, between its neighbours.
    pub fn move_stop(&mut self, light: &Light, keys: &[String], index: usize, at: f32) -> Option<KeyboardEdit> {
        let stops = &self.effect(light, keys).0?.stops;
        let current = stops.get(index)?.at;
        let low = index.checked_sub(1).map_or(0, |before| stops[before].at);
        let high = stops.get(index + 1).map_or(100, |after| after.at);
        let at = (at.round().clamp(0.0, 100.0) as u8).clamp(low, high);
        self.stop = index;
        (at != current).then(|| self.change(light, keys, |effect| effect.stops[index].at = at))?
    }

    pub fn add_stop(&mut self, light: &Light, keys: &[String], at: f32) -> Option<KeyboardEdit> {
        let effect = self.effect(light, keys).0?;
        if effect.stops.len() >= MAX_STOPS {
            return None;
        }
        let at = at.round().clamp(0.0, 100.0) as u8;
        let colour = effect.sample(f32::from(at) / 100.0);
        let index = effect.stops.partition_point(|stop| stop.at <= at);
        self.stop = index;
        self.change(light, keys, |effect| effect.stops.insert(index, Stop { at, colour }))
    }

    pub fn remove_stop(&mut self, light: &Light, keys: &[String]) -> Option<KeyboardEdit> {
        let count = self.effect(light, keys).0?.stops.len();
        let index = self.stop.min(count.checked_sub(1)?);
        if count < 2 {
            return None;
        }
        self.stop = index.saturating_sub(1);
        self.change(light, keys, |effect| {
            effect.stops.remove(index);
        })
    }

    /// The colour shown becomes `colour`.
    pub fn set_colour(&self, light: &Light, keys: &[String], colour: Colour) -> Option<KeyboardEdit> {
        if self.layer == Layer::Presses {
            let reaction = Reaction {
                colour,
                ..light.show.reaction?
            };
            return Some(KeyboardEdit::Reaction {
                reaction: Some(reaction),
            });
        }
        match self.effect(light, keys).0 {
            Some(effect) => {
                let index = self.stop.min(effect.stops.len().saturating_sub(1));
                self.change(light, keys, |effect| {
                    if let Some(stop) = effect.stops.get_mut(index) {
                        stop.colour = colour;
                    }
                })
            }
            None if self.layer == Layer::Background && !keys.is_empty() => Some(KeyboardEdit::Colour {
                keys: keys.to_vec(),
                color: colour.to_string(),
            }),
            None => None,
        }
    }

    pub fn set_echo(light: &Light, echo: &str) -> KeyboardEdit {
        let echo = [Echo::Fade, Echo::Glow, Echo::Line, Echo::Ripple]
            .into_iter()
            .find(|&known| echo_name(known) == echo);
        KeyboardEdit::Reaction {
            reaction: echo.map(|echo| Reaction {
                echo,
                ..light.show.reaction.unwrap_or(Reaction {
                    echo,
                    colour: Colour([0xFF; 3]),
                    lasts_ms: 600,
                })
            }),
        }
    }

    pub fn set_lasts(light: &Light, seconds: f32) -> Option<KeyboardEdit> {
        let reaction = Reaction {
            lasts_ms: milliseconds(seconds, &light_show::REACTIONS),
            ..light.show.reaction?
        };
        Some(KeyboardEdit::Reaction {
            reaction: Some(reaction),
        })
    }

    pub fn set_idle(light: &Light, kind: &str) -> KeyboardEdit {
        let before = light.show.idle.clone();
        let after_s = before.as_ref().map_or(300, |idle| idle.after_s);
        KeyboardEdit::Idle {
            idle: match kind {
                "off" => Some(Idle { after_s, effect: None }),
                "effect" => Some(Idle {
                    after_s,
                    effect: before
                        .and_then(|idle| idle.effect)
                        .or_else(|| Some(light_show::usual(Motion::Breathing, None))),
                }),
                _ => None,
            },
        }
    }

    pub fn set_after(light: &Light, seconds: f32) -> Option<KeyboardEdit> {
        let idle = Idle {
            after_s: while_away(seconds),
            ..light.show.idle.clone()?
        };
        Some(KeyboardEdit::Idle { idle: Some(idle) })
    }

    pub fn card(&self, light: &Light, keys: &[String], still: Color) -> LightCard {
        let (effect, mixed) = self.effect(light, keys);
        let motion = effect.map(|effect| effect.motion);
        let has = |what: fn(Motion) -> bool| motion.is_some_and(what);
        let stop = effect.map_or(0, |effect| self.stop.min(effect.stops.len().saturating_sub(1)));
        let reaction = light.show.reaction;
        let idle = light.show.idle.as_ref();
        LightCard {
            beyond: false,
            at: -1,
            whole_preset: SharedString::default(),
            whole_motion: SharedString::default(),
            layer: self.layer as i32,
            motion: motion.map_or("still", motion_name).into(),
            mixed,
            strip: effect.map(|effect| strip(&effect.stops)).unwrap_or_default(),
            stop: i32::try_from(stop).unwrap_or(0),
            colour: match (self.layer, reaction, effect) {
                (Layer::Presses, Some(reaction), _) => shown(reaction.colour),
                (Layer::Background | Layer::Away, _, Some(effect)) => {
                    effect.stops.get(stop).map_or(still, |stop| shown(stop.colour))
                }
                _ => still,
            },
            can_add: effect.is_some_and(|effect| effect.stops.len() < MAX_STOPS),
            period: effect.map_or(0.0, |effect| effect.period_ms as f32 / 1000.0),
            angle: effect.map_or(0, |effect| effect.angle.into()),
            size: effect.map_or(0, |effect| effect.size.into()),
            reverse: effect.is_some_and(|effect| effect.reverse),
            has_period: has(Motion::has_period),
            has_angle: has(Motion::has_angle),
            has_size: has(Motion::has_size),
            has_way: has(Motion::has_way),
            has_colours: motion.is_none_or(Motion::has_colours),
            echo: reaction.map_or("none", |reaction| echo_name(reaction.echo)).into(),
            lasts: reaction.map_or(0.0, |reaction| reaction.lasts_ms as f32 / 1000.0),
            echo_colour: reaction.map_or(still, |reaction| shown(reaction.colour)),
            idle: match idle {
                None => "never",
                Some(Idle { effect: None, .. }) => "off",
                Some(_) => "effect",
            }
            .into(),
            after: idle.map_or(0.0, |idle| idle.after_s as f32),
            in_game: false,
            own: false,
        }
    }

    pub fn stops(&self, light: &Light, keys: &[String]) -> Vec<LightStop> {
        let effect = self.effect(light, keys).0;
        effect
            .iter()
            .flat_map(|effect| &effect.stops)
            .map(|stop| LightStop {
                at: stop.at.into(),
                colour: shown(stop.colour),
            })
            .collect()
    }

    /// What the whole keyboard shows, whatever is chosen: an effect ready to use, or a kind.
    pub fn summary(light: &Light, keys: &[String]) -> (SharedString, SharedString) {
        let view = Self::default();
        let (effect, mixed) = view.effect(light, keys);
        if mixed {
            return Default::default();
        }
        let ready = light_show::PRESETS
            .iter()
            .find(|preset| effect == Some(&preset.effect()));
        (
            ready.map_or("", |preset| preset.id).into(),
            effect.map_or("still", |effect| motion_name(effect.motion)).into(),
        )
    }

    pub fn presets(&self, light: &Light, keys: &[String], alone: bool) -> Vec<LightPreset> {
        let (effect, mixed) = self.effect(light, keys);
        let first = |preset: &&light_show::Preset| FIRST.contains(&preset.id);
        FIRST
            .iter()
            .filter_map(|id| light_show::PRESETS.iter().find(|preset| preset.id == *id))
            .chain(light_show::PRESETS.iter().filter(|preset| !first(preset)))
            .filter(|preset| !alone || light_show::alone::is_faithful(&preset.effect()))
            .map(|preset| {
                let ready = preset.effect();
                LightPreset {
                    preset: preset.id.into(),
                    chosen: !mixed && effect == Some(&ready),
                    strip: if ready.motion.has_colours() {
                        strip(&ready.stops)
                    } else {
                        strip(&PICTURE)
                    },
                }
            })
            .collect()
    }
}

/// A whole number of milliseconds within `range`.
pub fn milliseconds(seconds: f32, range: &std::ops::RangeInclusive<u32>) -> u32 {
    ((seconds * 1000.0).round() as u32).clamp(*range.start(), *range.end())
}

/// Stands for what a screen shows.
const PICTURE: [Stop; 4] = [
    Stop {
        at: 0,
        colour: Colour([0x1E, 0x3A, 0x5C]),
    },
    Stop {
        at: 40,
        colour: Colour([0x4F, 0x8F, 0xA8]),
    },
    Stop {
        at: 65,
        colour: Colour([0xE0, 0xA0, 0x60]),
    },
    Stop {
        at: 100,
        colour: Colour([0x5A, 0x3A, 0x2C]),
    },
];

fn strip(stops: &[Stop]) -> LightStrip {
    let of = |index: usize| match stops.get(index).or(stops.last()) {
        // The last colour goes on to the end.
        Some(stop) if index < stops.len() => (shown(stop.colour), f32::from(stop.at)),
        Some(stop) => (shown(stop.colour), 100.0),
        None => (Color::default(), 100.0),
    };
    let [a, b, c, d, e, f, g, h] = std::array::from_fn(of);
    LightStrip {
        c0: a.0,
        p0: a.1,
        c1: b.0,
        p1: b.1,
        c2: c.0,
        p2: c.1,
        c3: d.0,
        p3: d.1,
        c4: e.0,
        p4: e.1,
        c5: f.0,
        p5: f.1,
        c6: g.0,
        p6: g.1,
        c7: h.0,
        p7: h.1,
    }
}

/// The clips read so far, by their id; nothing for one that is gone.
pub type Clips = BTreeMap<String, Option<Arc<Clip>>>;

/// How many times its own speed `effect` plays a clip of `length_ms`.
pub fn clip_speed(effect: &Effect, length_ms: u32) -> f32 {
    length_ms as f32 / effect.period_ms as f32
}

/// The same for the other way round.
pub fn clip_period(length_ms: u32, speed: f32) -> u32 {
    milliseconds(length_ms as f32 / 1000.0 / speed.max(0.01), &light_show::PERIODS)
}

/// The drawing playing a lighting.
#[derive(Debug, Default)]
pub struct Preview {
    light: Light,
    /// How a match is shown; off, the drawing keeps the lighting under it.
    look: Look,
    game: Option<Game>,
    /// `None`: nothing to play (no keyboard, still colours only).
    stage: Option<Stage>,
    presses: Presses,
    pressed: Duration,
}

impl Preview {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// What it plays from now on, on the keys of `details`.
    pub fn follow(&mut self, details: &KeyboardDetails, light: &Light, clips: &Clips, game: Game) {
        self.look = details.matches.as_ref().map(|looks| looks.of(game)).unwrap_or_default();
        self.game = Some(game);
        if self.stage.is_some() && self.light == *light {
            return;
        }
        let keys = details.keys.iter().map(|key| {
            let point = key.place.map_or(Point { x: 0.0, y: 0.0 }, |at| Point {
                x: at.x + at.w / 2.0,
                y: at.y + at.h / 2.0,
            });
            let colour = light.keys.get(&key.key).copied().unwrap_or(Colour::BLACK);
            (key.key.as_str(), point, colour)
        });
        let stage = Stage::new(keys, &light.show);
        self.stage = Some(stage.with_clips(|id| clips.get(id).cloned().flatten()));
        self.light = light.clone();
    }

    /// The drawing changes by itself.
    pub fn moves(&self, layer: Layer) -> bool {
        self.stage.as_ref().is_some_and(|stage| {
            stage.moves(layer == Layer::Away)
                || (layer == Layer::Match && self.look.on)
                || (matches!(layer, Layer::Presses | Layer::Background) && self.light.show.reaction.is_some())
        })
    }

    /// The user clicked this key of the drawing.
    pub fn press(&mut self, key: usize, now: Duration) {
        self.presses.add(key, now);
        self.pressed = now;
    }

    /// The colours of the keys at `now`, in the keyboard's order.
    pub fn frame(&mut self, layer: Layer, now: Duration) -> Vec<Colour> {
        let Some(stage) = &self.stage else { return Vec::new() };
        let count = self.light_keys();
        let reaction = self
            .light
            .show
            .reaction
            .filter(|_| matches!(layer, Layer::Presses | Layer::Background));
        if reaction.is_some() && count > 0 && now.saturating_sub(self.pressed) >= PRESS_EVERY {
            // Here and there: far enough from one another to be told apart.
            let turn = now.as_millis() / PRESS_EVERY.as_millis();
            let key = usize::try_from(turn).unwrap_or(0).wrapping_mul(37) % count;
            self.presses.add(key, now);
            self.pressed = now;
        }
        let presses = self.presses.at(now, reaction);
        let away = layer == Layer::Away;
        let game = self
            .game
            .filter(|_| layer == Layer::Match && self.look.on)
            .map(|game| Match::sample(game, now));
        let picture = stage.sees(away).then(|| invented_screen(now.as_secs_f32()));
        stage.frame(&Moment {
            time: now,
            presses: &presses,
            idle: away,
            sound: if stage.hears(away) {
                invented_sound(now.as_secs_f32())
            } else {
                Sound::default()
            },
            mirrored: picture.as_deref(),
            game: game
                .as_ref()
                .map(|game| Painting::new(&self.look, game, Duration::ZERO)),
        })
    }

    fn light_keys(&self) -> usize {
        self.stage.as_ref().map_or(0, Stage::len)
    }
}

/// Something like music: a beat in the low sounds, quicker and quieter towards the high ones.
pub fn invented_sound(time: f32) -> Sound {
    let beat = 1.0 - (time * 2.0).fract();
    std::array::from_fn(|band| {
        let place = band as f32 / BANDS as f32;
        let tune = 0.5 + 0.5 * (time * (2.0 + place * 5.0) + band as f32 * 1.7).sin();
        ((1.0 - place) * beat * 0.7 + tune * (0.55 - place * 0.25)).clamp(0.0, 1.0)
    })
}

/// Something like a landscape going by.
pub fn invented_screen(time: f32) -> Vec<Colour> {
    let wave = |x: f32| 0.5 + 0.5 * x.sin();
    (0..MIRROR_ROWS * MIRROR_COLUMNS)
        .map(|index| {
            let x = (index % MIRROR_COLUMNS) as f32 / MIRROR_COLUMNS as f32;
            let y = (index / MIRROR_COLUMNS) as f32 / MIRROR_ROWS as f32;
            let share = (wave(x * 5.0 + time * 0.6) * 0.6 + y * 0.6).min(1.0);
            let place = share * 100.0;
            let next = PICTURE.iter().position(|stop| f32::from(stop.at) > place);
            match next {
                Some(next) if next > 0 => {
                    let (from, to) = (PICTURE[next - 1], PICTURE[next]);
                    let along = (place - f32::from(from.at)) / f32::from(to.at - from.at);
                    from.colour.toward(to.colour, along)
                }
                _ => PICTURE[PICTURE.len() - 1].colour,
            }
        })
        .collect()
}

/// A rainbow as on the other drawings: a screen is harsher than the keys.
pub fn soft(Colour(colour): Colour) -> Colour {
    Colour(colour.map(|part| (88.0 + f32::from(part) * 160.0 / 255.0) as u8))
}

/// A colour while the keys light up: `along`, from 0 on the left of the keyboard to 1.
pub fn rising(Colour(colour): Colour, along: f32, since: Duration) -> Colour {
    /// How much of the time one key takes.
    const SOFT: f32 = 0.35;
    let done = since.as_secs_f32() / RISE.as_secs_f32();
    let share = ((done * (1.0 + SOFT) - along) / SOFT).clamp(0.0, 1.0);
    Colour(colour.map(|channel| (f32::from(channel) * share) as u8))
}

/// The keys in these colours; `false`: this key had it already.
pub fn paint(cap: &mut KeyCap, colour: Colour) -> bool {
    let shown = shown(colour);
    let changed = cap.colour != shown;
    cap.colour = shown;
    cap.lit = colour != Colour::BLACK;
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    /// Makes the change that `ask` works out from the lighting there is.
    fn after(light: &mut Light, ask: impl FnOnce(&Light) -> Option<KeyboardEdit>) {
        let edit = ask(light).expect("a change");
        apply(light, &edit);
        light.check(|_| true).unwrap();
    }

    #[test]
    fn an_effect_is_chosen_changed_and_left() {
        let (mut view, mut light) = (LightView::default(), Light::default());
        let some = keys(&["a", "b"]);
        after(&mut light, |light| view.use_preset(light, &some, "rainbow"));
        let card = view.card(&light, &some, Color::default());
        assert_eq!((card.motion.as_str(), card.mixed, card.has_size), ("wave", false, true));
        assert!(view.card(&light, &keys(&["a", "c"]), Color::default()).mixed);
        assert_eq!(
            view.presets(&light, &some, false)
                .iter()
                .filter(|preset| preset.chosen)
                .count(),
            1
        );

        // Its colours follow to another kind; a screen has none, and gives none.
        let rainbow = view.stops(&light, &some).len();
        after(&mut light, |light| view.set_motion(light, &some, "circle"));
        assert_eq!(view.stops(&light, &some).len(), rainbow);
        after(&mut light, |light| view.set_motion(light, &some, "mirror"));
        assert!(!view.card(&light, &some, Color::default()).has_colours);
        after(&mut light, |light| view.set_motion(light, &some, "fade"));
        assert_eq!(view.stops(&light, &some).len(), 6);

        // Never lit before: a colour of the effect rather than the dark.
        after(&mut light, |light| view.set_motion(light, &some, "still"));
        assert!(light.show.is_empty());
        assert_eq!(light.keys["a"], Colour([0xFF, 0, 0]));
        assert_eq!(view.set_motion(&light, &[], "wave"), None);
    }

    #[test]
    fn colours_are_added_moved_and_removed_in_order() {
        let (mut view, mut light) = (LightView::default(), Light::default());
        let all = keys(&["a"]);
        after(&mut light, |light| view.set_motion(light, &all, "gradient"));
        after(&mut light, |light| view.add_stop(light, &all, 50.0));
        assert_eq!(view.card(&light, &all, Color::default()).stop, 1);
        after(&mut light, |light| view.set_colour(light, &all, Colour([1, 2, 3])));
        // Not past its neighbour.
        after(&mut light, |light| view.move_stop(light, &all, 1, 120.0));
        let stops = &light.show.layers[0].effect.stops;
        assert_eq!((stops.len(), stops[1].at, stops[1].colour), (3, 100, Colour([1, 2, 3])));
        after(&mut light, |light| view.remove_stop(light, &all));
        after(&mut light, |light| view.remove_stop(light, &all));
        assert_eq!(view.remove_stop(&light, &all), None);
        for at in 1..8 {
            after(&mut light, |light| view.add_stop(light, &all, at as f32 * 10.0));
        }
        assert_eq!(view.add_stop(&light, &all, 95.0), None);
    }

    #[test]
    fn key_presses_and_absence_have_their_own_settings() {
        let (mut view, mut light) = (LightView::default(), Light::default());
        view.layer = Layer::Presses;
        assert_eq!(view.set_colour(&light, &[], Colour([9; 3])), None);
        after(&mut light, |light| Some(LightView::set_echo(light, "ripple")));
        after(&mut light, |light| view.set_colour(light, &[], Colour([9; 3])));
        after(&mut light, |light| LightView::set_lasts(light, 1.2));
        let reaction = light.show.reaction.unwrap();
        assert_eq!(
            (reaction.echo, reaction.colour, reaction.lasts_ms),
            (Echo::Ripple, Colour([9; 3]), 1200)
        );

        view.layer = Layer::Away;
        assert_eq!(view.use_preset(&light, &[], "ice"), None);
        after(&mut light, |light| Some(LightView::set_idle(light, "effect")));
        after(&mut light, |light| view.use_preset(light, &[], "ice"));
        for (asked, kept) in [(7.0, 5), (130.0, 120), (5000.0, 5400), (18000.0, 18000)] {
            after(&mut light, |light| LightView::set_after(light, asked));
            assert_eq!(light.show.idle.as_ref().unwrap().after_s, kept);
        }
        assert!(light.show.layers.is_empty());
        after(&mut light, |light| Some(LightView::set_idle(light, "never")));
        assert_eq!(light.show.idle, None);
    }

    #[test]
    fn the_drawing_plays_every_effect() {
        let details = crate::view::keyboard::tests::small_keyboard();
        let all: Vec<String> = details.keys.iter().map(|key| key.key.clone()).collect();
        for motion in Motion::ALL {
            let (mut view, mut light) = (LightView::default(), Light::default());
            after(&mut light, |light| view.set_motion(light, &all, motion_name(motion)));
            let mut preview = Preview::default();
            preview.follow(&details, &light, &Clips::new(), Game::League);
            assert_eq!(preview.moves(Layer::Background), motion.moves(), "{motion:?}");
            let frames: Vec<_> = (0..40)
                .map(|n| preview.frame(Layer::Background, FRAME * n * 2))
                .collect();
            assert!(frames.iter().all(|frame| frame.len() == all.len()));
            assert_eq!(
                frames.iter().any(|frame| *frame != frames[0]),
                motion.moves(),
                "{motion:?}"
            );
        }
        // Presses show on the page's own drawing too, with its background.
        let light = Light {
            show: light_show::Show {
                reaction: Some(Reaction {
                    echo: Echo::Fade,
                    colour: Colour([0xFF; 3]),
                    lasts_ms: 600,
                }),
                ..Default::default()
            },
            ..Light::default()
        };
        let mut preview = Preview::default();
        preview.follow(&details, &light, &Clips::new(), Game::League);
        assert!(preview.moves(Layer::Presses) && preview.moves(Layer::Background) && !preview.moves(Layer::Away));
        let lit = |frame: &[Colour]| frame.iter().any(|colour| *colour != Colour::BLACK);
        assert!(lit(&preview.frame(Layer::Presses, PRESS_EVERY)));
        assert!(lit(&preview.frame(Layer::Background, PRESS_EVERY)));
        assert!(!lit(&preview.frame(Layer::Away, PRESS_EVERY)));
    }
}
