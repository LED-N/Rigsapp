//! The parts of a drawing that can be clicked: the outline of each button of a mouse, and what
//! is under the pointer. An outline is the path the window draws, in the units of the drawing
//! (absolute `M`, `L`, `H`, `V`, `C` and `Z` only).

use crate::{drawings, outline::points};

/// How far from a button a click still counts as on it, in units of the drawing.
const REACH: f32 = 9.0;

/// The outline of a mouse's button on the drawing `view` (`top` or `left`), where `x` and `y`
/// (0 to 1) place it; and whether the drawing itself shows no such button.
pub fn mouse_button(device: &str, view: &str, id: &str, x: f32, y: f32, tilts: bool) -> (String, bool) {
    let model = drawings::of(device).filter(|_| view == "top");
    if let Some(part) = model.and_then(|model| model.part(id)) {
        return (part.path.clone(), false);
    }
    let (units, tall) = mouse_drawing(device, view);
    let (x, y) = (x * units, y * tall);
    // The wheel of the generic drawing: its click, and one side for each way it tilts.
    let (axis, top, bottom, half) = (100.0, 46.0, 104.0, 11.0);
    let clicked = if tilts { (bottom - top) * 0.45 } else { bottom - top };
    if view == "top" && model.is_none() {
        let below = top + clicked;
        match id {
            "middle" => return (rounded(axis - half, top, 2.0 * half, clicked, half * 0.8), false),
            "tilt-left" => return (rounded(axis - half, below, half, bottom - below, 4.0), false),
            "tilt-right" => return (rounded(axis, below, half, bottom - below, 4.0), false),
            _ => {}
        }
    }
    let drawn: &[&str] = if view == "top" && model.is_none() {
        &[
            "M32 150H34C36.8 150 39 152.2 39 155V183C39 185.8 36.8 188 34 188H32C29.2 188 27 185.8 27 183V155C27 152.2 29.2 150 32 150Z",
            "M30 194H32C34.8 194 37 196.2 37 199V227C37 229.8 34.8 232 32 232H30C27.2 232 25 229.8 25 227V199C25 196.2 27.2 194 30 194Z",
            "M97 122H103C105.8 122 108 124.2 108 127V143C108 145.8 105.8 148 103 148H97C94.2 148 92 145.8 92 143V127C92 124.2 94.2 122 97 122Z",
            "M88 14C62 16 46 30 41 62C36 98 43 134 42 170C58 180 74 184 88 184Z",
            "M112 14C138 16 154 30 159 62C164 98 157 134 158 170C142 180 126 184 112 184Z",
        ]
    } else {
        &[]
    };
    // The two large ones are the clicks' alone: another button there has an outline of its own.
    let large = matches!(id, "left" | "right");
    let found = drawn
        .iter()
        .find(|path| (area(&points(path)) > 3000.0) == large && contains(&points(path), x, y));
    if let Some(path) = found {
        return ((*path).to_owned(), false);
    }
    let (width, height) = if view == "top" { (13.0, 20.0) } else { (54.0, 17.0) };
    (
        rounded(
            x - width / 2.0,
            y - height / 2.0,
            width,
            height,
            width.min(height) * 0.4,
        ),
        true,
    )
}

/// The size of a mouse's drawing in units.
pub fn mouse_drawing(device: &str, view: &str) -> (f32, f32) {
    match (view, drawings::of(device)) {
        ("top", Some(model)) => (model.width, model.height),
        ("top", None) => (200.0, 396.0),
        _ => (420.0, 200.0),
    }
}

/// The outline under a point, or the closest within reach; the smallest of those that hold it.
pub fn hit(paths: impl IntoIterator<Item = String>, x: f32, y: f32) -> Option<usize> {
    paths
        .into_iter()
        .enumerate()
        .filter_map(|(index, path)| {
            let points = points(&path);
            let away = if contains(&points, x, y) {
                0.0
            } else {
                distance(&points, x, y)
            };
            (points.len() > 2 && away <= REACH).then(|| (index, away, area(&points)))
        })
        .min_by(|one, other| one.1.total_cmp(&other.1).then(one.2.total_cmp(&other.2)))
        .map(|(index, ..)| index)
}

/// A rectangle with round corners, as a path.
pub fn rounded(x: f32, y: f32, width: f32, height: f32, radius: f32) -> String {
    let (right, bottom, r) = (x + width, y + height, radius.min(width / 2.0).min(height / 2.0));
    // What a curve keeps of the corner to look like a circle.
    let k = r * 0.448;
    format!(
        "M{:.1} {y:.1}H{:.1}C{:.1} {y:.1} {right:.1} {:.1} {right:.1} {:.1}V{:.1}C{right:.1} {:.1} {:.1} {bottom:.1} {:.1} {bottom:.1}H{:.1}C{:.1} {bottom:.1} {x:.1} {:.1} {x:.1} {:.1}V{:.1}C{x:.1} {:.1} {:.1} {y:.1} {:.1} {y:.1}Z",
        x + r,
        right - r,
        right - k,
        y + k,
        y + r,
        bottom - r,
        bottom - k,
        right - k,
        right - r,
        x + r,
        x + k,
        bottom - k,
        bottom - r,
        y + r,
        y + k,
        x + k,
        x + r,
    )
}

/// Each side of an outline, the last one closing it.
fn sides(points: &[(f32, f32)]) -> impl Iterator<Item = ((f32, f32), (f32, f32))> + '_ {
    points.iter().copied().zip(points.iter().copied().cycle().skip(1))
}

fn contains(points: &[(f32, f32)], x: f32, y: f32) -> bool {
    sides(points)
        .filter(|((ax, ay), (bx, by))| (*ay > y) != (*by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax)
        .count()
        % 2
        == 1
}

fn area(points: &[(f32, f32)]) -> f32 {
    (sides(points).map(|((ax, ay), (bx, by))| ax * by - bx * ay).sum::<f32>() / 2.0).abs()
}

/// The middle of an outline; when that one falls outside, the middle of what it covers if a click
/// there still counts (a part in two pieces), else a point of it.
pub fn middle(points: &[(f32, f32)]) -> (f32, f32) {
    let twice: f32 = sides(points).map(|((ax, ay), (bx, by))| ax * by - bx * ay).sum();
    let sum = |of: fn((f32, f32)) -> f32| {
        sides(points)
            .map(|(a, b)| (of(a) + of(b)) * (a.0 * b.1 - b.0 * a.1))
            .sum::<f32>()
            / (3.0 * twice)
    };
    let (x, y) = (sum(|p| p.0), sum(|p| p.1));
    if contains(points, x, y) {
        return (x, y);
    }
    let between = |of: fn(&(f32, f32)) -> f32| {
        let (least, most) = points
            .iter()
            .map(of)
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(least, most), at| {
                (least.min(at), most.max(at))
            });
        (least + most) / 2.0
    };
    let (x, y) = (between(|p| p.0), between(|p| p.1));
    if distance(points, x, y) < REACH / 2.0 {
        (x, y)
    } else {
        points.first().copied().unwrap_or_default()
    }
}

fn distance(points: &[(f32, f32)], x: f32, y: f32) -> f32 {
    sides(points)
        .map(|((ax, ay), (bx, by))| {
            let (dx, dy) = (bx - ax, by - ay);
            let length = dx * dx + dy * dy;
            let along = if length > 0.0 {
                (((x - ax) * dx + (y - ay) * dy) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (ax + along * dx - x).hypot(ay + along * dy - y)
        })
        .fold(f32::INFINITY, f32::min)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rigsapp_core::device_db::{DeviceDb, View};

    #[test]
    fn a_click_on_a_button_finds_it_on_every_mouse() {
        let db = DeviceDb::builtin().unwrap();
        let mut seen = 0;
        for spec in db.devices() {
            for view in ["top", "left"] {
                let placed: Vec<_> = spec
                    .buttons
                    .iter()
                    .filter_map(|button| button.position.as_ref().map(|at| (button, at)))
                    .filter(|(_, at)| matches!((at.view, view), (View::Top, "top") | (View::Left, "left")))
                    .collect();
                let tilts = placed.iter().any(|(button, _)| button.id.starts_with("tilt-"));
                let shapes: Vec<String> = placed
                    .iter()
                    .map(|(button, at)| mouse_button(&spec.id, view, &button.id, at.x, at.y, tilts).0)
                    .collect();
                let (units, tall) = mouse_drawing(&spec.id, view);
                let model = drawings::of(&spec.id).filter(|_| view == "top");
                for (index, (button, at)) in placed.iter().enumerate() {
                    // A button its own drawing shows is where the drawing shows it.
                    let shown = model.and_then(|model| model.place(&button.id));
                    let (x, y) = shown.unwrap_or((at.x, at.y));
                    let found = hit(shapes.iter().cloned(), x * units, y * tall);
                    assert_eq!(found, Some(index), "{} of {}", button.id, spec.id);
                    seen += 1;
                }
                for (index, shape) in shapes.iter().enumerate() {
                    assert!(
                        !shapes[..index].contains(shape),
                        "two buttons of {} share {shape}",
                        spec.id
                    );
                }
            }
        }
        assert!(seen > 20);
    }

    #[test]
    fn the_whole_button_answers_not_only_its_point() {
        let left = mouse_button("g502x", "top", "left", 0.4, 0.174, true).0;
        let g8 = mouse_button("g502x", "top", "g8", 0.264, 0.189, true).0;
        let shapes = || [left.clone(), g8.clone()];
        // Far from the points, still on the left button; then between the two; then outside.
        assert_eq!(hit(shapes(), 90.0, 190.0), Some(0));
        assert_eq!(hit(shapes(), 100.0, 30.0), Some(0));
        assert_eq!(hit(shapes(), 56.0, 90.0), Some(1));
        assert_eq!(hit(shapes(), 130.0, 300.0), None);
    }
}
