//! A keyboard of the device base as a stage for lighting effects ([`rigsapp_core::light_show`],
//! which knows only places and colours): where its keys are, which key a press is, and a frame
//! as the colours to send.

use std::time::Duration;

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_core::light_show::{Colour, Moment, Point, Show, Stage};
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
        Family::Hidpp | Family::CorsairNxp | Family::Rongyuan => None,
    };
    spec.keys.iter().position(|key| usage_of(key.led) == Some(usage))
}

/// What to show while nothing plays the effects: the picture in the middle of their first
/// round (breathing starts in the dark).
pub fn first_picture(spec: &DeviceSpec, still: &KeyColours, show: &Show) -> KeyColours {
    let Some(first) = show.layers.first() else {
        return still.clone();
    };
    let moment = Moment {
        time: Duration::from_millis(u64::from(first.effect.period_ms) / 2),
        ..Moment::default()
    };
    painted(spec, &stage(spec, still, show).frame(&moment))
}
