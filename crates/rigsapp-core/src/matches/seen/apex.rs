//! Apex Legends: the health, a white line, and just above it the shield, a thinner one whose colour says how much
//! it holds at most. Always at the same place. What was just lost stays red for a moment; a player who is down
//! has a red line only.

use super::hud::{Hud, corner, least, light, most, out_of};
use super::{Area, Picture, Read, Seen};

const LEFT: f32 = 119.0;
/// Of the health, from end to end.
const WIDTH: f32 = 158.0;
/// Where the middle of the health can be, above the bottom of the window: the line is seven points high.
const HEALTH: std::ops::RangeInclusive<i32> = 36..=52;
/// From there to the middle of the shield.
const SHIELD: f32 = 8.5;

#[derive(Debug)]
pub(super) struct Reader;

fn is_white(point: [u8; 3]) -> bool {
    least(point) >= 0xA8 && most(point) >= 0xD8
}

fn is_red([red, green, blue]: [u8; 3]) -> bool {
    red >= 0x90 && green < 0x48 && blue < 0x58
}

/// How long the shield would be if it were whole, by its colour.
fn whole_shield([red, green, blue]: [u8; 3]) -> Option<f32> {
    let point = [red, green, blue];
    let grey = most(point) - least(point) < 0x30;
    match () {
        // One bar holds 25, and the health 100: a segment is a fifth of the longest shield.
        () if grey && least(point) >= 0xA0 => Some(62.0),
        () if grey => None,
        // Teal: being recharged, not there yet.
        () if blue >= 0xA0 && green >= 0x80 && red < 0x90 => Some(93.0),
        () if blue >= 0x90 && red >= 0x60 && green < 0x70 => Some(124.0),
        () if red >= 0xB0 && green >= 0x80 && blue < 0x70 => Some(124.0),
        () if red >= 0x90 && green < 0x48 && blue < 0x58 => Some(WIDTH),
        () => None,
    }
}

fn along(hud: Hud, line: f32) -> impl Iterator<Item = Option<[u8; 3]>> {
    (0..WIDTH as i32).map(move |x| hud.at(LEFT + x as f32, line))
}

/// How much of this line is white. `None`: it is not one of the health.
fn health(hud: Hud, line: f32) -> Option<usize> {
    let points: Vec<_> = along(hud, line).collect::<Option<_>>()?;
    let white = points.iter().take_while(|point| is_white(**point)).count();
    if white < 2 {
        let below = along(hud, line - 7.0).take(8).flatten();
        let down = points.iter().take(8).all(|point| is_red(*point)) && !below.into_iter().any(is_red);
        return down.then_some(0);
    }
    // Brighter than what is right below: a white wall behind is not a health bar.
    let below = along(hud, line - 7.0).flatten().zip(&points).take(white);
    let brighter = below
        .filter(|(below, point)| light(**point) - light(*below) > 0x18)
        .count();
    (brighter * 10 >= white * 7).then_some(white)
}

impl Read for Reader {
    fn area(&self, width: u32, height: u32) -> Option<Area> {
        corner(width, height, LEFT + WIDTH + 10.0, *HEALTH.end() as f32 + 16.0)
    }

    fn read(&mut self, picture: &Picture, width: u32, height: u32) -> Option<Seen> {
        let hud = Hud::new(picture, width, height)?;
        let lines: Vec<(f32, usize)> = HEALTH
            .filter_map(|line| Some((line as f32, health(hud, line as f32)?)))
            .collect();
        let longest = lines.iter().map(|(_, length)| *length).max()?;
        // The lines of the bar are as long as each other.
        let bar: Vec<f32> = lines
            .iter()
            .filter(|(_, length)| length + 3 >= longest)
            .map(|(line, _)| *line)
            .collect();
        let middle = bar[bar.len() / 2];
        // The two lines are on dark glass: above them too.
        let looked = longest.max(8);
        let glass = along(hud, middle + 14.0).zip(along(hud, middle)).take(looked);
        let darker = glass.filter(|(above, line)| {
            let both = above.zip(*line);
            both.is_some_and(|(above, line)| !is_red(above) && light(line) > light(above))
        });
        if darker.count() * 10 < looked * 7 {
            return None;
        }
        // The first point tells which shield it is; dark lines part its segments.
        let shield: Vec<_> = along(hud, middle + SHIELD).flatten().map(whole_shield).collect();
        let whole = shield.iter().take(6).flatten().next().copied();
        let lit = shield
            .iter()
            .rposition(|point| *point == whole)
            .map_or(0, |last| last + 1);
        Some(Seen {
            health: out_of(longest as f32, WIDTH - 1.0),
            shield: Some(whole.map_or(0, |whole| out_of(lit as f32, whole - 1.0))),
            food: None,
            experience: None,
        })
    }
}
