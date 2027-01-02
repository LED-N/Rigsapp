//! The drawing of a keyboard, each of its keys in the colour it has now. What does not move is
//! prepared once per size: the keyboard in the dark, and the points of it that light up. A picture
//! is then a few mixes a point: an effect changes them many times a second.

use std::cell::RefCell;
use std::collections::BTreeSet;

use slint::{Color, Model, ModelExt, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use super::{MARGIN, apart, is_light};
use crate::{KeyCap, KeyName, Paint, drawings, outline};

/// A key is drawn this wide (`litkeys.py`, which wrote the drawings), and its light around it.
const KEY: f32 = 20.0;
/// The lines of light around the keys, and the marks that stand for their names.
const AROUND: f32 = 0.9;
const MARK: f32 = 1.6;
/// The mark on a key that is off.
const OFF: Color = Color::from_rgb_u8(0x8A, 0x90, 0x95);
/// Sizes kept: at the foot of the window, on the page, and those of a window being resized.
const KEPT: usize = 6;

/// Left, top, right, bottom.
type Area = [f32; 4];

/// A point that lights up.
struct Point {
    at: usize,
    /// How much, 0 to 255.
    light: u8,
    /// The key it is on, among those drawn.
    cap: usize,
    /// It is on the key, not around it.
    mark: bool,
}

pub struct Board {
    id: String,
    width: i32,
    named: bool,
    caps: Vec<Area>,
    dark: SharedPixelBuffer<Rgba8Pixel>,
    points: Vec<Point>,
}

thread_local! {
    static BOARDS: RefCell<Vec<Board>> = const { RefCell::new(Vec::new()) };
}

/// The drawing of this keyboard, `width` pixels wide with its margins, in the colours of each key
/// drawn. `named`: the names of the keys are written over it.
pub fn lit(
    paint: &Paint,
    id: &str,
    width: i32,
    named: bool,
    colours: impl FnOnce(&Board) -> Vec<Color>,
) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    BOARDS.with_borrow_mut(|boards| {
        let known = boards
            .iter()
            .position(|board| board.id == id && board.width == width && board.named == named);
        // The last one used is the last one to go.
        let board = match known {
            Some(at) => boards.remove(at),
            None => Board::new(paint, id, width, named)?,
        };
        if boards.len() >= KEPT {
            boards.remove(0);
        }
        let picture = board.picture(&colours(&board));
        boards.push(board);
        Some(picture)
    })
}

/// Where the name of each key is written.
pub fn names(id: &str, keys: &ModelRc<KeyCap>, layout: [f32; 2]) -> ModelRc<KeyName> {
    let names = drawings::of(id).map_or_else(Vec::new, |model| {
        let caps = caps(model);
        let places = places(keys, layout);
        if of_zones(&caps, &places) {
            return Vec::new();
        }
        let mut drawn: Vec<Option<Area>> = vec![None; places.len()];
        for (cap, key) in caps.iter().zip(keys_of(&caps, &places)) {
            let Some(key) = key else { continue };
            // A tall one may be drawn in two parts.
            let [left, top, right, bottom] = drawn[key].unwrap_or(*cap);
            drawn[key] = Some([left.min(cap[0]), top.min(cap[1]), right.max(cap[2]), bottom.max(cap[3])]);
        }
        (0..)
            .zip(drawn)
            .filter_map(|(key, place)| {
                let [left, top, right, bottom] = place?;
                // The front of a key shows under its top, where the name is.
                Some(KeyName {
                    key,
                    x: left,
                    y: top,
                    w: right - left,
                    h: bottom - top - 0.1 * KEY,
                })
            })
            .collect()
    });
    ModelRc::new(VecModel::from(names))
}

/// How far down the drawing goes without the wrist rest under its keys; all of it when it has none.
pub fn foot(id: &str) -> f32 {
    /// The edge of a keyboard under its last row.
    const EDGE: f32 = 7.4;
    drawings::of(id).map_or(1.0, |model| {
        let last = caps(model).iter().map(|cap| cap[3]).fold(0.0, f32::max);
        if last > 0.0 && model.height - last > 2.0 * KEY {
            last + EDGE
        } else {
            model.height
        }
    })
}

/// Where this point of the drawing is in the layout of the keys: as far along the nearest key drawn
/// as it is along that key.
pub fn spot(id: &str, keys: &ModelRc<KeyCap>, layout: [f32; 2], [x, y]: [f32; 2]) -> KeyName {
    let found = drawings::of(id).and_then(|model| {
        let caps = caps(model);
        let (at, &[left, top, right, bottom]) = nearest(&caps, x, y)?;
        let key = keys_of(&caps, &places(keys, layout))[at]?;
        let cap = keys.row_data(key)?;
        let along = |from: f32, to: f32, point: f32| ((point - from) / (to - from)).clamp(0.02, 0.98);
        Some(KeyName {
            key: key as i32,
            x: cap.x + cap.w * along(left, right, x),
            y: cap.y + cap.h * along(top, bottom, y),
            w: 0.0,
            h: 0.0,
        })
    });
    found.unwrap_or(KeyName {
        key: -1,
        ..KeyName::default()
    })
}

impl Board {
    fn new(paint: &Paint, id: &str, width: i32, named: bool) -> Option<Self> {
        let model = drawings::of(id).filter(|_| width > 0)?;
        let margin = MARGIN * model.width;
        let (dark, lights) = apart(
            paint,
            model,
            width,
            margin,
            |part| !(named && is_line(part, MARK)),
            // A key drawn white is lit too.
            |part| is_light(part) || is_line(part, AROUND) || is_line(part, MARK),
        )?;
        let caps = caps(model);
        let across = lights.width() as usize;
        let scale = (model.width + 2.0 * margin) / width as f32;
        let points = lights.as_slice().iter().enumerate().filter(|(_, pixel)| pixel.a > 0);
        let points = points
            .filter_map(|(at, pixel)| {
                let x = ((at % across) as f32 + 0.5) * scale - margin;
                let y = ((at / across) as f32 + 0.5) * scale - margin;
                let (cap, area) = nearest(&caps, x, y)?;
                let inside = 0.08 * KEY;
                Some(Point {
                    at,
                    light: pixel.a,
                    cap,
                    mark: x > area[0] + inside && x < area[2] - inside && y > area[1] + inside && y < area[3] - inside,
                })
            })
            .collect();
        Some(Self {
            id: id.to_owned(),
            width,
            named,
            caps,
            dark,
            points,
        })
    }

    /// The colour of each key drawn; black: off. Called again when one of them changes.
    pub fn colours(&self, keys: &ModelRc<KeyCap>, layout: [f32; 2]) -> Vec<Color> {
        keys.model_tracker().track_row_count_changes();
        let (places, colours): (Vec<_>, Vec<_>) = (0..keys.row_count())
            .map(|at| {
                let key = keys.row_data_tracked(at).unwrap_or_default();
                (place(&key, layout), key.colour)
            })
            .unzip();
        keys_of(&self.caps, &places)
            .into_iter()
            .map(|key| key.map_or(Color::default(), |key| colours[key]))
            .collect()
    }

    fn picture(&self, colours: &[Color]) -> SharedPixelBuffer<Rgba8Pixel> {
        let mut picture = self.dark.clone();
        let pixels = picture.make_mut_slice();
        for point in &self.points {
            let mut colour = colours[point.cap];
            if (colour.red(), colour.green(), colour.blue()) == (0, 0, 0) {
                // What is around it stays in the dark; its name is not drawn here when it is written
                // over it.
                if self.named || !point.mark {
                    continue;
                }
                colour = OFF;
            }
            let pixel = &mut pixels[point.at];
            let light = u32::from(point.light);
            let mix = |dark: u8, lit: u8| ((u32::from(dark) * (255 - light) + u32::from(lit) * light) / 255) as u8;
            pixel.r = mix(pixel.r, colour.red());
            pixel.g = mix(pixel.g, colour.green());
            pixel.b = mix(pixel.b, colour.blue());
            pixel.a = mix(pixel.a, 255);
        }
        picture
    }
}

fn is_line(part: &drawings::Part, width: f32) -> bool {
    i32::from(part.material) == drawings::LINE && (part.line - width).abs() < 0.05
}

/// The keys drawn, from the lines of light around them.
fn caps(model: &drawings::Model) -> Vec<Area> {
    let around = model.parts().iter().filter(|part| is_line(part, AROUND));
    around
        .flat_map(|part| part.path.split_inclusive('Z'))
        .filter_map(|path| {
            let points = outline::points(path);
            let (x, y) = *points.first()?;
            Some(points.iter().fold([x, y, x, y], |[left, top, right, bottom], (x, y)| {
                [left.min(*x), top.min(*y), right.max(*x), bottom.max(*y)]
            }))
        })
        .collect()
}

/// A key in its layout, from the bottom left of it: every keyboard has its keys there, some have
/// more above them than what is drawn as keys. `None`: placed nowhere.
fn place(key: &KeyCap, layout: [f32; 2]) -> Option<Area> {
    let up = layout[1];
    key.placed
        .then_some([key.x, key.y - up, key.x + key.w, key.y + key.h - up])
}

fn places(keys: &ModelRc<KeyCap>, layout: [f32; 2]) -> Vec<Option<Area>> {
    keys.iter().map(|key| place(&key, layout)).collect()
}

/// Its keys light up by zones: far fewer than those drawn.
fn of_zones(caps: &[Area], places: &[Option<Area>]) -> bool {
    places.iter().flatten().count() * 2 < caps.len()
}

/// All of them.
fn whole<'a>(areas: impl Iterator<Item = &'a Area>) -> Option<Area> {
    areas.copied().reduce(|one, next| {
        [
            one[0].min(next[0]),
            one[1].min(next[1]),
            one[2].max(next[2]),
            one[3].max(next[3]),
        ]
    })
}

/// The key of the layout that each key drawn is. The keys of a compact keyboard may be told at
/// their usual places, further apart than they are: then each row is followed along.
fn keys_of(caps: &[Area], places: &[Option<Area>]) -> Vec<Option<usize>> {
    let here = keys_at(caps, places);
    let told = places.iter().flatten().count();
    let lit = |keys: &[Option<usize>]| keys.iter().flatten().collect::<BTreeSet<_>>().len();
    if of_zones(caps, places) || lit(&here) + 3 > told.min(caps.len()) {
        return here;
    }
    let along = keys_along(caps, places);
    if lit(&along) > lit(&here) { along } else { here }
}

/// The same, row by row from the lowest: as far along its row as it is drawn.
fn keys_along(caps: &[Area], places: &[Option<Area>]) -> Vec<Option<usize>> {
    let placed = places
        .iter()
        .enumerate()
        .filter_map(|(at, place)| Some((at, (*place)?)));
    let told = rows(placed.collect(), 1.0);
    let drawn = rows(caps.iter().copied().enumerate().collect(), KEY);
    let mut keys = vec![None; caps.len()];
    for (caps, places) in drawn.iter().zip(&told) {
        let ends = |row: &[(usize, Area)]| (row[0].1[0], row[row.len() - 1].1[2]);
        let ((left, right), (first, last)) = (ends(caps), ends(places));
        for (at, (cap, area)) in caps.iter().enumerate() {
            let x = first + ((area[0] + area[2]) / 2.0 - left) / (right - left).max(1.0) * (last - first);
            let far = |place: &Area| (x - x.clamp(place[0], place[2])).abs();
            let closest = places
                .iter()
                .min_by(|(_, one), (_, next)| far(one).total_cmp(&far(next)));
            keys[*cap] = match caps.len() == places.len() {
                true => Some(places[at].0),
                false => closest.map(|(key, _)| *key),
            };
        }
    }
    keys
}

/// Areas by rows, the lowest first, each from left to right.
fn rows(mut areas: Vec<(usize, Area)>, key: f32) -> Vec<Vec<(usize, Area)>> {
    areas.sort_by(|(_, one), (_, next)| next[3].total_cmp(&one[3]));
    let mut rows: Vec<Vec<(usize, Area)>> = Vec::new();
    for area in areas {
        match rows.last_mut().filter(|row| row[0].1[3] - area.1[3] < 0.5 * key) {
            Some(row) => row.push(area),
            None => rows.push(vec![area]),
        }
    }
    for row in &mut rows {
        row.sort_by(|(_, one), (_, next)| one[0].total_cmp(&next[0]));
    }
    rows
}

/// The same, each at its very place.
fn keys_at(caps: &[Area], places: &[Option<Area>]) -> Vec<Option<usize>> {
    let (Some(drawn), Some(told)) = (whole(caps.iter()), whole(places.iter().flatten())) else {
        return vec![None; caps.len()];
    };
    // Zones are stretched over the keys; keys have the same size in both.
    let (across, down) = if of_zones(caps, places) {
        (
            (drawn[2] - drawn[0]) / (told[2] - told[0]),
            (drawn[3] - drawn[1]) / (told[3] - told[1]),
        )
    } else {
        (KEY, KEY)
    };
    caps.iter()
        .map(|cap| {
            let x = told[0] + ((cap[0] + cap[2]) / 2.0 - drawn[0]) / across;
            let y = told[3] - (drawn[3] - (cap[1] + cap[3]) / 2.0) / down;
            let far = |at: usize| places[at].map_or(f32::MAX, |place| distance(&place, x, y));
            (0..places.len()).min_by(|one, next| far(*one).total_cmp(&far(*next)))
        })
        .collect()
}

fn nearest(areas: &[Area], x: f32, y: f32) -> Option<(usize, &Area)> {
    areas
        .iter()
        .enumerate()
        .min_by(|(_, one), (_, next)| distance(one, x, y).total_cmp(&distance(next, x, y)))
}

/// From a point to an area, 0 in it; squared.
fn distance(area: &Area, x: f32, y: f32) -> f32 {
    let (across, down) = (x - x.clamp(area[0], area[2]), y - y.clamp(area[1], area[3]));
    across * across + down * down
}

#[cfg(test)]
mod tests {
    use rigsapp_core::device_db::{DeviceDb, DeviceKind, DeviceSpec};

    use super::*;

    fn keys(spec: &DeviceSpec) -> ModelRc<KeyCap> {
        let keys = spec.keys.iter().map(|key| {
            let at = key.at.unwrap();
            KeyCap {
                key: key.id.as_str().into(),
                placed: true,
                x: at.x,
                y: at.y,
                w: at.w,
                h: at.h,
                ..KeyCap::default()
            }
        });
        ModelRc::new(keys.collect::<VecModel<_>>())
    }

    #[test]
    fn each_key_drawn_is_the_one_of_the_layout_at_its_place() {
        let mut seen = 0;
        for spec in DeviceDb::builtin().unwrap().devices() {
            if spec.kind != DeviceKind::Keyboard {
                continue;
            }
            let Some(model) = drawings::of_device("keyboard", &spec.id, &spec.name) else {
                continue;
            };
            seen += 1;
            let layout: [f32; 2] = spec.key_area().unwrap().into();
            let (caps, keys) = (caps(model), keys(spec));
            assert!(caps.len() > 60, "{}: its keys are not drawn as such", spec.id);
            let places = places(&keys, layout);
            let mut used: Vec<_> = keys_of(&caps, &places).into_iter().map(Option::unwrap).collect();
            let names = names(model.id, &keys, layout);
            used.sort_unstable();
            used.dedup();
            if of_zones(&caps, &places) {
                assert_eq!(names.row_count(), 0);
                assert!(used.len() * 2 >= places.len(), "{}: zones without a key", spec.id);
                continue;
            }
            // All but those that are not keys: a wheel, a logo, multimedia buttons.
            assert!(used.len() + 10 >= places.len(), "{}: {}", spec.id, used.len());
            assert_eq!(names.row_count(), used.len());
            for name in names.iter() {
                let key = keys.row_data(name.key as usize).unwrap();
                assert!(
                    (name.w / KEY - key.w).abs() < 0.3 && (name.h / KEY + 0.1 - key.h).abs() < 0.3,
                    "{}: {} is not as large as it is drawn",
                    spec.id,
                    key.key
                );
            }
        }
        assert!(seen >= 20);
    }
}
