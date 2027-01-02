//! Lit devices drawn in the dark, on the pages that set their light: where each stands, and the
//! pictures that follow each other while one of them moves. They are only kept while the page is
//! open.

use std::time::{Duration, Instant};

use slint::{ComponentHandle, Image, Timer, TimerMode};

use crate::light_stage::{FRAME, Painter, Shown};
use crate::rig::{self, Rig};
use crate::view::gear::kind_of;
use crate::{AppWindow, Controller, LitPlace, Paint, drawings};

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

pub struct LitScene {
    /// The room the page gives it, in the window's units.
    pub width: f32,
    /// How many units of the scene fill it.
    of: f32,
    places: Vec<LitPlace>,
    /// What `painter` was made for: a width in pixels, and what is on the scene.
    made_for: (usize, Vec<String>),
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
            of: rig::WIDTH,
            places: Vec::new(),
            made_for: Default::default(),
            painter: None,
            began: now,
            last: now,
            timer: Timer::default(),
        }
    }
}

impl LitScene {
    /// A scene this many units wide.
    pub fn of(units: f32) -> Self {
        Self {
            of: units,
            ..Self::default()
        }
    }

    /// Paints the scene `build` makes at this many pixels for one of its units, once it or the
    /// room changed: its new height. `names`: what is on it, to tell it from the last one.
    pub fn lay_out(
        &mut self,
        window: &AppWindow,
        names: Vec<String>,
        build: impl FnOnce(&Paint, f32) -> Option<Rig>,
    ) -> Option<f32> {
        if self.width <= 0.0 {
            return None;
        }
        let scale = window.window().scale_factor();
        let made_for = ((self.width * scale).round() as usize, names);
        if self.painter.is_some() && self.made_for == made_for {
            return None;
        }
        let share = self.width / self.of;
        let mut rig = build(&window.global::<Paint>(), share * scale)?;
        self.places = std::mem::take(&mut rig.places)
            .into_iter()
            .map(|place| LitPlace {
                x: place.x * share,
                y: place.y * share,
                width: place.width * share,
                height: place.height * share,
                name_width: place.name_width * share,
            })
            .collect();
        let height = rig.size.1 as f32 / scale;
        let mut painter = Painter::new(rig);
        if let Some(before) = &self.painter
            && self.made_for.1 == made_for.1
        {
            painter.go_on_from(before);
        }
        self.painter = Some(painter);
        self.made_for = made_for;
        Some(height)
    }

    /// Where each device is, in their order.
    pub fn places(&self) -> &[LitPlace] {
        &self.places
    }

    /// The page closed: everything goes, but its width.
    pub fn leave(&mut self) {
        *self = Self {
            width: self.width,
            of: self.of,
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
