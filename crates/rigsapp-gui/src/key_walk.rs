//! The drawn keyboard without a mouse: which key an arrow leads to.

use slint::{ComponentHandle, Model};

use crate::{AppWindow, KeyWalk};

/// Where a key is: its middle, in key units.
type Spot = Option<(f32, f32)>;

pub fn connect(window: &AppWindow) {
    window.global::<KeyWalk>().on_step(|keys, from, across, down| {
        let spots: Vec<Spot> = keys
            .iter()
            .map(|key| key.placed.then_some((key.x + key.w / 2.0, key.y + key.h / 2.0)))
            .collect();
        let from = usize::try_from(from).unwrap_or_default();
        next(&spots, from, across, down)
            .and_then(|index| i32::try_from(index).ok())
            .unwrap_or(-1)
    });
}

/// The nearest key that way, those straight ahead first; the same one at the edge.
fn next(spots: &[Spot], from: usize, across: i32, down: i32) -> Option<usize> {
    let Some((x, y)) = spots.get(from).copied().flatten() else {
        return spots.iter().position(Option::is_some);
    };
    let ahead = |&(other_x, other_y): &(f32, f32)| {
        let (dx, dy) = (other_x - x, other_y - y);
        let (along, aside) = if across == 0 { (dy, dx) } else { (dx, dy) };
        let along = along * if across + down < 0 { -1.0 } else { 1.0 };
        (along > 0.4).then_some(along + 2.0 * aside.abs())
    };
    spots
        .iter()
        .enumerate()
        .filter_map(|(index, spot)| Some((index, ahead(spot.as_ref()?)?)))
        .min_by(|(_, one), (_, other)| one.total_cmp(other))
        .map_or(Some(from), |(index, _)| Some(index))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_arrow_leads_to_the_key_beside() {
        // Two rows, the lower one half a key to the right; one key has no place.
        let spots = [
            Some((0.5, 0.5)),
            Some((1.5, 0.5)),
            None,
            Some((1.0, 1.5)),
            Some((2.0, 1.5)),
        ];
        assert_eq!(next(&spots, 0, 1, 0), Some(1));
        assert_eq!(next(&spots, 0, 0, 1), Some(3));
        assert_eq!(next(&spots, 4, -1, 0), Some(3));
        assert_eq!(next(&spots, 3, 0, -1), Some(0));
        // At the edge, it stays.
        assert_eq!(next(&spots, 0, -1, 0), Some(0));
        // From nowhere, the first one placed.
        assert_eq!(next(&spots, 2, 1, 0), Some(0));
        assert_eq!(next(&[], 0, 1, 0), None);
    }
}
