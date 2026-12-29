//! The buttons of a mouse that is not in the device base (Razer's, Corsair's, SteelSeries', a small maker's, an MX), on its drawing: the
//! device only gives their numbers, and the drawing says where each one shows. No I/O.

use rigsapp_ipc::{
    CORSAIR_BUTTONS, CORSAIR_DIAL_LEFT, RAZER_BUTTONS, RAZER_KEYS, SMALL_BUTTONS, STEELSERIES_BUTTONS, THUMB_WHEEL,
};

use super::mouse::beside;
use crate::drawings::{self, Model};
use crate::{DeviceControlRow, MouseButtonRow, shapes};

/// What the page draws around the mouse.
#[derive(Default)]
pub struct ButtonMap {
    /// The id of its drawing; empty: any mouse's.
    pub drawing: &'static str,
    pub rows: Vec<MouseButtonRow>,
    /// The most labels on one side of each drawing, and the buttons on neither.
    pub top_rows: i32,
    pub left_rows: i32,
    pub unplaced: i32,
}

/// Where a button is: on which drawing, on which side of it its label goes, and its outline.
struct Spot {
    view: &'static str,
    side: i32,
    x: f32,
    y: f32,
    shape: String,
    added: bool,
}

/// The part of the drawings that shows a control, by its number on the device.
fn part(control: u16, drawing: &str) -> Option<&'static str> {
    if (RAZER_BUTTONS..RAZER_KEYS).contains(&control) {
        return Some(match control % 0x1000 {
            0x01 => "left",
            0x02 => "right",
            0x03 => "middle",
            0x04 => "back",
            0x05 => "forward",
            0x0B => "front-1",
            0x0C => "front-2",
            0x0F => "sniper",
            0x34 => "tilt-left",
            0x35 => "tilt-right",
            0x60 => "dpi",
            0x6A => "wheel-mode",
            _ => return None,
        });
    }
    if (CORSAIR_BUTTONS..CORSAIR_DIAL_LEFT).contains(&control) {
        return Some(match control - CORSAIR_BUTTONS {
            1 => "left",
            2 => "right",
            3 => "middle",
            4 => "back",
            5 => "forward",
            // The Dark Core's drawing names its parts after an older one, with other buttons.
            7 if drawing == "darkcore" => "sniper",
            8 if drawing == "darkcore" => "profile",
            10 if drawing == "darkcore" => "dpi",
            6 => "dpi",
            7 => "dpi-up",
            8 => "dpi-down",
            9 => "sniper",
            10 => "profile",
            11 => "profile-up",
            12 => "profile-down",
            13 => "option",
            14 => "tilt-left",
            15 => "tilt-right",
            16 => "right-back",
            17 => "right-forward",
            _ => return None,
        });
    }
    if control >= SMALL_BUTTONS {
        // The same roles.
        let first = if control < STEELSERIES_BUTTONS {
            SMALL_BUTTONS
        } else {
            STEELSERIES_BUTTONS
        };
        return Some(match control - first {
            1 => "left",
            2 => "right",
            3 => "middle",
            4 => "back",
            5 => "forward",
            6 => "dpi",
            7 => "dpi-up",
            8 => "dpi-down",
            10 => "profile",
            14 => "tilt-left",
            15 => "tilt-right",
            16 => "right-back",
            17 => "right-forward",
            _ => return None,
        });
    }
    Some(match control {
        THUMB_WHEEL => "thumb-wheel",
        0x50 => "left",
        0x51 => "right",
        0x52 => "middle",
        0x53 => "back",
        0x56 => "forward",
        // On the MX Master 4 the thumb rest is a button, and the gesture one is elsewhere.
        0xC3 | 0xD0 | 0xD7 if drawing != "mxmaster4" => "gesture",
        0x1A0 => "gesture",
        0xC4 => "wheel-mode",
        0xED | 0xFD => "dpi",
        0x5B => "tilt-left",
        0x5D => "tilt-right",
        _ => return None,
    })
}

/// The buttons a drawing does not show although they are seen from above, in its units.
fn unseen(drawing: &str, part: &str) -> Option<(f32, f32)> {
    Some(match (drawing, part) {
        ("basiliskv3" | "basiliskv3pro" | "basiliskv3pro35k" | "basiliskv3x", "sniper") => (28.0, 172.0),
        ("mxmaster3s", "forward") => (73.0, 233.0),
        ("mxmaster3s", "back") => (73.0, 251.0),
        ("mxmaster4", "forward") => (84.0, 239.0),
        ("mxmaster4", "back") => (84.0, 256.0),
        ("darkcore", "forward") => (45.0, 180.0),
        ("darkcore", "back") => (45.0, 206.0),
        ("ironclawwireless" | "ironclawse", "option") => (31.0, 156.0),
        ("katarpro", "forward") => (8.0, 150.0),
        ("katarpro", "back") => (6.0, 184.0),
        ("m65ultra", "sniper") => (24.0, 172.0),
        ("m75", "right-forward") => (193.0, 175.0),
        ("m75", "right-back") => (191.0, 235.0),
        ("m75wireless", "right-forward") => (193.0, 155.0),
        ("m75wireless", "right-back") => (191.0, 215.0),
        // The drawing of any mouse.
        ("", "right") => (135.0, 100.0),
        ("", "middle") => (100.0, 60.0),
        ("", "tilt-left") => (94.0, 88.0),
        ("", "tilt-right") => (106.0, 88.0),
        ("", "forward") => (33.0, 169.0),
        ("", "back") => (31.0, 213.0),
        ("", "dpi") => (100.0, 135.0),
        _ => return None,
    })
}

/// The twelve keys under the thumb of a Naga or of a Scimitar, seen from the side: three rows of four, the front
/// of the mouse on the left.
fn thumb_key(control: u16) -> Option<Spot> {
    let first = match control {
        RAZER_BUTTONS..RAZER_KEYS => 0x40,
        CORSAIR_BUTTONS..CORSAIR_DIAL_LEFT => 19,
        _ => return None,
    };
    let key = (control % 0x1000).checked_sub(first).filter(|key| *key < 12)?;
    let (column, row) = (f32::from(key / 3), f32::from(key % 3));
    let (x, y) = (128.0 + column * 46.0, 82.0 + row * 26.0);
    let (units, tall) = shapes::mouse_drawing("", "left");
    Some(Spot {
        view: "left",
        side: i32::from(column >= 2.0),
        x: x / units,
        y: y / tall,
        shape: shapes::rounded(x - 20.0, y - 10.0, 40.0, 20.0, 4.0),
        added: true,
    })
}

fn spot(control: u16, model: Option<&'static Model>, tilts: bool) -> Option<Spot> {
    if let Some(spot) = thumb_key(control) {
        return Some(spot);
    }
    let drawing = model.map_or("", |model| model.id);
    let part = part(control, drawing)?;
    let (units, tall) = shapes::mouse_drawing(drawing, "top");
    let on_top = |x: f32, y: f32, shape: String, added: bool| Spot {
        view: "top",
        // A wheel is not always in the middle: what is pushed to the left is told on the left.
        side: match part {
            "tilt-left" => 0,
            "tilt-right" => 1,
            _ => i32::from(x >= 0.5),
        },
        x,
        y,
        shape,
        added,
    };
    if let Some((x, y)) = model.and_then(|model| model.place(part)) {
        let shape = model.and_then(|model| model.part(part))?.path.clone();
        return Some(on_top(x, y, shape, false));
    }
    if let Some((x, y)) = unseen(drawing, part) {
        let (at_x, at_y) = (x / units, y / tall);
        let (shape, added) = match drawing {
            "" => shapes::mouse_button("", "top", part, at_x, at_y, tilts),
            _ => (shapes::rounded(x - 7.0, y - 8.0, 14.0, 16.0, 4.0), true),
        };
        return Some(on_top(at_x, at_y, shape, added));
    }
    // Beside the wheel, where the drawings that have it show an arrow.
    let away = match part {
        "tilt-left" => -25.0,
        "tilt-right" => 25.0,
        _ => return None,
    };
    let (x, y) = model?.place("middle")?;
    let x = x * units + away;
    let shape = shapes::rounded(x - 7.0, y * tall - 12.0, 14.0, 24.0, 4.0);
    Some(on_top(x / units, y, shape, false))
}

/// The buttons `controls` of the mouse called `name`, each with its place around the drawing.
pub fn button_map(name: &str, controls: &[DeviceControlRow]) -> ButtonMap {
    let model = drawings::named("mouse", name);
    let number = |row: &DeviceControlRow| u16::try_from(row.control).unwrap_or(u16::MAX);
    let tilts = controls
        .iter()
        .any(|row| part(number(row), "").is_some_and(|part| part.starts_with("tilt-")));
    let mut spots: Vec<Option<Spot>> = Vec::new();
    for row in controls {
        let found = spot(number(row), model, tilts);
        // Two buttons are never drawn on one: the second is listed.
        let taken = |found: &Spot| spots.iter().flatten().any(|other| other.shape == found.shape);
        let found = found.filter(|found| !taken(found));
        spots.push(found);
    }
    let places: Vec<_> = spots
        .iter()
        .map(|spot| {
            let spot = spot.as_ref()?;
            // At the same height, the closest to its label comes first: the lines do not cross.
            let away = if spot.side == 0 { spot.x } else { 1.0 - spot.x };
            Some((spot.view, spot.side, spot.y, away))
        })
        .collect();
    let labels = beside(&places);
    let most = |view: &str| {
        let rows = spots.iter().zip(&labels).filter_map(|(spot, label)| {
            let spot = spot.as_ref().filter(|spot| spot.view == view)?;
            label.map(|(_, _, rows)| (spot.view, rows))
        });
        rows.map(|(_, rows)| rows).max().unwrap_or(0)
    };
    let (top_rows, left_rows) = (most("top"), most("left"));
    let unplaced = spots.iter().filter(|spot| spot.is_none()).count();
    let rows = controls
        .iter()
        .zip(spots)
        .zip(labels)
        .map(|((control, spot), label)| {
            let (side, row, rows) = label.unwrap_or_default();
            let mut shown = MouseButtonRow {
                button: control.control.to_string().into(),
                control: control.control,
                job: control.job.clone(),
                action: control.action.clone(),
                moves: control.moves,
                side,
                row,
                rows,
                ..MouseButtonRow::default()
            };
            if let Some(spot) = spot {
                shown.view = spot.view.into();
                (shown.x, shown.y) = (spot.x, spot.y);
                shown.shape = spot.shape.into();
                shown.added = spot.added;
            }
            shown
        })
        .collect();
    ButtonMap {
        drawing: model.map_or("", |model| model.id),
        rows,
        top_rows,
        left_rows,
        unplaced: i32::try_from(unplaced).unwrap_or(0),
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_ipc::RAZER_HYPERSHIFT;

    use super::*;

    fn map(name: &str, controls: &[u16]) -> ButtonMap {
        let row = |&control: &u16| DeviceControlRow {
            control: control.into(),
            ..DeviceControlRow::default()
        };
        button_map(name, &controls.iter().map(row).collect::<Vec<_>>())
    }

    /// Every button placed is found by a click where its line ends.
    fn all_answer(map: &ButtonMap) {
        for view in ["top", "left"] {
            let (units, tall) = shapes::mouse_drawing(map.drawing, view);
            let shapes = map.rows.iter().map(|row| match row.view == view {
                true => row.shape.to_string(),
                false => String::new(),
            });
            for (index, row) in map.rows.iter().enumerate().filter(|(_, row)| row.view == view) {
                let found = shapes::hit(shapes.clone(), row.x * units, row.y * tall);
                assert_eq!(found, Some(index), "{:#X} of {}", row.control, map.drawing);
            }
        }
    }

    #[test]
    fn the_buttons_of_steelseries_mice_are_on_their_drawings() {
        const MICE: [&str; 17] = [
            "Rival 3",
            "Rival 3 Gen 2",
            "Rival 3 Wireless",
            "Rival 3 Wireless Gen 2",
            "Rival 5",
            "Aerox 3",
            "Aerox 3 Wireless",
            "Aerox 3 Wireless Gen 2",
            "Aerox 5",
            "Aerox 5 Wireless",
            "Aerox 9 Wireless",
            "Prime",
            "Prime+",
            "Prime Mini",
            "Prime Wireless",
            "Prime Mini Wireless",
            "Rival Pro / Sensei Pro",
        ];
        for name in MICE {
            let roles: &[u16] = match name {
                "Aerox 5" | "Aerox 5 Wireless" | "Rival 5" => &[1, 2, 3, 4, 5, 6, 19, 20, 21],
                _ => &[1, 2, 3, 4, 5, 6],
            };
            let controls: Vec<u16> = roles.iter().map(|role| STEELSERIES_BUTTONS + role).collect();
            let map = map(&format!("SteelSeries {name}"), &controls);
            println!("{name}: {:?}, {} listed", map.drawing, map.unplaced);
            all_answer(&map);
        }
    }

    #[test]
    fn the_buttons_of_razer_mice_are_on_their_drawings() {
        const SIMPLE: [u16; 5] = [2, 3, 4, 5, 0x60];
        const BASILISK: [u16; 10] = [2, 3, 0x34, 0x35, 5, 4, 0x0F, 0x6A, 0x60, 0x0E];
        let on = |layer: u16, buttons: &[u16]| buttons.iter().map(|button| layer + button).collect::<Vec<_>>();
        for layer in [RAZER_BUTTONS, RAZER_HYPERSHIFT] {
            for name in ["Basilisk V3", "Basilisk V3 Pro", "Basilisk V3 35K"] {
                let map = map(&format!("Razer {name}"), &on(layer, &BASILISK));
                assert!(!map.drawing.is_empty(), "{name}");
                // The profile button is under the mouse.
                assert_eq!((map.unplaced, map.left_rows), (1, 0), "{name}");
                assert_eq!(map.rows.iter().filter(|row| row.view == "top").count(), 9);
                all_answer(&map);
            }
        }
        for name in ["Viper V3 Pro", "DeathAdder V4 Pro", "Orochi V2", "DeathAdder Essential"] {
            let map = map(name, &on(RAZER_BUTTONS, &SIMPLE));
            assert!(!map.drawing.is_empty() && map.unplaced <= 1, "{name}: {}", map.unplaced);
            all_answer(&map);
        }
        let naga = [&[2, 3, 0x34, 0x35, 0x0B, 0x0C][..], &(0x40..=0x4B).collect::<Vec<_>>()].concat();
        let naga = map("Naga V3 Pro", &on(RAZER_BUTTONS, &naga));
        assert_eq!((naga.left_rows, naga.unplaced), (6, 0));
        all_answer(&naga);
    }

    #[test]
    fn the_buttons_of_corsair_mice_are_on_their_drawings() {
        // The name of the mouse, its buttons, and how many of them its drawing cannot show.
        let mice: [(&str, &[u16], i32); 12] = [
            // Its DPI button is under it.
            ("M75", &[2, 3, 4, 5, 16, 17, 6], 1),
            ("M75 WIRELESS", &[2, 3, 5, 4, 17, 16, 6], 1),
            ("M75 AIR", &[2, 3, 5, 4], 0),
            ("M65 RGB ULTRA WIRELESS", &[2, 3, 4, 5, 7, 8, 9], 0),
            ("IRONCLAW RGB WIRELESS", &[2, 3, 5, 4, 7, 8, 11, 12, 13], 0),
            ("IRONCLAW WIRELESS SE", &[2, 3, 5, 4, 7, 8, 11, 12, 13], 0),
            ("DARK CORE RGB PRO SE", &[2, 3, 5, 4, 7, 8, 10], 0),
            ("SABRE v3 PRO", &[2, 3, 5, 4], 0),
            ("KATAR PRO XT", &[2, 3, 4, 5, 6], 0),
            ("HARPOON v2 WIRELESS", &[2, 3, 6, 4, 5], 0),
            ("SCIMITAR ELITE WIRELESS", &[2, 3, 6, 10], 0),
            ("SCIMITAR ELITE WIRELESS SE", &[2, 3, 6, 10], 1),
        ];
        for (name, buttons, unplaced) in mice {
            let thumb = (19..=30).filter(|_| name.starts_with("SCIMITAR"));
            let buttons = buttons.iter().copied().chain(thumb).map(|role| CORSAIR_BUTTONS + role);
            let map = map(name, &buttons.collect::<Vec<_>>());
            assert!(!map.drawing.is_empty(), "{name}");
            assert_eq!(map.unplaced, unplaced, "{name}");
            assert_eq!(map.left_rows > 0, name.starts_with("SCIMITAR"), "{name}");
            all_answer(&map);
        }
        // The dial of a keyboard is on no mouse.
        assert_eq!(map("M75", &[CORSAIR_DIAL_LEFT]).unplaced, 1);
    }

    #[test]
    fn the_buttons_of_mx_mice_are_on_their_drawings() {
        let master = map("MX Master 4", &[0x52, 0x53, 0x56, 0xC3, 0xC4, 0x1A0, THUMB_WHEEL]);
        assert_eq!((master.drawing, master.unplaced), ("mxmaster4", 1));
        all_answer(&master);
        let master = map("MX Master 3S", &[0x52, 0x53, 0x56, 0xC3, 0xC4, THUMB_WHEEL]);
        assert_eq!((master.drawing, master.unplaced), ("mxmaster3s", 0));
        all_answer(&master);
    }

    #[test]
    fn a_mouse_without_a_drawing_has_the_one_of_any_mouse() {
        let map = map("Unknown", &[0x51, 0x52, 0x53, 0x56, 0x5B, 0x5D, 0xED, 0x10A]);
        assert_eq!((map.drawing, map.unplaced), ("", 1));
        all_answer(&map);
    }
}
