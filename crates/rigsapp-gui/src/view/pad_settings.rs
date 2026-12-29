//! The settings game controllers have themselves, for the controllers page: what each is about
//! and the section it goes in. No I/O.

use crate::DeviceSettingRow;
use crate::logitech_page::Place;

/// What a button that does nothing has for a value (`rigsapp_hid::controllers::press`).
const NOTHING: i32 = 99;

/// The families looked for less often: folded in their section.
const RARE: [&str; 13] = [
    "turbo",
    "turbo-shortcut",
    "trigger-given-start",
    "trigger-given-end",
    "stick-given-start",
    "stick-given-end",
    "stick-square",
    "stick-precision",
    "stick-speed",
    "stick-steady",
    "stick-calibration",
    "stick-rebound",
    "vibration-least",
];

/// Tells what a row is about, apart from its button or its side; its section, and whether it is
/// a rare one.
pub fn sort(row: &mut DeviceSettingRow) -> (Place, bool) {
    let id = row.setting.to_string();
    let (part, family) = split(&id);
    (row.part, row.family) = (part.into(), family.as_str().into());
    // Its own work first, nothing at all last: the page takes them apart.
    if family == "button" {
        let mut values: Vec<i32> = slint::Model::iter(&row.values).collect();
        values.sort_by_key(|value| (*value == NOTHING, *value != 0));
        row.values = slint::ModelRc::from(values.as_slice());
    }
    // The place of what is chosen, for the lists.
    let chosen = slint::Model::iter(&row.values).position(|value| value == row.value);
    row.number = chosen.and_then(|place| i32::try_from(place).ok()).unwrap_or(-1);
    let family = family.as_str();
    let starts = |start: &str| family.starts_with(start);
    let place = match family {
        "button" | "turbo" | "turbo-shortcut" | "swap-abxy" | "dpad-no-diagonal" => Place::Buttons,
        "swap-sticks" | "swap-stick-dpad" => Place::Sticks,
        "swap-triggers" => Place::Triggers,
        "dock-light" | "dock-brightness" => Place::Lights,
        _ if starts("vibration") || starts("trigger-vibration") => Place::Vibration,
        _ if starts("trigger") => Place::Triggers,
        _ if starts("stick") => Place::Sticks,
        _ if starts("motion") => Place::Motion,
        _ if starts("light") => Place::Lights,
        // Whatever is not known yet is never left out.
        _ => Place::Device,
    };
    (place, RARE.contains(&family))
}

/// "left-stick-start": "left" and "stick-start"; "button-a": "a" and "button".
fn split(id: &str) -> (&str, String) {
    for (start, family) in [("button-", "button"), ("turbo-", "turbo")] {
        if let Some(name) = id.strip_prefix(start).filter(|name| *name != "shortcut") {
            return (name, family.to_owned());
        }
    }
    for side in ["left", "right"] {
        if let Some(rest) = id.strip_prefix(side).and_then(|rest| rest.strip_prefix('-')) {
            return (side, rest.to_owned());
        }
        if let Some(rest) = id.strip_prefix("vibration-").and_then(|rest| rest.strip_prefix(side)) {
            return (side, format!("vibration{rest}"));
        }
    }
    ("", id.to_owned())
}

/// The buttons that have a place on the drawing, in the order of `PadPlaces` (`pad-map.slint`),
/// under each of their names.
const PLACES: [&[&str]; 19] = [
    &["lt"],
    &["lb"],
    &["up"],
    &["down"],
    &["left"],
    &["right"],
    &["ls"],
    &["rt"],
    &["rb"],
    &["y", "triangle"],
    &["b", "circle"],
    &["a", "cross"],
    &["x", "square"],
    &["rs"],
    &["view", "share"],
    &["menu"],
    &["home"],
    &["l4", "pl", "paddle-left"],
    &["r4", "pr", "paddle-right"],
];

/// Those that the drawing shows without a label.
const UNLABELLED: [&str; 6] = ["x", "square", "view", "share", "menu", "home"];

/// The row of each place of the drawing, -1 without any; the rows that need a line of their own.
pub fn places(buttons: &[DeviceSettingRow]) -> (Vec<i32>, Vec<i32>) {
    let number = |row: usize| i32::try_from(row).unwrap_or(-1);
    let find = |name: &&str| buttons.iter().position(|row| row.part == **name);
    let at: Vec<i32> = (PLACES.iter())
        .map(|names| names.iter().find_map(&find).map_or(-1, number))
        .collect();
    let labelled = |row: usize| at.contains(&number(row)) && !UNLABELLED.contains(&buttons[row].part.as_str());
    let loose = (0..buttons.len()).filter(|row| !labelled(*row)).map(number).collect();
    (at, loose)
}

/// How far each stick is ignored, and from where it is at its most: left, then right.
pub fn zones(rows: &[DeviceSettingRow]) -> Vec<i32> {
    let value = |part: &str, family: &str| {
        let row = rows.iter().find(|row| row.part == part && row.family == family);
        row.map_or(-1, |row| row.value)
    };
    ["left", "right"]
        .into_iter()
        .flat_map(|side| [value(side, "stick-start"), value(side, "stick-end")])
        .collect()
}

/// Takes out the rows of the left and of the right side. Under the name of its side, a setting
/// does not repeat it.
pub fn take_sides(rows: &mut Vec<DeviceSettingRow>) -> [Vec<DeviceSettingRow>; 2] {
    let mut sides = [Vec::new(), Vec::new()];
    for mut row in std::mem::take(rows) {
        let side = match row.part.as_str() {
            "left" => &mut sides[0],
            "right" => &mut sides[1],
            _ => {
                rows.push(row);
                continue;
            }
        };
        row.part = "side".into();
        side.push(row);
    }
    sides
}

/// What tells best how each section is set.
#[derive(Default)]
pub struct Summary {
    pub values: Vec<DeviceSettingRow>,
    /// The other side is set otherwise.
    pub uneven: Vec<bool>,
}

pub fn summary(sections: &[Vec<DeviceSettingRow>]) -> Summary {
    let mut summary = Summary::default();
    for rows in sections {
        let first = rows.iter().find(|row| row.kind != "switch").or(rows.first());
        let uneven = |left: &DeviceSettingRow| {
            let right = |row: &&DeviceSettingRow| row.part == "right" && row.family == left.family;
            let differs = |right: &DeviceSettingRow| (right.value, right.on) != (left.value, left.on);
            left.part == "left" && rows.iter().find(right).is_some_and(differs)
        };
        summary.uneven.push(rows.iter().any(uneven));
        summary.values.push(first.cloned().unwrap_or_default());
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(part: &str, family: &str, value: i32) -> DeviceSettingRow {
        DeviceSettingRow {
            part: part.into(),
            family: family.into(),
            value,
            ..DeviceSettingRow::default()
        }
    }

    #[test]
    fn a_button_is_on_the_drawing_or_in_the_list() {
        let buttons = ["cross", "square", "paddle-left", "m3"].map(|name| row(name, "button", 0));
        let (at, loose) = places(&buttons);
        assert_eq!((at.len(), at[11], at[12], at[17], at[0]), (19, 0, 1, 2, -1));
        // The drawing says nothing of the last one, and has no label for the square.
        assert_eq!(loose, [1, 3]);
    }

    #[test]
    fn the_two_sides_are_apart() {
        let mut rows = vec![
            row("left", "stick-start", 6),
            row("right", "stick-start", 12),
            row("", "swap-sticks", 0),
        ];
        assert_eq!(zones(&rows), [6, -1, 12, -1]);
        let told = summary(std::slice::from_ref(&rows));
        assert_eq!((told.values[0].value, told.uneven[0]), (6, true));
        let [left, right] = take_sides(&mut rows);
        assert_eq!((left.len(), right.len(), rows.len()), (1, 1, 1));
        assert_eq!((right[0].part.as_str(), right[0].value), ("side", 12));
    }

    #[test]
    fn each_setting_goes_in_its_section() {
        let sorted = |id: &str| {
            let mut row = DeviceSettingRow {
                setting: id.into(),
                ..DeviceSettingRow::default()
            };
            let (place, rare) = sort(&mut row);
            (place, rare, row.part.to_string(), row.family.to_string())
        };
        let expected = [
            ("button-m1", Place::Buttons, false, "m1", "button"),
            ("turbo-a", Place::Buttons, true, "a", "turbo"),
            ("turbo-shortcut", Place::Buttons, true, "", "turbo-shortcut"),
            ("left-stick-invert-x", Place::Sticks, false, "left", "stick-invert-x"),
            (
                "right-trigger-effect-force",
                Place::Triggers,
                false,
                "right",
                "trigger-effect-force",
            ),
            (
                "trigger-effects-strength",
                Place::Triggers,
                false,
                "",
                "trigger-effects-strength",
            ),
            (
                "left-trigger-vibration",
                Place::Vibration,
                false,
                "left",
                "trigger-vibration",
            ),
            (
                "vibration-right-least",
                Place::Vibration,
                true,
                "right",
                "vibration-least",
            ),
            ("motion-button", Place::Motion, false, "", "motion-button"),
            ("light", Place::Lights, false, "", "light"),
            ("profile", Place::Device, false, "", "profile"),
            ("something-new", Place::Device, false, "", "something-new"),
        ];
        for (id, place, rare, part, family) in expected {
            assert_eq!(sorted(id), (place, rare, part.to_owned(), family.to_owned()), "{id}");
        }
    }
}
