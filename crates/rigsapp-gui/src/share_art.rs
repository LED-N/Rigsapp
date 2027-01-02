//! What a shared setting looks like (`share_page.rs`): the keyboard in its colours, the keys that
//! were changed, its small screen, or the device it is for.

use std::time::Duration;

use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_core::keyboard_setup::{Setup, Touch};
use rigsapp_core::light_show::{self, Colour, Light, Moment, Point, Show, Stage};
use rigsapp_core::screen::{self, Screen};
use rigsapp_devices::keys;
use rigsapp_devices::profiles::DeviceSettings;
use rigsapp_devices::shared::Piece;
use slint::{Color, Global, Image, Model, ModelRc, SharedString, VecModel};

use crate::keys::Caps;
use crate::view::{light, setup};
use crate::{AppWindow, Gear, KeyCap, Theme, drawings};

/// `kind`: "keys", "depth", "screen", or the kind of a device ("mouse", "microphone"…).
#[derive(Default)]
pub struct Art {
    pub kind: &'static str,
    /// The drawing of this very model; empty: the one of its kind.
    pub drawing: SharedString,
    pub keys: ModelRc<KeyCap>,
    /// The size of the keyboard's layout, in keys.
    pub columns: f32,
    pub rows: f32,
    pub screen: Image,
    /// Where the keys act, in millimetres.
    pub depth: f32,
    /// The colour of the keys together.
    pub glow: Color,
}

pub fn of(piece: &Piece, db: &DeviceDb, window: &AppWindow) -> Art {
    match piece {
        Piece::Profile { profile, .. } => profile
            .devices
            .iter()
            .find_map(|(id, light)| keys_art(db.find_id(id)?, |spec| settings_colours(spec, light)))
            .unwrap_or_else(|| plugged("microphone", window)),
        Piece::Lights { keyboard, light, .. } => db
            .find_id(keyboard)
            .and_then(|spec| keys_art(spec, |spec| settings_colours(spec, light)))
            .unwrap_or_else(|| of_kind("keyboard")),
        Piece::Keyboard { keyboard, part, .. } => {
            let mut setup = Setup::default();
            setup.set(part.clone());
            setup_art(db.find_id(keyboard), &setup, window)
        }
        Piece::KeyboardGame { keyboard, setup, .. } => setup_art(db.find_id(keyboard), setup, window),
        Piece::Controller { .. } | Piece::ControllerGame { .. } => plugged("gamepad", window),
        Piece::Voice { .. } => plugged("microphone", window),
        Piece::Mouse { model, .. } => Art {
            drawing: drawings::named("mouse", model).map_or("", |drawing| drawing.id).into(),
            ..of_kind("mouse")
        },
        Piece::Action { .. } | Piece::Macro { .. } => Art::default(),
    }
}

fn of_kind(kind: &'static str) -> Art {
    Art { kind, ..Art::default() }
}

/// The first device of this kind that the user has.
pub fn first(kind: &str, window: &AppWindow) -> Option<Gear> {
    window.get_navigation().iter().find(|gear| gear.kind == kind)
}

fn plugged(kind: &'static str, window: &AppWindow) -> Art {
    Art {
        drawing: first(kind, window).map(|gear| gear.model).unwrap_or_default(),
        ..of_kind(kind)
    }
}

/// What shows best of it: its colours, its screen, its keys, how deep they act.
fn setup_art(spec: Option<&DeviceSpec>, setup: &Setup, window: &AppWindow) -> Art {
    let Some(spec) = spec else { return of_kind("keyboard") };
    let art = match setup {
        Setup { light: Some(light), .. } => keys_art(spec, |spec| light_colours(spec, light)),
        Setup {
            screen: Some(screen), ..
        } => screen_art(screen),
        Setup {
            shortcuts: Some(shortcuts),
            ..
        } => {
            let layers = [&shortcuts.normal, &shortcuts.function, &shortcuts.second];
            let changed =
                |id: &str| layers.iter().any(|layer| layer.contains_key(id)) || shortcuts.fn_key.as_deref() == Some(id);
            keys_art(spec, |spec| lit_keys(spec, window, changed))
        }
        // Those that act elsewhere than the others say more than how deep.
        Setup { touch: Some(touch), .. } if !touch.keys.is_empty() => {
            keys_art(spec, |spec| lit_keys(spec, window, |id| touch.keys.contains_key(id)))
        }
        Setup { touch: Some(touch), .. } => Some(depth_art(touch)),
        _ => None,
    };
    art.unwrap_or_else(|| of_kind("keyboard"))
}

fn depth_art(touch: &Touch) -> Art {
    Art {
        depth: f32::from(touch.every.press) / 10.0,
        ..of_kind("depth")
    }
}

/// A keyboard in the colours a profile gives it; `None` for these: none lit.
pub fn keyboard(spec: &DeviceSpec, settings: Option<&DeviceSettings>) -> Art {
    let none = DeviceSettings::default();
    let rainbow = settings.is_some_and(|settings| {
        let usual = light_show::preset("rainbow");
        matches!(settings.effects.layers.as_slice(), [layer] if Some(&layer.effect) == usual.as_ref())
    });
    let colours = |spec: &DeviceSpec| {
        let mut colours = settings_colours(spec, settings.unwrap_or(&none));
        if rainbow {
            colours.iter_mut().for_each(|colour| *colour = light::soft(*colour));
        }
        colours
    };
    keys_art(spec, colours).unwrap_or_else(|| of_kind("keyboard"))
}

fn screen_art(screen: &Screen) -> Option<Art> {
    let facts = screen::sample(rigsapp_core::language::is_french());
    let canvas = screen.pages.first()?.draw(&facts);
    Some(Art {
        screen: setup::image_of(&canvas),
        ..of_kind("screen")
    })
}

fn keys_art(spec: &DeviceSpec, colours: impl Fn(&DeviceSpec) -> Vec<Colour>) -> Option<Art> {
    let (columns, rows) = spec.key_area()?;
    let colours = colours(spec);
    let mean = |channel: usize| {
        let sum: usize = colours.iter().map(|Colour(rgb)| usize::from(rgb[channel])).sum();
        u8::try_from(sum / colours.len().max(1)).unwrap_or(u8::MAX)
    };
    let glow = Color::from_rgb_u8(mean(0), mean(1), mean(2));
    let words = Caps::now();
    let caps = spec.keys.iter().zip(colours).filter_map(|(key, colour)| {
        let place = key.at?;
        let mut cap = KeyCap {
            key: key.id.as_str().into(),
            label: words
                .as_ref()
                .and_then(|words| words.label(&key.id))
                .unwrap_or_else(|| key.label().to_owned())
                .into(),
            placed: true,
            x: place.x,
            y: place.y,
            w: place.w,
            h: place.h,
            ..KeyCap::default()
        };
        light::paint(&mut cap, colour);
        Some(cap)
    });
    Some(Art {
        keys: ModelRc::new(VecModel::from(caps.collect::<Vec<_>>())),
        columns,
        rows,
        glow,
        drawing: drawings::of_device("keyboard", &spec.id, &spec.name)
            .map_or("", |drawing| drawing.id)
            .into(),
        ..of_kind("keys")
    })
}

/// One moment of the effects, over the still colours.
fn frame(spec: &DeviceSpec, still: &[Colour], show: &Show) -> Vec<Colour> {
    let keys = spec.keys.iter().zip(still).map(|(key, colour)| {
        let point = key.at.map_or(Point { x: 0.0, y: 0.0 }, |at| Point {
            x: at.x + at.w / 2.0,
            y: at.y + at.h / 2.0,
        });
        (key.id.as_str(), point, *colour)
    });
    let period = show.layers.first().map_or(0, |layer| layer.effect.period_ms);
    // Where every effect is lit; the sound and the screen are made up, as on the Keyboard page.
    let time = Duration::from_millis(u64::from(period) / 2);
    let mirrored = light::invented_screen(time.as_secs_f32());
    Stage::new(keys, show).frame(&Moment {
        time,
        sound: light::invented_sound(time.as_secs_f32()),
        mirrored: Some(&mirrored),
        ..Moment::default()
    })
}

fn settings_colours(spec: &DeviceSpec, settings: &DeviceSettings) -> Vec<Colour> {
    let changes = keys::parse_pairs(spec, &settings.colours).unwrap_or_default();
    let still: Vec<Colour> = spec
        .keys
        .iter()
        .map(|key| {
            let last = changes.iter().rev().find(|(leds, _)| leds.contains(&key.led));
            last.map_or(Colour::BLACK, |(_, colour)| {
                Colour([colour.red, colour.green, colour.blue])
            })
        })
        .collect();
    frame(spec, &still, &settings.effects)
}

fn light_colours(spec: &DeviceSpec, light: &Light) -> Vec<Colour> {
    let colour = |id: &str| light.keys.get(id).copied().unwrap_or(Colour::BLACK);
    let still: Vec<Colour> = spec.keys.iter().map(|key| colour(&key.id)).collect();
    frame(spec, &still, &light.show)
}

/// The keys a setting is about, in the application's violet.
fn lit_keys(spec: &DeviceSpec, window: &AppWindow, lit: impl Fn(&str) -> bool) -> Vec<Colour> {
    let accent = Theme::get(window).get_accent();
    let accent = Colour([accent.red(), accent.green(), accent.blue()]);
    let colour = |id: &str| if lit(id) { accent } else { Colour::BLACK };
    spec.keys.iter().map(|key| colour(&key.id)).collect()
}
