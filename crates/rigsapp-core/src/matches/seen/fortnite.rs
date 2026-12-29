//! Fortnite: a green bar, the health, and a thinner blue one just above, the shield. Where they are and how large
//! depends on the player's own settings: they are looked for, by the shape that the game gives them. Friends'
//! bars are the same, smaller and higher.

use super::hud::{Hud, apart, corner, out_of};
use super::{Area, Picture, Read, Seen};

/// How many times longer than high the health is when whole: nine or so, measured on real pictures.
const SHAPE: std::ops::RangeInclusive<f32> = 7.9..=10.4;
/// Bars start this far from the left at most.
const LEFT: f32 = 160.0;
/// Of a straight edge, the share of the rows that show it.
const STRAIGHT: i32 = 70;
const HEIGHTS: std::ops::RangeInclusive<f32> = 10.0..=32.0;

#[derive(Debug, Default)]
pub(super) struct Reader {
    /// The bar and how long it is when whole, in a window of this size.
    known: Option<(Bar, i32, (u32, u32))>,
    /// Another length that the bar seems to have when whole, and how many times in a row it did.
    doubt: Option<(i32, u8)>,
}

/// From green to yellow.
fn is_health([red, green, blue]: [u8; 3]) -> bool {
    green >= 0x90 && green.saturating_sub(blue) >= 0x48 && red <= green.saturating_add(0x18)
}

/// A player who is down: what is left is red.
fn is_down([red, green, blue]: [u8; 3]) -> bool {
    red >= 0x90 && green < 0x40 && blue < 0x50
}

fn is_shield([red, _, blue]: [u8; 3]) -> bool {
    blue >= 0xA8 && blue.saturating_sub(red) >= 0x48
}

/// Two points that follow each other in a bar are never further apart.
const JUMP: u8 = 0x30;
/// Nor are two points on either side of a third: an edge is sometimes blurred.
const BLURRED: u8 = 0x40;

/// Points of a row that have a bar's colours, one after the other without a jump.
#[derive(Debug, Clone, Copy)]
struct Run {
    left: i32,
    length: i32,
}

fn runs(hud: Hud, y: i32, is: fn([u8; 3]) -> bool) -> Vec<Run> {
    let mut runs = Vec::<Run>::new();
    let (mut before, mut earlier) = (None, None);
    for x in 0..hud.width() {
        let point = hud.point(x, y).filter(|point| is(*point));
        match (point, before, runs.last_mut()) {
            (Some(point), Some(before), Some(run))
                if apart(before, point) <= JUMP && earlier.is_none_or(|earlier| apart(earlier, point) <= BLURRED) =>
            {
                run.length += 1;
            }
            (Some(_), ..) => runs.push(Run { left: x, length: 1 }),
            _ => {}
        }
        (before, earlier) = (point, before);
    }
    runs.retain(|run| run.length >= hud.points(3.0));
    runs
}

#[derive(Debug, Clone, Copy)]
struct Bar {
    left: i32,
    top: i32,
    height: i32,
    length: i32,
}

fn middle(mut values: Vec<i32>) -> i32 {
    values.sort_unstable();
    values.get(values.len() / 2).copied().unwrap_or(0)
}

/// Those that are high enough, start straight and end straight, the lowest first.
fn find(hud: Hud) -> impl Iterator<Item = Bar> {
    let [least, most] = [*HEIGHTS.start(), *HEIGHTS.end()].map(|height| hud.points(height));
    let near = hud.points(3.0) as u32;
    let rows: Vec<Vec<Run>> = (0..hud.height()).map(|y| runs(hud, y, is_health)).collect();
    let starts: Vec<(usize, Run)> = rows
        .iter()
        .enumerate()
        .rev()
        .flat_map(|(y, row)| row.iter().map(move |run| (y, *run)))
        .collect();
    let bar = move |bottom: usize, first: &Run| {
        // One run a row, all from about the same place.
        let bar: Vec<Run> = rows[..=bottom]
            .iter()
            .rev()
            .map_while(|row| row.iter().find(|run| run.left.abs_diff(first.left) <= near))
            .copied()
            .collect();
        let height = bar.len() as i32;
        if !(least..=most).contains(&height) {
            return None;
        }
        let left = middle(bar.iter().map(|run| run.left).collect());
        let right = middle(bar.iter().map(|run| run.left + run.length).collect());
        let straight = bar
            .iter()
            .filter(|run| (run.left + run.length).abs_diff(right) <= near)
            .count();
        let known = straight * 4 >= bar.len() * 3 && (right - left) as f32 <= height as f32 * 11.0;
        known.then(|| Bar {
            left,
            top: bottom as i32 + 1 - height,
            height,
            length: right - left,
        })
    };
    let farthest = hud.points(LEFT);
    starts
        .into_iter()
        .filter(move |(_, run)| run.left <= farthest)
        .filter_map(move |(bottom, run)| bar(bottom, &run))
}

/// The share of the rows, shield included, where something ends this far from the left of the bar.
fn edge(hud: Hud, bar: Bar, length: i32) -> i32 {
    let rows = bar.top - bar.height / 2 + 1..bar.top + bar.height - 1;
    let count = rows.len() as i32;
    let x = bar.left + length;
    let (before, after) = (hud.points(2.0), hud.points(1.0));
    let ends = |y: &i32| {
        let sides = [hud.point(x - before, *y), hud.point(x + after, *y)];
        matches!(sides, [Some(one), Some(other)] if apart(one, other) > 0x14)
    };
    rows.filter(ends).count() as i32 * 100 / count
}

/// How long the bar would be if it were whole: what is missing is dark, and ends straight too.
fn whole(hud: Hud, bar: Bar) -> Option<i32> {
    let [least, most] = [SHAPE.start(), SHAPE.end()].map(|shape| (bar.height as f32 * shape) as i32);
    (least.max(bar.length)..=most).find(|length| edge(hud, bar, *length) >= STRAIGHT)
}

/// The bar that was there before, whatever is behind it now: grass is as green as health.
fn again(hud: Hud, bar: Bar, whole: i32) -> Option<Bar> {
    let [skipped, near] = [2.0, 3.0].map(|length| hud.points(length));
    let rows = bar.top + skipped..bar.top + bar.height - skipped;
    let at = |x: i32, y: i32, is: fn([u8; 3]) -> bool| hud.point(x, y).filter(|point| is(*point));
    let from = bar.left + skipped;
    let all_red = rows.clone().all(|y| at(from + near, y, is_down).is_some());
    let ends: Vec<i32> = rows
        .map(|y| {
            let next = |x: &i32| {
                let point = at(*x, y, is_health);
                let close = |back: i32, most: u8| {
                    let before = at(x - back, y, is_health);
                    before
                        .zip(point)
                        .is_some_and(|(before, point)| apart(before, point) <= most)
                };
                point.is_some() && (*x < from + 2 || (close(1, JUMP) && close(2, BLURRED)))
            };
            from + (from..=from + whole + near).take_while(next).count() as i32
        })
        .collect();
    let length = if all_red { 0 } else { middle(ends.clone()) - bar.left };
    let straight = ends
        .iter()
        .filter(|end| end.abs_diff(bar.left + length) <= near as u32)
        .count();
    let is_bar = length >= hud.points(5.0) && length <= whole + near && straight * 4 >= ends.len() * 3;
    (all_red || is_bar).then_some(Bar { length, ..bar })
}

/// So many looks in a row that say otherwise are right.
const SURE: u8 = 4;

impl Reader {
    /// How long the bar is when whole: what was found first can be wrong, if something behind it ended there.
    fn settled(&mut self, whole: i32, now: Option<i32>, near: i32) -> i32 {
        let Some(now) = now.filter(|now| now.abs_diff(whole) > near as u32) else {
            self.doubt = None;
            return whole;
        };
        let times = match self.doubt {
            Some((other, times)) if other.abs_diff(now) <= near as u32 => times + 1,
            _ => 1,
        };
        self.doubt = (times < SURE).then_some((now, times));
        if times < SURE { whole } else { now }
    }
}

impl Read for Reader {
    fn area(&self, width: u32, height: u32) -> Option<Area> {
        corner(width, height, 330.0, 150.0)
    }

    fn read(&mut self, picture: &Picture, width: u32, height: u32) -> Option<Seen> {
        let hud = Hud::new(picture, width, height)?;
        let size = (width, height);
        let known = self.known.filter(|(.., known)| *known == size);
        let near = hud.points(4.0) as u32;
        let again = known.and_then(|(bar, whole, _)| Some((again(hud, bar, whole)?, whole)));
        let (bar, whole) = match again {
            Some(found) => found,
            None => find(hud).find_map(|bar| Some((bar, whole(hud, bar)?)))?,
        };
        let whole = self.settled(whole, self::whole(hud, bar), near as i32);
        self.known = Some((bar, whole, size));
        let blue = (2..=bar.height / 2).filter_map(|up| {
            let runs = runs(hud, bar.top - up, is_shield);
            let run = runs.iter().find(|run| run.left.abs_diff(bar.left) <= near)?;
            // Longer than a bar: it is the sky.
            (run.length <= whole + 2 * near as i32).then_some(run.length)
        });
        // Two points of each are lost where it starts.
        let share = |length: i32| match length {
            0 => 0,
            _ => out_of((length + hud.points(2.0)) as f32, whole as f32),
        };
        Some(Seen {
            health: share(bar.length),
            shield: Some(share(middle(blue.collect()))),
            food: None,
            experience: None,
        })
    }
}
