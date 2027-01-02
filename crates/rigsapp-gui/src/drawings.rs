//! The drawings of the models that have their own (`drawings/README.md`), found by the device's
//! id or by the name it gives. They stay packed in the program: only those shown are unpacked and
//! handed to the window.

use std::{fmt::Write, io::Read, sync::OnceLock};

use flate2::read::DeflateDecoder;
use slint::Color;

use crate::{DrawnModel, LivePart, LiveShape, outline, shapes};

include!(concat!(env!("OUT_DIR"), "/drawings.rs"));

/// Some of the materials of `build_drawings.rs`, by their places there.
const WHEEL: u8 = 5;
const RIBS: u8 = 6;
pub const ACCENT: u8 = 7;
pub const LED: u8 = 13;
const LENS: u8 = 15;
/// From here on: a colour of the part's own.
pub const FILLED: i32 = 28;
pub const LINE: i32 = 29;

pub struct Model {
    pub id: &'static str,
    pub kind: &'static str,
    pub names: &'static [&'static str],
    /// What to call it: a microphone's only.
    pub title: &'static str,
    pub width: f32,
    pub height: f32,
    /// Its parts, one per line (`build_drawings.rs`), and the same once asked for.
    packed: &'static [u8],
    parts: OnceLock<Vec<Part>>,
}

pub struct Part {
    pub id: String,
    pub material: u8,
    pub colour: u32,
    pub line: f32,
    /// Left, top, width, height.
    pub bounds: [f32; 4],
    pub path: String,
}

/// The drawing of this id.
pub fn of(id: &str) -> Option<&'static Model> {
    // The same body sold with other insides.
    let id = match id {
        "g203-2" | "g203-prodigy" => "g203",
        "g502x-wired" => "g502x",
        id => id,
    };
    MODELS
        .binary_search_by(|model| model.id.cmp(id))
        .ok()
        .map(|at| &MODELS[at])
}

pub fn all() -> &'static [Model] {
    &MODELS
}

/// The drawing of a device of this kind (empty: not known) that calls itself `name`.
pub fn named(kind: &str, name: &str) -> Option<&'static Model> {
    let name = name.to_lowercase();
    MODELS
        .iter()
        .filter(|model| kind.is_empty() || model.kind == kind)
        .flat_map(|model| model.names.iter().map(move |known| (model, *known)))
        .filter(|(_, known)| holds(&name, known))
        .max_by_key(|(_, known)| known.len())
        .map(|(model, _)| model)
}

/// The drawing of a device of the base: by its id, else by its name. Another kind of device may
/// have the same id: a keyboard and a controller are both called Apex 5.
pub fn of_device(kind: &str, id: &str, name: &str) -> Option<&'static Model> {
    of(id).filter(|model| model.kind == kind).or_else(|| named(kind, name))
}

/// Whether `name` holds `known` as whole words: "g502" is not in "g5020".
fn holds(name: &str, known: &str) -> bool {
    name.match_indices(known).any(|(at, _)| {
        let inside = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        !inside(name[..at].chars().next_back()) && !inside(name[at + known.len()..].chars().next())
    })
}

impl Model {
    pub fn parts(&self) -> &[Part] {
        self.parts.get_or_init(|| {
            let mut lines = String::new();
            // The build wrote it, and a test unpacks every drawing.
            DeflateDecoder::new(self.packed)
                .read_to_string(&mut lines)
                .expect("a packed drawing");
            lines.lines().filter_map(unpacked).collect()
        })
    }

    pub fn part(&self, id: &str) -> Option<&Part> {
        self.parts().iter().find(|part| part.id == id)
    }

    /// Where a part shows (0 to 1 of the drawing): a point on it, for the line to its label.
    pub fn place(&self, id: &str) -> Option<(f32, f32)> {
        let (x, y) = shapes::middle(&outline::points(&self.part(id)?.path));
        Some((x / self.width, y / self.height))
    }
}

/// One line of a packed drawing.
fn unpacked(line: &str) -> Option<Part> {
    let mut fields = line.split('\t');
    let id = fields.next()?.to_owned();
    let material = fields.next()?.parse().ok()?;
    let colour = fields.next()?.parse().ok()?;
    let mut number = || fields.next()?.parse::<f32>().ok();
    let line = number()?;
    let bounds = [number()?, number()?, number()?, number()?];
    Some(Part {
        id,
        material,
        colour,
        line,
        bounds,
        path: path(fields.next()?),
    })
}

/// The path whose steps, in tenths, the build wrote.
fn path(steps: &str) -> String {
    let mut path = String::with_capacity(steps.len() * 2);
    let (mut x, mut y) = (0i32, 0i32);
    let mut rest = steps;
    while let Some(command) = rest.chars().next() {
        rest = &rest[command.len_utf8()..];
        let end = rest.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(rest.len());
        path.push(command);
        for (place, step) in rest[..end]
            .split(' ')
            .filter_map(|step| step.parse::<i32>().ok())
            .enumerate()
        {
            let across = command == 'H' || (command != 'V' && place % 2 == 0);
            let at = if across { &mut x } else { &mut y };
            *at += step;
            let space = if place == 0 { "" } else { " " };
            let sign = if *at < 0 { "-" } else { "" };
            let (whole, tenth) = (at.abs() / 10, at.abs() % 10);
            // Writing in a string does not fail.
            let _ = write!(path, "{space}{sign}{whole}");
            if tenth != 0 {
                let _ = write!(path, ".{tenth}");
            }
        }
        rest = &rest[end..];
    }
    path
}

/// The size of a model's drawing; 0 if it has none of its own.
pub fn drawn(id: &str) -> DrawnModel {
    of(id).map_or_else(DrawnModel::default, |model| DrawnModel {
        id: model.id.into(),
        units: model.width,
        tall: model.height,
    })
}

/// What moves on the drawing of a device, if something does.
pub fn live(id: &str) -> LivePart {
    of(id).and_then(moving).unwrap_or_default()
}

fn moving(model: &Model) -> Option<LivePart> {
    let (kind, material) = match model.kind {
        "mouse" => return wheel(model),
        "microphone" => ("led", LED),
        "webcam" => ("lens", LENS),
        _ => return None,
    };
    let area = |part: &Part| part.bounds[2] * part.bounds[3];
    // The smallest: the glass itself, not the ring around it.
    let part = model
        .parts()
        .iter()
        .filter(|part| part.material == material)
        .min_by(|one, other| area(one).total_cmp(&area(other)))?;
    let [x, y, w, h] = part.bounds;
    // A strip of light is no lamp that breathes.
    if material == LED && (w > 24.0 || h > 24.0) {
        return None;
    }
    Some(LivePart {
        kind: kind.into(),
        x,
        y,
        w,
        h,
        ..LivePart::default()
    })
}

/// The wheel of a mouse whose ribs are drawn: what moves when it turns. A smooth one shows nothing.
fn wheel(model: &Model) -> Option<LivePart> {
    let parts = model.parts();
    let middle = model
        .part("middle")
        .or_else(|| parts.iter().find(|part| part.material == WHEEL))?;
    let [left, top, width, height] = middle.bounds;
    let here = |part: &Part| {
        let [x, y, w, _] = part.bounds;
        x >= left - 2.0 && x + w <= left + width + 2.0 && y >= top - 2.0 && y < top + height
    };
    // Some are drawn in one part, others in one part each.
    let (index, count, lines, pitch) = (0..parts.len())
        .filter(|index| here(&parts[*index]))
        .find_map(|index| {
            let first = &parts[index];
            let line = [i32::from(RIBS), FILLED, LINE].contains(&first.material.into());
            let alike = |part: &&Part| {
                let same = (part.material, part.colour) == (first.material, first.colour);
                here(part) && same && (part.line - first.line).abs() < 0.05
            };
            // Lines or thin bars, never what can be pressed.
            line.then_some(())?;
            let run: Vec<&str> = parts[index..]
                .iter()
                .take_while(alike)
                .map(|part| part.path.as_str())
                .collect();
            let lines = run.concat();
            let pitch = pitch(&lines)?;
            Some((index, run.len(), lines, pitch))
        })?;
    let ribs = &parts[index];
    let tall = outline::points(&lines)
        .iter()
        .map(|point| point.1)
        .fold(f32::MIN, f32::max)
        - ribs.bounds[1];
    // What they are drawn on, then what covers them.
    let body = parts[..index]
        .iter()
        .rfind(|part| here(part) && part.bounds[3] > tall * 0.8)?;
    let [x, y, w, h] = body.bounds;
    let over = parts.get(index + count).filter(|part| {
        let [left, top, width, height] = part.bounds;
        part.id.is_empty() && left >= x && left + width <= x + w && top >= y && top + height <= y + h
    });
    let shape = |part: &Part| LiveShape {
        path: part.path.as_str().into(),
        material: part.material.into(),
        own: Color::from_argb_encoded(0xFF00_0000 | part.colour),
        line: part.line,
    };
    Some(LivePart {
        kind: "wheel".into(),
        x,
        y,
        w,
        h,
        body: shape(body),
        ribs: LiveShape {
            path: lines.into(),
            ..shape(ribs)
        },
        over: over.map(shape).unwrap_or_default(),
        pitch,
    })
}

/// How far apart the lines of these ribs are; none for the path of anything else.
fn pitch(path: &str) -> Option<f32> {
    let starts: Vec<f32> = path
        .split('M')
        .skip(1)
        .filter_map(|line| outline::points(&format!("M{line}")).first().map(|point| point.1))
        .collect();
    let pitch = starts.iter().map(|y| y - starts[0]).find(|down| *down > 0.5)?;
    (starts.len() > 2).then_some(pitch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rigsapp_core::device_db::{DeviceDb, View};

    #[test]
    fn every_drawing_is_found_by_its_id_and_each_of_its_names() {
        assert!(MODELS.is_sorted_by(|one, next| one.id < next.id));
        for model in &MODELS {
            assert!(!model.parts().is_empty());
            assert_eq!(of(model.id).map(|found| found.id), Some(model.id));
            for name in model.names {
                let found = named(model.kind, name).map(|found| found.id);
                assert_eq!(found, Some(model.id), "{name}");
            }
            for part in model.parts() {
                let [x, y, width, height] = part.bounds;
                let inside =
                    x >= -3.0 && y >= -3.0 && x + width <= model.width + 3.0 && y + height <= model.height + 3.0;
                assert!(inside, "a part of {} goes out of it: {}", model.id, part.path);
            }
        }
        assert!(named("mouse", "Unknown mouse").is_none());
        assert!(holds("logitech g502 hero", "g502") && !holds("g5020", "g502"));
    }

    #[test]
    fn the_wheel_of_every_mouse_turns() {
        let still: Vec<_> = MODELS
            .iter()
            .filter(|model| model.kind == "mouse" && live(model.id).kind.is_empty())
            .map(|model| model.id)
            .collect();
        // Balls, pads, and wheels without ribs: turning, they would look the same.
        let smooth = [
            "acervero",
            "any-mouse",
            "exgpro",
            "expertmouse",
            "m4",
            "magicmouse",
            "magictrackpad",
            "milktea",
            "mobile1850",
            "mxt3dr",
            "orbit",
            "ploopyadept",
            "ploopyclassic2",
            "q9",
            "sovos",
            "surfacearc",
            "surfacemouse",
            "tarios",
            "verticald",
        ];
        assert_eq!(still, smooth);
    }

    #[test]
    fn a_path_is_read_back_from_its_steps() {
        assert_eq!(
            path("M100 -5H20V25C1 2 3 4 5 -300Z"),
            "M10 -0.5H12V2C12.1 2.2 12.4 2.6 12.9 -27.4Z"
        );
    }

    #[test]
    fn a_drawing_shows_every_button_seen_from_above() {
        for spec in DeviceDb::builtin().unwrap().devices() {
            let Some(model) = of(&spec.id) else { continue };
            for button in &spec.buttons {
                if button.position.as_ref().is_some_and(|at| at.view == View::Top) {
                    assert!(model.part(&button.id).is_some(), "{} of {}", button.id, spec.id);
                }
            }
        }
    }
}
