//! The open PC of the hardware page, each part in the colour of its heat (`Parts` in
//! `ui/hardware.slint`).
//!
//! Painted as the scene of the lights page, and only while it can be seen: the section is open,
//! the window in front.

use rigsapp_core::light_show::Colour;
use rigsapp_core::light_sync::Pattern;
use slint::ComponentHandle;

use crate::light_stage::Shown;
use crate::lit_scene::LitScene;
use crate::rig::{self, Part};
use crate::{AppWindow, Controller, Host};

/// In the order of `Host.spots`.
const PARTS: [Part; 6] = [
    Part::Processor,
    Part::Graphics,
    Part::Memory,
    Part::Front,
    Part::Back,
    Part::Strips,
];

pub struct PartsView {
    scene: LitScene,
    /// The section is open.
    open: bool,
    /// Of each part, in °C; below 0: not known.
    heats: [i32; PARTS.len()],
}

impl Default for PartsView {
    fn default() -> Self {
        Self {
            scene: LitScene::of(rig::CASE.0),
            open: false,
            heats: [-1; PARTS.len()],
        }
    }
}

/// Blue when cold, then green, then orange; grey when nothing says.
pub fn heat(celsius: i32) -> Colour {
    const UNKNOWN: [f32; 3] = [89.0, 107.0, 128.0];
    const COLD: [f32; 3] = [64.0, 158.0, 255.0];
    const MILD: [f32; 3] = [64.0, 217.0, 166.0];
    const HOT: [f32; 3] = [255.0, 128.0, 38.0];
    let between = |one: [f32; 3], other: [f32; 3], share: f32| {
        let share = share.clamp(0.0, 1.0);
        std::array::from_fn(|part| (one[part] + (other[part] - one[part]) * share).round() as u8)
    };
    let warm = celsius as f32;
    Colour(match celsius {
        ..0 => between(UNKNOWN, UNKNOWN, 0.0),
        0..45 => between(COLD, MILD, (warm - 30.0) / 15.0),
        _ => between(MILD, HOT, (warm - 45.0) / 30.0),
    })
}

impl PartsView {
    fn shown(&self) -> Vec<Shown> {
        let shown = |&celsius: &i32| Shown {
            lit: true,
            pattern: Pattern::Fixed,
            colour: heat(celsius),
            period_ms: 1000,
            brightness: 0.8,
            span: (0.0, 1.0),
            scene: None,
            typed: false,
            still: false,
            alone: false,
        };
        self.heats.iter().map(shown).collect()
    }
}

impl Controller {
    /// What the page says of each part changed, or its section opened or closed.
    pub(crate) fn parts_are(&mut self, heats: [i32; PARTS.len()], open: bool) {
        (self.parts.heats, self.parts.open) = (heats, open);
        self.play_parts();
    }

    pub(crate) fn play_parts(&mut self) {
        let view = &self.levels_view;
        if view.page != crate::HARDWARE_PAGE || !self.parts.open {
            self.parts.scene.leave();
            return;
        }
        if !view.focused || view.minimized {
            let (time, since) = self.parts.scene.pause(1000);
            self.paint_parts(time, since);
        } else if self.parts.scene.start(Self::next_parts) {
            self.next_parts();
        }
    }

    fn next_parts(&mut self) {
        let (time, since) = self.parts.scene.tick();
        // The fans always turn.
        self.paint_parts(time, since);
    }

    fn paint_parts(&mut self, time: std::time::Duration, since: std::time::Duration) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let host = window.global::<Host>();
        let build = |_: &crate::Paint<'_>, scale: f32| rig::open_case(&PARTS, scale);
        if let Some(height) = self.parts.scene.lay_out(&window, Vec::new(), build) {
            host.set_tower_height(height);
            host.set_spots(slint::ModelRc::new(slint::VecModel::from(
                self.parts.scene.places().to_vec(),
            )));
        }
        let shown = self.parts.shown();
        if let Some(picture) = self.parts.scene.paint(&shown, time, since) {
            host.set_tower(picture);
        }
    }
}

pub fn connect(window: &AppWindow) {
    let host = window.global::<Host>();
    host.on_heat(|celsius| {
        let Colour([red, green, blue]) = heat(celsius);
        slint::Color::from_rgb_u8(red, green, blue)
    });
    host.on_arrange(|width| {
        // Slint may ask while the controller updates the window.
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            crate::with_controller(|controller| {
                controller.parts.scene.width = width;
                controller.play_parts();
            });
        });
    });
    host.on_parts(|open, processor, graphics, memory, cooling, board| {
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            crate::with_controller(|controller| {
                controller.parts_are([processor, graphics, memory, cooling, board, board], open);
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hotter_the_warmer_its_colour() {
        let red = |celsius| heat(celsius).0[0];
        let blue = |celsius| heat(celsius).0[2];
        assert!(red(30) < red(60) && red(60) < red(75) && blue(30) > blue(60) && blue(60) > blue(75));
        assert_eq!(heat(-1), heat(-40));
        assert_eq!(heat(75), heat(110));
    }

    #[test]
    fn every_part_is_drawn() {
        let rig = rig::open_case(&PARTS, 0.5).unwrap();
        assert_eq!((rig.devices.len(), rig.places.len()), (PARTS.len(), PARTS.len()));
        assert!(PartsView::default().shown().len() == PARTS.len());
    }
}
