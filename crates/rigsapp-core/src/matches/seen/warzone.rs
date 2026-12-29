//! Call of Duty: Warzone: the health, a thin white line, and the armour plates just above it, in two or three pieces
//! whose colour the player chooses. Their place depends on the player's settings, and teammates have the same
//! higher up. White lines are common: this one is learnt when it is whole with plates above, as when a match
//! starts, then only looked at.

use super::hud::{Hud, apart, corner, least, light, most, out_of};
use super::{Area, Picture, Read, Seen};

/// Of the health, when whole.
const WIDTHS: [f32; 2] = [80.0, 145.0];
/// Lines start this far from the left at most.
const LEFT: f32 = 130.0;
/// From the middle of the health to the middle of the plates.
const PLATES: f32 = 7.0;
/// Between two plates, at most.
const GAP: f32 = 8.0;

#[derive(Debug, Clone, Copy)]
struct Line {
    left: i32,
    /// Its middle.
    y: i32,
    length: i32,
    /// The middle of the plates.
    plates: i32,
}

#[derive(Debug, Default)]
pub(super) struct Reader {
    /// The line when whole, in a window of this size.
    known: Option<(Line, (u32, u32))>,
}

fn is_white(point: [u8; 3]) -> bool {
    least(point) >= 0x98 && most(point) - least(point) < 0x38
}

fn is_plate(point: [u8; 3]) -> bool {
    most(point) >= 0x70 && most(point) - least(point) >= 0x48
}

/// How far a line that starts at `left` goes: its points look like one of the first.
fn length(hud: Hud, left: i32, y: i32, is: fn([u8; 3]) -> bool, gap: i32, most: i32) -> i32 {
    let look = (0..hud.points(6.0))
        .rev()
        .find_map(|x| hud.point(left + x, y).filter(|point| is(*point)));
    let mut end = 0;
    for x in 0..most {
        if let Some(point) = hud.point(left + x, y).filter(|point| is(*point)) {
            if look.is_some_and(|look| apart(look, point) <= 0x58) {
                end = x + 1;
            }
        }
        if x >= end + gap {
            break;
        }
    }
    end
}

/// The line is brighter than what is just above and just below.
fn stands_out(hud: Hud, left: i32, y: i32, length: i32) -> bool {
    let away = hud.points(3.5);
    let clear = (0..length).filter(|x| {
        let at = |y| hud.point(left + x, y).map(light);
        let around = at(y - away).max(at(y + away));
        at(y).zip(around).is_some_and(|(line, around)| line - around > 0x18)
    });
    clear.count() as i32 * 10 >= length * 8
}

/// How much of the plates is there, on their line or `around`.
fn plates(hud: Hud, line: Line, around: i32) -> i32 {
    let near = hud.points(3.0);
    let gap = hud.points(GAP);
    (line.plates - around..=line.plates + around)
        .map(|y| length(hud, line.left, y, is_plate, gap, line.length + near))
        .max()
        .unwrap_or(0)
}

fn find(hud: Hud) -> Option<Line> {
    let [least, most] = WIDTHS.map(|width| hud.points(width));
    for y in (hud.points(PLATES + 4.0)..hud.height() - hud.points(4.0)).rev() {
        let mut x = 0;
        while x < hud.points(LEFT) {
            let long = length(hud, x, y, is_white, 1, most + 2);
            if (least..=most).contains(&long) && stands_out(hud, x, y, long) {
                let above: Vec<Line> = (hud.points(PLATES - 3.0)..=hud.points(PLATES + 3.0))
                    .map(|up| Line {
                        left: x,
                        y,
                        length: long,
                        plates: y - up,
                    })
                    .filter(|line| plates(hud, *line, 0) >= long / 4)
                    .collect();
                if let Some(line) = above.get(above.len() / 2) {
                    return Some(*line);
                }
            }
            x += long.max(1);
        }
    }
    None
}

impl Read for Reader {
    fn area(&self, width: u32, height: u32) -> Option<Area> {
        corner(width, height, LEFT + WIDTHS[1] + 10.0, 130.0)
    }

    fn read(&mut self, picture: &Picture, width: u32, height: u32) -> Option<Seen> {
        let hud = Hud::new(picture, width, height)?;
        let size = (width, height);
        let known = self.known.filter(|(_, known)| *known == size).and_then(|(line, _)| {
            let near = hud.points(2.0);
            let health = length(hud, line.left, line.y, is_white, near, line.length + near);
            (health >= near && stands_out(hud, line.left, line.y, health)).then_some((line, health))
        });
        let (line, health) = match known {
            Some(known) => known,
            None => find(hud).map(|line| (line, line.length))?,
        };
        self.known = Some((line, size));
        Some(Seen {
            health: out_of(health as f32, line.length as f32),
            shield: Some(out_of(plates(hud, line, 1) as f32, line.length as f32)),
            food: None,
            experience: None,
        })
    }
}
