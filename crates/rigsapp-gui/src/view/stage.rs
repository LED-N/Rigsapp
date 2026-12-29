//! Where the devices stand on the lights page: those that lie on a desk in front, the others
//! behind. No I/O.

/// A device to place: whether it lies on the desk, and the size of its drawing in its own units.
#[derive(Debug, Clone, Copy)]
pub struct Item {
    pub lies: bool,
    pub shape: (f32, f32),
    /// Next to the others: 1.0, or smaller than its room allows.
    pub share: f32,
}

impl Item {
    /// The largest it is drawn, `alone` times as large as in several rows.
    fn largest(self, alone: f32) -> (f32, f32) {
        let (width, height) = match (self.lies, self.shape.0 > self.shape.1) {
            (true, true) => (400.0, 176.0),
            (true, false) => (110.0, 164.0),
            (false, true) => (190.0, 124.0),
            (false, false) => (130.0, 146.0),
        };
        (width * alone * self.share, height * alone * self.share)
    }

    fn size(self, alone: f32, scale: f32) -> (f32, f32) {
        let (width, height) = self.largest(alone);
        let scale = (width / self.shape.0).min(height / self.shape.1) * scale;
        (self.shape.0 * scale, self.shape.1 * scale)
    }
}

/// Where a device is, and the room its name has under it, centred.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub name_width: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stage {
    /// In the order of the items.
    pub places: Vec<Place>,
    pub height: f32,
    /// The far edge of the desk.
    pub edge: f32,
}

/// A name and a state.
pub const NAMES: f32 = 44.0;
/// The room above the first row and under the last one: light fades out there.
const MARGIN: f32 = 12.0;
const GAPS: (f32, f32) = (30.0, 84.0);
/// Under it a row is cut in two rather than drawn smaller.
const SMALLEST: f32 = 0.72;
/// Room for a short name, whatever the device.
const NAME: f32 = 104.0;

/// The scale of a row, and its gap.
fn fitted(row: &[Item], alone: f32, width: f32) -> (f32, f32) {
    let room = width - 2.0 * GAPS.0;
    let taken = |scale: f32| -> f32 {
        row.iter()
            .map(|item| item.size(alone, scale).0.max(NAME - GAPS.0))
            .sum()
    };
    let gaps = row.len().saturating_sub(1) as f32;
    let scale = ((room - gaps * GAPS.0) / taken(1.0)).clamp(0.2, 1.0);
    let gap = if gaps > 0.0 {
        ((room - taken(scale)) / (gaps + 1.0)).clamp(GAPS.0, GAPS.1)
    } else {
        GAPS.1
    };
    (scale, gap)
}

/// How much larger devices are drawn when a single row has the whole height.
pub const USUAL: f32 = 1.35;

/// Everything in its place, in a page `width` wide; `alone`: as [`USUAL`].
pub fn arrange(items: &[Item], width: f32, alone: f32) -> Stage {
    let mut stage = Stage {
        places: vec![Place::default(); items.len()],
        ..Stage::default()
    };
    let of = |lies: bool| -> Vec<usize> { (0..items.len()).filter(|&at| items[at].lies == lies).collect() };
    let (standing, lying) = (of(false), of(true));
    let alone = if standing.is_empty() || lying.is_empty() {
        alone
    } else {
        1.0
    };
    let mut y = MARGIN;
    for indexes in [standing, lying] {
        if indexes.is_empty() {
            continue;
        }
        // As few rows as show them large enough.
        let mut rows = 1;
        while rows < indexes.len() {
            let row: Vec<Item> = indexes
                .chunks(indexes.len().div_ceil(rows))
                .next()
                .unwrap_or(&[])
                .iter()
                .map(|&at| items[at])
                .collect();
            if fitted(&row, alone, width).0 >= SMALLEST {
                break;
            }
            rows += 1;
        }
        for row in indexes.chunks(indexes.len().div_ceil(rows)) {
            let shown: Vec<Item> = row.iter().map(|&at| items[at]).collect();
            let (scale, gap) = fitted(&shown, alone, width);
            let sizes: Vec<_> = shown.iter().map(|item| item.size(alone, scale)).collect();
            let spans: Vec<f32> = sizes.iter().map(|size| size.0.max(NAME - GAPS.0)).collect();
            let tall = sizes.iter().map(|size| size.1).fold(0.0, f32::max);
            let lies = shown.iter().any(|item| item.lies);
            let mut x = (width - spans.iter().sum::<f32>() - gap * (row.len() - 1) as f32) / 2.0;
            for ((&at, size), span) in row.iter().zip(sizes).zip(spans) {
                // Side by side on the desk; all on their feet behind.
                let down = if lies { (tall - size.1) / 2.0 } else { tall - size.1 };
                stage.places[at] = Place {
                    x: x + (span - size.0) / 2.0,
                    y: y + down,
                    width: size.0,
                    height: size.1,
                    name_width: span + gap - 8.0,
                };
                x += span + gap;
            }
            y += tall;
            if !lies || stage.edge == 0.0 {
                stage.edge = if lies { 0.0 } else { y - 16.0 };
            }
            y += NAMES + 14.0;
        }
    }
    stage.height = y - 14.0 + MARGIN / 2.0;
    stage
}

/// Where a lamp is in its room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Ceiling,
    Wall,
    Floor,
}

#[derive(Debug, Clone, Copy)]
pub struct Lamp {
    pub spot: Spot,
    /// In the units of the lamps' drawings, all to the same scale.
    pub shape: (f32, f32),
}

/// A unit of the lamps' drawings; and when they are few.
const LAMP: f32 = 0.66;
const FEW: (usize, f32) = (2, 0.85);
/// Between the name of one and the lamp below.
const APART: f32 = 20.0;

/// Every lamp in its place, in a page `width` wide: those of the ceiling and the walls above, the
/// others on the floor, whose far edge is [`Stage::edge`].
pub fn hang(lamps: &[Lamp], width: f32) -> Stage {
    let mut stage = Stage {
        places: vec![Place::default(); lamps.len()],
        ..Stage::default()
    };
    let unit = if lamps.len() <= FEW.0 { FEW.1 } else { LAMP };
    let room = width - 2.0 * GAPS.0;
    // A strip is no wider than a narrow page.
    let size = |lamp: &Lamp| {
        let unit = unit.min(room / lamp.shape.0);
        (lamp.shape.0 * unit, lamp.shape.1 * unit)
    };
    let span = |at: usize| size(&lamps[at]).0.max(NAME);
    let middle = |place: &Place| place.x + place.width / 2.0;
    // Few names are longer.
    let reach = |place: &Place| place.width.max(place.name_width.min(1.5 * NAME)) / 2.0;
    let foot = |places: &[Place]| {
        let feet = places.iter().map(|place| place.y + place.height + NAMES);
        feet.fold(0.0, f32::max)
    };
    let mut above: Vec<Place> = Vec::new();
    for floor in [false, true] {
        let mut rows: Vec<Vec<usize>> = Vec::new();
        let mut taken = 0.0;
        for at in (0..lamps.len()).filter(|&at| (lamps[at].spot == Spot::Floor) == floor) {
            match rows.last_mut() {
                Some(row) if taken + GAPS.0 + span(at) <= room => {
                    row.push(at);
                    taken += GAPS.0 + span(at);
                }
                _ => {
                    rows.push(vec![at]);
                    taken = span(at);
                }
            }
        }
        for row in rows {
            let spans: f32 = row.iter().map(|&at| span(at)).sum();
            let gap = ((room - spans) / (row.len() + 1) as f32).clamp(GAPS.0, 1.6 * GAPS.1);
            let tall = row.iter().map(|&at| size(&lamps[at]).1).fold(0.0, f32::max);
            let mut x = (width - spans - gap * (row.len() - 1) as f32) / 2.0;
            let mut placed = Vec::with_capacity(row.len());
            for at in row {
                let (wide, high) = size(&lamps[at]);
                let down = match lamps[at].spot {
                    Spot::Ceiling => 0.0,
                    Spot::Wall => ((tall - high) / 2.0).max(4.0 * MARGIN),
                    Spot::Floor => tall - high,
                };
                let place = Place {
                    x: x + (span(at) - wide) / 2.0,
                    y: down,
                    width: wide,
                    height: high,
                    name_width: span(at) + gap - 8.0,
                };
                placed.push((at, place));
                x += span(at) + gap;
            }
            // As high as what is above each of them lets it, and the floor below it all.
            let least = if floor { foot(&above) - tall } else { 0.0 };
            let y = (placed.iter())
                .flat_map(|(_, place)| above.iter().map(move |other| (place, other)))
                .filter(|(place, other)| (middle(place) - middle(other)).abs() < reach(place) + reach(other))
                .map(|(place, other)| other.y + other.height + NAMES + APART - place.y)
                .fold(least.max(0.0), f32::max);
            for (at, place) in placed {
                let place = Place {
                    y: y + place.y,
                    ..place
                };
                above.push(place);
                stage.places[at] = place;
            }
            if floor {
                stage.edge = y + tall - 1.0;
            }
        }
    }
    stage.height = foot(&above) + MARGIN;
    if !lamps.iter().any(|lamp| lamp.spot == Spot::Floor) {
        // A wall and nothing else.
        stage.edge = stage.height;
    }
    stage
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lamps_hang_or_stand_and_never_overlap() {
        let of = |spot, shape| Lamp { spot, shape };
        let some = [
            of(Spot::Ceiling, (110.0, 200.0)),
            of(Spot::Wall, (430.0, 40.0)),
            of(Spot::Ceiling, (230.0, 74.0)),
            of(Spot::Floor, (150.0, 216.0)),
            of(Spot::Floor, (130.0, 350.0)),
            of(Spot::Wall, (250.0, 190.0)),
        ];
        let many: Vec<Lamp> = some.into_iter().cycle().take(40).collect();
        for lamps in [&some[..1], &some[1..2], &some[..], &many[..]] {
            for width in [380.0, 760.0, 1000.0] {
                let stage = hang(lamps, width);
                for (at, place) in stage.places.iter().enumerate() {
                    assert!(place.x >= 0.0 && place.x + place.width <= width, "{place:?}");
                    assert!(place.y >= 0.0 && place.y + place.height + NAMES <= stage.height);
                    for other in &stage.places[at + 1..] {
                        let apart = place.x + place.width <= other.x
                            || other.x + other.width <= place.x
                            || place.y + place.height + NAMES <= other.y
                            || other.y + other.height + NAMES <= place.y;
                        assert!(apart, "{place:?} {other:?}");
                    }
                }
            }
        }
    }

    const KEYBOARD: Item = Item {
        lies: true,
        shape: (384.0, 226.0),
        share: 1.0,
    };
    const MOUSE: Item = Item {
        lies: true,
        shape: (240.0, 400.0),
        share: 1.0,
    };
    const HEADSET: Item = Item {
        lies: false,
        shape: (334.0, 400.0),
        share: 1.0,
    };

    #[test]
    fn nothing_overlaps_nor_leaves_the_page() {
        for width in [420.0, 560.0, 900.0, 1600.0] {
            for count in 1..=5 {
                let items: Vec<Item> = [KEYBOARD, MOUSE, HEADSET].into_iter().cycle().take(count * 3).collect();
                let stage = arrange(&items, width, USUAL);
                let boxes: Vec<_> = (stage.places.iter())
                    .map(|place| (place.x, place.y, place.x + place.width, place.y + place.height + NAMES))
                    .collect();
                for (at, one) in boxes.iter().enumerate() {
                    assert!(
                        one.0 >= 0.0 && one.2 <= width && one.3 <= stage.height,
                        "{width} {one:?}"
                    );
                    for other in &boxes[..at] {
                        let apart = one.2 <= other.0 || other.2 <= one.0 || one.3 <= other.1 || other.3 <= one.1;
                        assert!(apart, "{width}: {one:?} {other:?}");
                    }
                }
            }
        }
        assert!(arrange(&[], 900.0, USUAL).places.is_empty());
    }

    #[test]
    fn a_single_row_is_drawn_larger() {
        let both = arrange(&[KEYBOARD, HEADSET], 900.0, USUAL);
        let alone = arrange(&[KEYBOARD, MOUSE], 900.0, USUAL);
        assert!(alone.places[0].width > both.places[0].width);
        assert!(both.places[1].y < both.places[0].y && both.edge > 0.0 && alone.edge == 0.0);
    }
}
