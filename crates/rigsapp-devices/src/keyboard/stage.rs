//! A keyboard of the device base as a stage for lighting effects ([`rigsapp_core::light_show`],
//! which knows only places and colours): where its keys are, which key a press is, and a frame
//! as the colours to send.

use std::time::Duration;

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_core::light_show::{Colour, Moment, Point, Show, Stage, alone};
use rigsapp_core::onboard_profile::OnboardLight;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::key_colours::KeyColours;
use rigsapp_hid::{corsair_nxp::live, fnatic_streak, steelseries_apex};

use crate::open::Family;

/// The keys of `spec`, in the order of its file, over these still colours.
pub fn stage(spec: &DeviceSpec, still: &KeyColours, show: &Show) -> Stage {
    let keys = spec.keys.iter().map(|key| {
        // A key without a place on the drawing: in the corner.
        let point = key.at.as_ref().map_or(Point { x: 0.0, y: 0.0 }, |at| Point {
            x: at.x + at.w / 2.0,
            y: at.y + at.h / 2.0,
        });
        let colour = still.get(key.led).unwrap_or(Rgb::BLACK);
        (key.id.as_str(), point, Colour([colour.red, colour.green, colour.blue]))
    });
    Stage::new(keys, show)
}

/// A frame of [`stage`], as the keyboard takes it.
pub fn painted(spec: &DeviceSpec, frame: &[Colour]) -> KeyColours {
    let mut colours = KeyColours::default();
    for (key, Colour([red, green, blue])) in spec.keys.iter().zip(frame) {
        colours.set(key.led, Rgb::new(*red, *green, *blue));
    }
    colours
}

/// The key of `spec` (its place in the file) that types HID usage `usage`.
pub fn key_of_usage(spec: &DeviceSpec, usage: u8) -> Option<usize> {
    let board = steelseries_apex::Board::of(spec.product_id);
    let corsair = live::Board::of(spec.product_id);
    let usage_of = |led| match Family::of(spec.protocol) {
        Family::Apex => board?.usage_of(led),
        Family::CorsairLive => corsair?.usage_of(led),
        Family::Streak => fnatic_streak::usage_of(led),
        Family::CorsairNxp => live::usage_of(led),
        Family::Hidpp | Family::Rongyuan => None,
    };
    spec.keys.iter().position(|key| usage_of(key.led) == Some(usage))
}

/// `show` as an effect the keyboard plays by itself ([`alone`]); `idle`: its idle lighting;
/// `None`: a still picture is the nearest it can show, with the colour of each key.
pub fn own_effect(spec: &DeviceSpec, show: &Show, idle: bool, brightness: u8) -> Option<OnboardLight> {
    let dimmed = |Colour([red, green, blue])| {
        Colour(steelseries_apex::dimmed(Rgb::new(red, green, blue), brightness).to_bytes())
    };
    if brightness == 0 {
        return None;
    }
    if let (Some(reaction), false) = (show.reaction, idle) {
        return Some(alone::answer(reaction, dimmed));
    }
    let effect = match (&show.idle, show.layers.as_slice()) {
        (Some(rest), _) if idle => rest.effect.as_ref()?,
        (_, [layer]) if spec.keys.iter().all(|key| layer.keys.contains(&key.id)) => &layer.effect,
        _ => return None,
    };
    alone::nearest(effect, brightness, dimmed)
}

/// `show` without its answer to a press, which leaves the other keys of a keyboard that plays
/// alone dark: for a look every device shows, which would be gone from it.
pub fn without_presses(show: &Show) -> Show {
    Show {
        reaction: None,
        ..show.clone()
    }
}

/// The moment of `show` that stands for it when it cannot move: that of its first effect.
pub fn still_moment(show: &Show) -> Duration {
    let first = show.layers.first().map_or(0, |layer| layer.effect.still_ms());
    Duration::from_millis(first)
}

/// What to show while nothing plays the effects: the picture that stands for them.
pub fn first_picture(spec: &DeviceSpec, still: &KeyColours, show: &Show) -> KeyColours {
    if show.layers.is_empty() {
        return still.clone();
    }
    let moment = Moment {
        time: still_moment(show),
        ..Moment::default()
    };
    painted(spec, &stage(spec, still, show).frame(&moment))
}
