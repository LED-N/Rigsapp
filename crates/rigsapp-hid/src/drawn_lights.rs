//! Lights drawn by Rigsapp, for the devices that show pictures instead of effects of their own
//! (Corsair, HyperX, coolers): the colour of each light at a moment. No I/O.

use crate::color::Rgb;
use crate::logitech_hidpp20::{Direction, Light, LightKind, Lights};

/// How often a moving picture is sent.
pub const FRAME_MS: u32 = 50;
const BLACK: Rgb = Rgb::new(0, 0, 0);
/// How many columns a rainbow spreads over.
pub(crate) const SPREAD: f32 = 22.0;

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
    (!numbers.is_empty()).then(|| Lights::drawn(kinds, numbers))
}

/// Whether the picture changes by itself.
pub fn moves(light: &Light) -> bool {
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
        _ => BLACK,
    }
}
