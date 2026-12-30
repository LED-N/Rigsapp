//! Lit devices drawn in the dark, on the pages that set their light: where each stands, and the
//! pictures that follow each other while one of them moves. They are only kept while the page is
//! open.

use std::time::{Duration, Instant};

use slint::{ComponentHandle, Image, Timer, TimerMode};

use crate::light_stage::{Device, FRAME, Painter, Shown};
use crate::view::gear::kind_of;
use crate::view::stage::{self, Stage};
use crate::{AppWindow, Controller, LitPlace, Paint, drawings, sprites};

/// The kinds of `drawings/`.
const KINDS: [&str; 6] = ["mouse", "keyboard", "headset", "webcam", "microphone", "gamepad"];

/// The drawing of a device: its own, or the one of its kind.
pub fn drawing(id: &str, kind: Option<&str>, name: &str) -> &'static drawings::Model {
    let kind = kind_of(kind);
    let known = if KINDS.contains(&kind) { kind } else { "" };
    drawings::of(id)
        // A keyboard and a controller may have the same id.
        .filter(|model| known.is_empty() || model.kind == known)
        .or_else(|| drawings::named(known, name))
        .or_else(|| drawings::of(&format!("any-{kind}")))
        .or_else(|| drawings::of("any-device"))
        .expect("the drawing of any device")
}

/// A device of the scene.
pub struct Drawn {
    pub id: String,
    pub model: &'static drawings::Model,
    /// See [`stage::Item::share`].
    pub share: f32,
}

#[derive(Clone, Copy)]
pub enum Layout {
    /// On a desk, a single row drawn this many times as large.
    Desk(f32),
    /// Lamps of a room: from its ceiling, on its wall, on its floor.
    Room,
}

pub struct LitScene {
    /// The room the page gives it, in the window's units.
    pub width: f32,
    stage: Stage,
    /// What `painter` was made for: a width in pixels, and the devices' names and drawings.
    made_for: (usize, Vec<(String, &'static str)>),
    painter: Option<Painter>,
    /// When the lights began, and when the last picture was made.
    began: Instant,
    last: Instant,
    timer: Timer,
}

impl Default for LitScene {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            width: 0.0,
            stage: Stage::default(),
            made_for: Default::default(),
            painter: None,
            began: now,
            last: now,
            timer: Timer::default(),
        }
    }
}

impl LitScene {
    /// Puts the devices in their places. Its
    /// new height, once drawn again: they or the room changed.
    pub fn lay_out(&mut self, window: &AppWindow, drawn: Vec<Drawn>, layout: Layout) -> Option<f32> {
        if self.width <= 0.0 {
            return None;
        }
        let scale = window.window().scale_factor();
        let made_for = (
            (self.width * scale).round() as usize,
            drawn.iter().map(|one| (one.id.clone(), one.model.id)).collect(),
        );
        if self.painter.is_some() && self.made_for == made_for {
            return None;
        }
        let (stage, stands): (Stage, Vec<bool>) = match layout {
            Layout::Desk(alone) => {
                let items: Vec<stage::Item> = (drawn.iter())
                    .map(|Drawn { model, share, .. }| stage::Item {
                        lies: matches!(model.kind, "mouse" | "keyboard"),
                        shape: (model.width, model.height),
                        share: *share,
                    })
                    .collect();
                let stage = stage::arrange(&items, self.width, alone);
                (stage, items.iter().map(|item| !item.lies).collect())
            }
            Layout::Room => {
                let lamps: Vec<stage::Lamp> = (drawn.iter())
                    .map(|Drawn { model, .. }| stage::Lamp {
                        spot: match model.id {
                            "any-lamp-table" | "any-lamp-floor" | "any-lamp-bar" => stage::Spot::Floor,
                            "any-lamp-strip" | "any-lamp-panels" => stage::Spot::Wall,
                            _ => stage::Spot::Ceiling,
                        },
                        shape: (model.width, model.height),
                    })
                    .collect();
                let stands = lamps.iter().map(|lamp| lamp.spot == stage::Spot::Floor);
                (stage::hang(&lamps, self.width), stands.collect())
            }
        };
        let pixels = |length: f32| (length * scale).round() as usize;
        let paint = window.global::<Paint>();
        let mut devices = Vec::new();
        for ((stands, Drawn { model, .. }), place) in stands.into_iter().zip(&drawn).zip(&stage.places) {
            devices.push(Device {
                left: pixels(place.x),
                top: pixels(place.y),
                drawing: sprites::unlit(&paint, model.id, pixels(place.width) as i32)?,
                stands,
            });
        }
        let mut painter = Painter::new(made_for.0, pixels(stage.height), pixels(stage.edge), scale, devices);
        if let Some(before) = &self.painter
            && self.made_for.1 == made_for.1
        {
            painter.go_on_from(before);
        }
        self.painter = Some(painter);
        self.stage = stage;
        self.made_for = made_for;
        Some(self.stage.height)
    }

    /// Where each device is, in their order.
    pub fn places(&self) -> impl Iterator<Item = LitPlace> {
        self.stage.places.iter().map(|place| LitPlace {
            x: place.x,
            y: place.y,
            width: place.width,
            height: place.height,
            name_width: place.name_width,
        })
    }

    /// The page closed: everything goes, but its width.
    pub fn leave(&mut self) {
        *self = Self {
            width: self.width,
            ..Self::default()
        };
    }

    /// Nobody can see it move: when it is to be painted, once. Every effect is lit at half a round.
    pub fn pause(&mut self, period_ms: u16) -> (Duration, Duration) {
        self.timer.stop();
        (Duration::from_millis(u64::from(period_ms) / 2), Duration::from_secs(60))
    }

    /// `next` paints each picture from now on. `false`: it already did.
    pub fn start(&mut self, next: fn(&mut Controller)) -> bool {
        if self.timer.running() {
            return false;
        }
        self.last = Instant::now();
        self.timer
            .start(TimerMode::Repeated, FRAME, move || crate::with_controller(next));
        true
    }

    pub fn stop(&mut self) {
        self.timer.stop();
    }

    /// The time since the lights began, and since the last picture.
    pub fn tick(&mut self) -> (Duration, Duration) {
        let since = self.last.elapsed();
        self.last = Instant::now();
        (self.began.elapsed(), since)
    }

    /// `None`: nothing moves any more.
    pub fn paint(&mut self, shown: &[Shown], time: Duration, since: Duration) -> Option<Image> {
        (self.painter.as_mut()?).next(shown, time.as_secs_f32(), since.as_secs_f32())
    }
}
