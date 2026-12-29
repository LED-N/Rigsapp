//! The other keyboards VIA can set (Akko, Skyloong, MelGeek, Meletrix, NuPhy…): they speak as
//! Keychron's do, but for what is Keychron's own ([`keychron`](super::keychron)).
//!
//! `via_boards.txt` says how the keys of each model are wired and what its lights can do. NuPhy's
//! and Akko's that are not in it are found by reading their keys, as for a Keychron; their effects
//! are then unknown.

use super::keychron::Board;
use super::keychron_models::Matrix;
use crate::logitech_hidpp20::LightKind;

const LIST: &str = include_str!("via_boards.txt");

pub const USAGE: (u16, u16) = (0xFF60, 0x61);

/// Makers whose keyboards are all for VIA, in the list or not: NuPhy, then Akko and MonsGeek.
const MAKERS: [(u16, &str); 2] = [(0x19F5, "NuPhy"), (0xFFFE, "Akko")];

/// VIA's numbers of the lights: one colour, under the keys, key by key.
const BACKLIGHT: u8 = 1;
const UNDERGLOW: u8 = 2;
pub const RGB_MATRIX: u8 = 3;

/// The effects are numbered from here on the page: key by key, under the keys, without a name.
const MATRIX_EFFECTS: i32 = 400;
const UNDERGLOW_EFFECTS: i32 = 500;
const UNNAMED_EFFECTS: i32 = 600;
const UNNAMED: i32 = 99;

/// Those the page also shows as lights, by the number after [`MATRIX_EFFECTS`]…
const MATRIX_KINDS: [(i32, LightKind); 8] = [
    (0, LightKind::Off),
    (1, LightKind::Colours),
    (5, LightKind::Breathing),
    (12, LightKind::Cycle),
    (13, LightKind::Wave),
    (34, LightKind::Reactive),
    (43, LightKind::Ripple),
    (47, LightKind::Starlight),
];
/// … and after [`UNDERGLOW_EFFECTS`].
const UNDERGLOW_KINDS: [(i32, LightKind); 5] = [
    (0, LightKind::Off),
    (1, LightKind::Colours),
    (2, LightKind::Breathing),
    (6, LightKind::Cycle),
    (9, LightKind::Wave),
];

fn vendor(line: &str) -> Option<u16> {
    u16::from_str_radix(line.strip_prefix('@')?, 16).ok()
}

pub fn vendors() -> impl Iterator<Item = u16> {
    LIST.lines().filter_map(vendor).chain(MAKERS.map(|(vendor, _)| vendor))
}

fn line(vendor_id: u16, product_id: u16) -> Option<&'static str> {
    let product = format!("{product_id:04X};");
    LIST.lines()
        .skip_while(|line| vendor(line) != Some(vendor_id))
        .skip(1)
        .take_while(|line| !line.starts_with('@'))
        .find_map(|line| line.strip_prefix(&product))
}

pub fn is_known(vendor_id: u16, product_id: u16) -> bool {
    MAKERS.iter().any(|(vendor, _)| *vendor == vendor_id) || line(vendor_id, product_id).is_some()
}

/// `(number in the keyboard, number in Rigsapp's list)` of the effects of a list.
fn effects(list: &str) -> Vec<(u8, i32)> {
    let start = format!("#{list} ");
    let Some(runs) = LIST.lines().find_map(|line| line.strip_prefix(&start)) else {
        return Vec::new();
    };
    let run = |run: &str| -> Option<(u8, i32, u8)> {
        let (first, rest) = run.split_once('=')?;
        let (ours, count) = rest.split_once('*')?;
        Some((first.parse().ok()?, ours.parse().ok()?, count.parse().ok()?))
    };
    runs.split(' ')
        .filter_map(run)
        .flat_map(|(first, ours, count)| (0..count).map(move |n| (first + n, ours + i32::from(n))))
        .collect()
}

/// What the keyboard is called, how it is wired, and what it can do. `None` for the wiring: to be
/// found by reading.
pub fn board(vendor_id: u16, product_id: u16, usb_name: Option<&str>) -> (Board, String, Option<Matrix>) {
    let maker = MAKERS.iter().find(|(vendor, _)| *vendor == vendor_id);
    let mut board = Board {
        maker: maker.map_or("VIA", |(_, name)| *name),
        is_keychron: false,
        alone: 0,
        with_fn: 1,
        channel: RGB_MATRIX,
        // These two are the same everywhere.
        kinds: vec![(0, LightKind::Off), (1, LightKind::Colours)],
        effects: Vec::new(),
    };
    let parts: Vec<&str> = line(vendor_id, product_id)
        .into_iter()
        .flat_map(|line| line.split(';'))
        .collect();
    let [rows, columns, lights, brand, name] = parts[..] else {
        let name = usb_name.unwrap_or_default().trim();
        let name = name.strip_prefix(board.maker).unwrap_or(name).trim();
        let name = if name.is_empty() {
            format!("Keyboard {product_id:04X}")
        } else {
            name.to_owned()
        };
        return (board, name, None);
    };
    if !brand.is_empty() {
        board.maker = brand;
    }
    let (channel, list) = match (lights.split_once('m'), lights.split_once('g')) {
        (Some((_, list)), _) => (RGB_MATRIX, list),
        (None, Some((_, list))) => (UNDERGLOW, list),
        // Without lights, the keyboard says it does not know the request.
        _ => (BACKLIGHT, ""),
    };
    board.channel = channel;
    let (first, kinds) = if channel == RGB_MATRIX {
        (MATRIX_EFFECTS, &MATRIX_KINDS[..])
    } else {
        (UNDERGLOW_EFFECTS, &UNDERGLOW_KINDS[..])
    };
    let effects = effects(list);
    let known = |ours: i32| {
        effects
            .iter()
            .find(|(_, effect)| *effect == ours)
            .map(|(number, _)| *number)
    };
    board.kinds = kinds
        .iter()
        .filter_map(|(ours, kind)| Some((known(*ours)?, *kind)))
        .collect();
    let shown = |(number, ours): &(u8, i32)| {
        let shown = if *ours == UNNAMED {
            UNNAMED_EFFECTS + i32::from(*number)
        } else {
            first + ours
        };
        (*number, shown)
    };
    board.effects = effects.iter().map(shown).collect();
    let matrix = Matrix {
        rows: rows.parse().unwrap_or(1),
        columns: columns.parse().unwrap_or(1),
    };
    (board, name.to_owned(), Some(matrix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_is_understood() {
        let mut vendor_id = None;
        let mut count = 0;
        for line in LIST.lines().filter(|line| !line.starts_with('#')) {
            if let Some(vendor) = vendor(line) {
                vendor_id = Some(vendor);
                continue;
            }
            let product = u16::from_str_radix(line.split(';').next().unwrap(), 16).unwrap();
            let (board, name, matrix) = board(vendor_id.unwrap(), product, None);
            let matrix = matrix.unwrap_or_else(|| panic!("{line}"));
            assert!(
                (1..=30).contains(&matrix.rows) && (1..=30).contains(&matrix.columns),
                "{line}"
            );
            assert!(!name.is_empty() && !board.maker.is_empty(), "{line}");
            let has_effects = line.split(';').nth(3).is_some_and(|lights| lights.contains(['g', 'm']));
            assert!(
                !has_effects || line.contains("g0;") || line.contains("m0;") || !board.effects.is_empty(),
                "{line}"
            );
            count += 1;
        }
        assert_eq!(count, 1924);
        assert!(vendors().all(|vendor| vendor != 0x3434));
    }

    #[test]
    fn effects_have_the_numbers_of_the_model() {
        let (board, name, _) = board(0xFFFE, 0x0005, None);
        assert_eq!((board.maker, name.as_str()), ("MonsGeek", "M1"));
        assert_eq!(board.effects[2], (2, 405));
        assert!(board.kinds.contains(&(2, LightKind::Breathing)));
        assert!(board.kinds.contains(&(4, LightKind::Wave)));
        assert!(!board.kinds.iter().any(|(_, kind)| *kind == LightKind::Starlight));
    }
}
