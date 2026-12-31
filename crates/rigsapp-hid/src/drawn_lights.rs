//! Lights drawn by Rigsapp, for the devices that show pictures instead of effects of their own
//! (Corsair, HyperX, coolers): the colour of each light at a moment. No I/O.

use rigsapp_core::light_show::{Colour, Point};

use crate::color::Rgb;
use crate::logitech_hidpp20::{Direction, Light, LightKind, Lights};
use crate::razer::keys::place_of;

/// How often a moving picture is sent.
pub const FRAME_MS: u32 = 50;
const BLACK: Rgb = Rgb::new(0, 0, 0);
/// How many columns a rainbow spreads over.
pub(crate) const SPREAD: f32 = 22.0;
/// How many rows a scene does.
const ROWS: f32 = 6.0;

/// A light: its number, where its colour is sent, where it is on the device.
pub(crate) struct Lamp {
    pub number: u8,
    pub at: u8,
    pub x: f32,
    pub y: f32,
}

const KINDS: [LightKind; 5] = [
    LightKind::Off,
    LightKind::Colours,
    LightKind::Breathing,
    LightKind::Cycle,
    LightKind::Wave,
];

/// What the user can choose from; `None`: there is no light.
pub(crate) fn choices(lamps: &[Lamp]) -> Option<Lights> {
    let mut numbers: Vec<u8> = lamps.iter().map(|lamp| lamp.number).collect();
    numbers.sort_unstable();
    numbers.dedup();
    let kinds = if numbers.len() > 1 { &KINDS[..] } else { &KINDS[..4] };
    (!numbers.is_empty()).then(|| Lights::drawn(kinds, numbers).painted())
}

/// The same for the keys of a keyboard, by Rigsapp's numbers.
pub(crate) fn of_keys(mut keys: Vec<u8>) -> Lights {
    keys.sort_unstable();
    keys.dedup();
    Lights::drawn(&KINDS, keys).painted()
}

/// Whether the picture changes by itself.
pub fn moves(light: &Light) -> bool {
    if let Light::Painted { scene, .. } = light {
        return scene.scene().ground().moves();
    }
    matches!(
        light,
        Light::Breathing { period_ms: 1.., .. }
            | Light::Cycle { period_ms: 1.., .. }
            | Light::Wave { period_ms: 1.., .. }
    )
}

fn dimmed(colour: Rgb, share: f32) -> Rgb {
    let [r, g, b] = colour
        .to_bytes()
        .map(|part| (f32::from(part) * share.clamp(0.0, 1.0)).round() as u8);
    Rgb::new(r, g, b)
}

/// `turn`: 0 to 1 around the wheel of colours.
pub(crate) fn rainbow(turn: f32) -> Rgb {
    let sixth = turn.rem_euclid(1.0) * 6.0;
    let part = |shift: f32| {
        let at = (sixth + shift).rem_euclid(6.0);
        ((at - 3.0).abs() - 1.0).clamp(0.0, 1.0)
    };
    let [r, g, b] = [part(0.0), part(4.0), part(2.0)].map(|part| (part * 255.0).round() as u8);
    Rgb::new(r, g, b)
}

pub(crate) fn colour_of(lamp: &Lamp, light: &Light, ms: u64) -> Rgb {
    let turn = |period_ms: u16| match u64::from(period_ms) {
        0 => 0.0,
        period => (ms % period) as f32 / period as f32,
    };
    let share = |brightness: u8| f32::from(brightness) / 100.0;
    match light {
        Light::Colours { everywhere, keys } => {
            let own = keys.iter().rev().find(|(number, _)| *number == lamp.number);
            own.map_or(*everywhere, |(_, own)| *own)
        }
        Light::Breathing {
            colour,
            period_ms,
            brightness,
        } => {
            let breath = (1.0 - (turn(*period_ms) * std::f32::consts::TAU).cos()) / 2.0;
            dimmed(*colour, breath * share(*brightness))
        }
        Light::Cycle { period_ms, brightness } => dimmed(rainbow(turn(*period_ms)), share(*brightness)),
        Light::Wave {
            period_ms,
            brightness,
            direction,
        } => {
            let across = match direction {
                Direction::Right => -lamp.x,
                Direction::Left => lamp.x,
                Direction::Down => -lamp.y * 3.0,
                Direction::Up => lamp.y * 3.0,
                Direction::Outwards => -(lamp.x - SPREAD / 2.0).abs() * 2.0,
            };
            dimmed(rainbow(turn(*period_ms) + across / SPREAD), share(*brightness))
        }
        Light::Painted {
            scene,
            period_ms,
            brightness,
        } => {
            // As if every device were a part of one keyboard.
            let canvas = scene.canvas(
                (*period_ms).into(),
                |colour| Colour::BLACK.toward(colour, share(*brightness)),
                (SPREAD, ROWS),
            );
            let number = usize::from(lamp.number) * 256 + usize::from(lamp.at) + lamp.x as usize;
            let Colour([r, g, b]) = canvas.at(number, Point { x: lamp.x, y: lamp.y }, ms);
            Rgb::new(r, g, b)
        }
        _ => BLACK,
    }
}

/// How many keys a keyboard has at least for a scene to be worth drawing on it.
const KEYBOARD: usize = 40;

/// Whether these keys, by Rigsapp's numbers, make a keyboard to draw a scene on.
pub fn is_a_keyboard(keys: &[u8]) -> bool {
    keys.iter().filter(|key| place_of(key_usage(**key)).is_some()).count() >= KEYBOARD
}

/// The HID usage of a key, from Rigsapp's number.
fn key_usage(key: u8) -> u8 {
    match key {
        104..=111 => key + 0x78,
        _ => key.saturating_add(3),
    }
}

/// `light` on the keys of a keyboard that has no picture of its own, `ms` after it began. The lights
/// that are no key go in its corner.
pub fn on_keys(keys: &[u8], light: &Light, ms: u64) -> Vec<(u8, Rgb)> {
    let lamp = |&number: &u8| {
        let (row, column) = place_of(key_usage(number)).unwrap_or_default();
        let lamp = Lamp {
            number,
            at: number,
            x: column.into(),
            y: row.into(),
        };
        (number, colour_of(&lamp, light, ms))
    };
    keys.iter().map(lamp).collect()
}

/// The moment of a scene that stands for it, on a device nothing draws it on.
pub(crate) fn still_on_keys(keys: &[u8], light: &Light) -> Light {
    let ms = match light {
        Light::Painted { scene, period_ms, .. } => {
            let canvas = scene.canvas((*period_ms).into(), |colour| colour, (SPREAD, ROWS));
            canvas.still_ms()
        }
        _ => 0,
    };
    Light::Colours {
        everywhere: BLACK,
        keys: on_keys(keys, light, ms),
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_core::light_show::{Painted, SCENES};

    use super::*;

    #[test]
    fn a_scene_is_painted_across_the_lights() {
        let lamps: Vec<Lamp> = (0..20)
            .map(|at| Lamp {
                number: at,
                at,
                x: f32::from(at),
                y: 2.0,
            })
            .collect();
        assert!(
            choices(&lamps)
                .unwrap()
                .kinds()
                .iter()
                .all(|kind| *kind != LightKind::Painted)
        );
        for scene in SCENES {
            let light = |brightness| Light::Painted {
                scene: Painted::new(scene),
                period_ms: 3000,
                brightness,
            };
            assert!(choices(&lamps).unwrap().accepts(&light(100)), "{}", scene.id);
            let picture =
                |light: &Light, ms| -> Vec<Rgb> { lamps.iter().map(|lamp| colour_of(lamp, light, ms)).collect() };
            let changes = (1..20).any(|turn| picture(&light(100), turn * 370) != picture(&light(100), 0));
            assert_eq!(changes, moves(&light(100)), "{}", scene.id);
            assert!(
                picture(&light(0), 700).iter().all(|colour| *colour == BLACK),
                "{}",
                scene.id
            );
        }
    }
}
