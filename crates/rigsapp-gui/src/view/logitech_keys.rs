//! A Logitech, Razer or Corsair keyboard drawn key by key, from the keys it says it can light: where each
//! one is, what is written on it, in the shape the keyboard page draws ([`KeyboardView`]). No
//! model is known here: a key the keyboard does not name is not drawn, and the drawing shrinks
//! to what is left. No I/O, no window.

use rigsapp_ipc::protocol::KeyboardAbilities;
use rigsapp_ipc::{DeviceLight, DeviceLighting, KeyPlace, KeyboardDetails, KeyboardKey, key_usage};

use super::keyboard::KeyboardView;
use crate::keys::KeyNames;

/// Unlit, and what a key shows under an effect: the drawing plays none.
const UNLIT: &str = "000000";
/// The country of a layout with the wide, flat Enter.
const UNITED_STATES: u8 = 1;
/// The key beside the left Shift that only the other layouts have, and the one over Enter that
/// only the American one has.
const BESIDE_SHIFT: u8 = 0x64;
const OVER_ENTER: u8 = 0x31;

/// Keys that type a sign, side by side: `(first x, y, HID usages from left to right)`.
const SIGNS: [(f32, f32, &[u8]); 5] = [
    (
        0.0,
        1.25,
        &[
            0x35, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x2D, 0x2E,
        ],
    ),
    (
        1.5,
        2.25,
        &[0x14, 0x1A, 0x08, 0x15, 0x17, 0x1C, 0x18, 0x0C, 0x12, 0x13, 0x2F, 0x30],
    ),
    (
        1.75,
        3.25,
        &[0x04, 0x16, 0x07, 0x09, 0x0A, 0x0B, 0x0D, 0x0E, 0x0F, 0x33, 0x34, 0x32],
    ),
    (1.25, 4.25, &[BESIDE_SHIFT]),
    (
        2.25,
        4.25,
        &[0x1D, 0x1B, 0x06, 0x19, 0x05, 0x11, 0x10, 0x36, 0x37, 0x38],
    ),
];
/// Where each key from F1 to F12 starts.
const FUNCTION_X: [f32; 12] = [2.0, 3.0, 4.0, 5.0, 6.5, 7.5, 8.5, 9.5, 11.0, 12.0, 13.0, 14.0];

type Box4 = (f32, f32, f32, f32);

/// `(HID usage, (x, y, w, h), group, label, French label, name, French name)`. An empty French
/// one is the same as the other.
type Named = (
    u8,
    Box4,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);
#[rustfmt::skip]
const NAMED: &[Named] = &[
    (0x29, (0.0, 0.0, 1.0, 1.0), "", "Esc", "Échap", "Esc", "Échap"),
    (0x2A, (13.0, 1.25, 2.0, 1.0), "", "←", "", "Backspace", "Retour arrière"),
    (0x2B, (0.0, 2.25, 1.5, 1.0), "", "Tab", "", "Tab", ""),
    (0x28, (13.75, 2.25, 1.25, 2.0), "", "Enter", "Entrée", "Enter", "Entrée"),
    (0x39, (0.0, 3.25, 1.75, 1.0), "", "Caps", "Verr Maj", "Caps Lock", "Verr. Maj"),
    (0x2C, (3.75, 5.25, 6.25, 1.0), "", "Space", "Espace", "Space", "Espace"),
    (0xE1, (0.0, 4.25, 1.25, 1.0), "modifiers", "Shift", "Maj", "Left Shift", "Maj gauche"),
    (0xE5, (12.25, 4.25, 2.75, 1.0), "modifiers", "Shift", "Maj", "Right Shift", "Maj droite"),
    (0xE0, (0.0, 5.25, 1.25, 1.0), "modifiers", "Ctrl", "", "Left Ctrl", "Ctrl gauche"),
    (0xE3, (1.25, 5.25, 1.25, 1.0), "modifiers", "Win", "", "Left Windows", "Windows gauche"),
    (0xE2, (2.5, 5.25, 1.25, 1.0), "modifiers", "Alt", "", "Alt", ""),
    (0xE6, (10.0, 5.25, 1.25, 1.0), "modifiers", "Alt", "Alt Gr", "Right Alt", "Alt Gr"),
    (0xE7, (11.25, 5.25, 1.25, 1.0), "modifiers", "Win", "", "Right Windows", "Windows droite"),
    (0x65, (12.5, 5.25, 1.25, 1.0), "modifiers", "Menu", "", "Menu", ""),
    (0xE4, (13.75, 5.25, 1.25, 1.0), "modifiers", "Ctrl", "", "Right Ctrl", "Ctrl droite"),
    (0x46, (15.25, 0.0, 1.0, 1.0), "navigation", "PrtSc", "Impr", "Print Screen", "Impr. écran"),
    (0x47, (16.25, 0.0, 1.0, 1.0), "navigation", "ScrLk", "Arrêt", "Scroll Lock", "Arrêt défil"),
    (0x48, (17.25, 0.0, 1.0, 1.0), "navigation", "Pause", "", "Pause", ""),
    (0x49, (15.25, 1.25, 1.0, 1.0), "navigation", "Ins", "Inser", "Insert", "Inser"),
    (0x4A, (16.25, 1.25, 1.0, 1.0), "navigation", "Home", "Début", "Home", "Début"),
    (0x4B, (17.25, 1.25, 1.0, 1.0), "navigation", "Pg ↑", "", "Page Up", "Page précédente"),
    (0x4C, (15.25, 2.25, 1.0, 1.0), "navigation", "Del", "Suppr", "Delete", "Suppr"),
    (0x4D, (16.25, 2.25, 1.0, 1.0), "navigation", "End", "Fin", "End", "Fin"),
    (0x4E, (17.25, 2.25, 1.0, 1.0), "navigation", "Pg ↓", "", "Page Down", "Page suivante"),
    (0x52, (16.25, 4.25, 1.0, 1.0), "arrows", "↑", "", "Up", "Haut"),
    (0x50, (15.25, 5.25, 1.0, 1.0), "arrows", "←", "", "Left", "Gauche"),
    (0x51, (16.25, 5.25, 1.0, 1.0), "arrows", "↓", "", "Down", "Bas"),
    (0x4F, (17.25, 5.25, 1.0, 1.0), "arrows", "→", "", "Right", "Droite"),
    (0x53, (18.5, 1.25, 1.0, 1.0), "numpad", "Num", "", "Num Lock", "Verr. num"),
    (0x54, (19.5, 1.25, 1.0, 1.0), "numpad", "/", "", "Keypad /", "Pavé num. /"),
    (0x55, (20.5, 1.25, 1.0, 1.0), "numpad", "*", "", "Keypad *", "Pavé num. *"),
    (0x56, (21.5, 1.25, 1.0, 1.0), "numpad", "-", "", "Keypad -", "Pavé num. -"),
    (0x57, (21.5, 2.25, 1.0, 2.0), "numpad", "+", "", "Keypad +", "Pavé num. +"),
    (0x58, (21.5, 4.25, 1.0, 2.0), "numpad", "Ent", "Entr", "Keypad Enter", "Pavé num. Entrée"),
    (0x5F, (18.5, 2.25, 1.0, 1.0), "numpad", "7", "", "Keypad 7", "Pavé num. 7"),
    (0x60, (19.5, 2.25, 1.0, 1.0), "numpad", "8", "", "Keypad 8", "Pavé num. 8"),
    (0x61, (20.5, 2.25, 1.0, 1.0), "numpad", "9", "", "Keypad 9", "Pavé num. 9"),
    (0x5C, (18.5, 3.25, 1.0, 1.0), "numpad", "4", "", "Keypad 4", "Pavé num. 4"),
    (0x5D, (19.5, 3.25, 1.0, 1.0), "numpad", "5", "", "Keypad 5", "Pavé num. 5"),
    (0x5E, (20.5, 3.25, 1.0, 1.0), "numpad", "6", "", "Keypad 6", "Pavé num. 6"),
    (0x59, (18.5, 4.25, 1.0, 1.0), "numpad", "1", "", "Keypad 1", "Pavé num. 1"),
    (0x5A, (19.5, 4.25, 1.0, 1.0), "numpad", "2", "", "Keypad 2", "Pavé num. 2"),
    (0x5B, (20.5, 4.25, 1.0, 1.0), "numpad", "3", "", "Keypad 3", "Pavé num. 3"),
    (0x62, (18.5, 5.25, 2.0, 1.0), "numpad", "0", "", "Keypad 0", "Pavé num. 0"),
    (0x63, (20.5, 5.25, 1.0, 1.0), "numpad", ".", "", "Keypad .", "Pavé num. ."),
];

/// The same for the lights that are no ordinary key, by Logitech's number: a strip over the
/// keyboard and a column on its left.
#[rustfmt::skip]
const OTHERS: &[Named] = &[
    (210, (0.0, -1.25, 1.5, 1.0), "", "Logo", "", "Logo", ""),
    (153, (13.0, -1.25, 1.0, 1.0), "media", "Light", "Lum", "Brightness key", "Touche de luminosité"),
    (158, (15.25, -1.25, 1.0, 1.0), "media", "Prev", "Préc", "Previous track", "Piste précédente"),
    (155, (16.25, -1.25, 1.0, 1.0), "media", "Play", "Lect", "Play/pause", "Lecture/pause"),
    (157, (17.25, -1.25, 1.0, 1.0), "media", "Next", "Suiv", "Next track", "Piste suivante"),
    (156, (18.5, -1.25, 1.0, 1.0), "media", "Mute", "Muet", "Mute", "Muet"),
    (180, (-1.25, 1.25, 1.0, 1.0), "game", "G1", "", "G1", ""),
    (181, (-1.25, 2.25, 1.0, 1.0), "game", "G2", "", "G2", ""),
    (182, (-1.25, 3.25, 1.0, 1.0), "game", "G3", "", "G3", ""),
    (183, (-1.25, 4.25, 1.0, 1.0), "game", "G4", "", "G4", ""),
    (184, (-1.25, 5.25, 1.0, 1.0), "game", "G5", "", "G5", ""),
    // The older keyboards': a G910 has nine G keys, a G810 lights for its locks.
    (188, (3.0, -1.25, 1.0, 1.0), "game", "G7", "", "G7", ""),
    (189, (4.0, -1.25, 1.0, 1.0), "game", "G8", "", "G8", ""),
    (212, (5.0, -1.25, 1.0, 1.0), "game", "G9", "", "G9", ""),
    (209, (2.0, 6.5, 11.0, 0.5), "", "", "", "Nameplate", "Plaque"),
    (213, (7.0, -1.25, 1.0, 1.0), "", "A", "", "Caps Lock light", "Voyant Verr. Maj"),
    (214, (8.0, -1.25, 1.0, 1.0), "", "⇳", "", "Scroll Lock light", "Voyant Arrêt défil"),
    (215, (6.0, -1.25, 1.0, 1.0), "", "1", "", "Num Lock light", "Voyant Verr. num"),
    // Razer's, by the numbers of `rigsapp_hid::razer::keys`.
    (211, (1.75, -1.25, 1.5, 1.0), "", "Wheel", "Molette", "Wheel", "Molette"),
    (190, (-1.25, 0.0, 1.0, 1.0), "macros", "M1", "", "M1", ""),
    (191, (-1.25, 1.25, 1.0, 1.0), "macros", "M2", "", "M2", ""),
    (192, (-1.25, 2.25, 1.0, 1.0), "macros", "M3", "", "M3", ""),
    (193, (-1.25, 3.25, 1.0, 1.0), "macros", "M4", "", "M4", ""),
    (194, (-1.25, 4.25, 1.0, 1.0), "macros", "M5", "", "M5", ""),
    (195, (-1.25, 5.25, 1.0, 1.0), "macros", "M6", "", "M6", ""),
    (196, (19.75, -1.25, 1.0, 1.0), "media", "Dial", "Mol", "Dial", "Molette"),
    (200, (-2.0, 0.0, 0.5, 6.25), "", "", "", "Left bar", "Barre de gauche"),
    (201, (22.75, 0.0, 0.5, 6.25), "", "", "", "Right bar", "Barre de droite"),
    (202, (0.0, 6.5, 22.5, 0.5), "", "", "", "Wrist rest", "Repose-poignets"),
    // Corsair's, by the numbers of `rigsapp_hid::corsair_bragi`: keys, then lights.
    (185, (-1.25, 0.0, 1.0, 1.0), "game", "G6", "", "G6", ""),
    (160, (10.0, -1.25, 1.0, 1.0), "media", "Rec", "Enr", "Record", "Enregistrement"),
    (161, (11.0, -1.25, 1.0, 1.0), "media", "Prof", "", "Profile key", "Touche de profil"),
    (162, (12.0, -1.25, 1.0, 1.0), "media", "Game", "Jeu", "Game mode key", "Touche du mode jeu"),
    (159, (14.0, -1.25, 1.0, 1.0), "media", "Stop", "", "Stop", ""),
    (163, (19.75, -1.25, 1.0, 1.0), "media", "Lock", "Verr", "Windows lock key", "Touche de verrouillage Windows"),
    (186, (20.75, -1.25, 1.0, 1.0), "media", "Help", "Aide", "Assistant key", "Touche de l’assistant"),
    (187, (21.75, -1.25, 1.0, 1.0), "media", "Elg", "", "Elgato key", "Touche Elgato"),
    (170, (11.25, 5.25, 1.25, 1.0), "modifiers", "Fn", "", "Fn", ""),
    (203, (3.5, -1.25, 1.5, 1.0), "", "Side", "Côté", "Side", "Côté"),
    (204, (5.25, -1.25, 1.5, 1.0), "", "Front", "Avant", "Front", "Avant"),
    (205, (7.0, -1.25, 1.5, 1.0), "", "Under", "Dessous", "Underneath", "Dessous"),
    (206, (8.75, -1.25, 1.25, 1.0), "", "DPI", "", "DPI light", "Lumière du DPI"),
    (207, (1.75, -1.25, 1.5, 1.0), "", "Mic", "Micro", "Microphone", "Micro"),
    (208, (1.75, -1.25, 5.0, 0.5), "", "", "", "Bars and logo", "Barres et logo"),
    (216, (10.25, -1.25, 1.5, 1.0), "", "Back", "Arrière", "Back", "Arrière"),
];

/// Lights without a name: a strip under a mouse, the keys of a keypad, the zones of a keyboard.
const PLAIN_LIGHTS: std::ops::RangeInclusive<u8> = 220..=239;

/// Where the American layout puts the keys it shapes in another way.
fn american(usage: u8) -> Option<Box4> {
    Some(match usage {
        0x28 => (12.75, 3.25, 2.25, 1.0),
        OVER_ENTER => (13.5, 2.25, 1.5, 1.0),
        0xE1 => (0.0, 4.25, 2.25, 1.0),
        _ => return None,
    })
}

/// A key as it is drawn; `None`: a light nobody has described.
fn key(zone: u8, american_layout: bool, names: &KeyNames, french: bool) -> Option<KeyboardKey> {
    let usage = key_usage(zone);
    let named = match usage {
        Some(usage) => NAMED.iter().find(|named| named.0 == usage),
        None => OTHERS.iter().find(|named| named.0 == zone),
    };
    let own = usage.filter(|_| american_layout).and_then(american);
    let made = |(x, y, w, h): Box4, group: &str, label: &str, name: String, fr: Option<&str>| KeyboardKey {
        key: zone.to_string(),
        name,
        fr: fr.map(str::to_owned),
        label: label.to_owned(),
        group: (!group.is_empty()).then(|| group.to_owned()),
        place: Some(KeyPlace { x, y, w, h }),
        color: UNLIT.to_owned(),
    };
    if let Some(&(_, place, group, label, fr_label, name, fr)) = named {
        let label = if french && !fr_label.is_empty() {
            fr_label
        } else {
            label
        };
        let fr = (!fr.is_empty()).then_some(fr);
        return Some(made(own.unwrap_or(place), group, label, name.to_owned(), fr));
    }
    if PLAIN_LIGHTS.contains(&zone) {
        let index = zone - PLAIN_LIGHTS.start();
        let place = (f32::from(index % 5), f32::from(index / 5), 1.0, 1.0);
        let number = index + 1;
        let fr = format!("Lumière {number}");
        return Some(made(
            place,
            "",
            &number.to_string(),
            format!("Light {number}"),
            Some(&fr),
        ));
    }
    let usage = usage?;
    if let Some((x, number)) = FUNCTION_X.into_iter().zip(1u8..).nth(usage.wrapping_sub(0x3A).into()) {
        let name = format!("F{number}");
        return Some(made((x, 0.0, 1.0, 1.0), "function", &name, name.clone(), None));
    }
    let on_board = match usage {
        // One key, which the two layouts number each in its own way.
        OVER_ENTER if !american_layout => 0x32,
        other => other,
    };
    let place = own.or_else(|| {
        SIGNS.iter().find_map(|(first, y, usages)| {
            let mut x = *first;
            for known in *usages {
                if *known == on_board {
                    return Some((x, *y, 1.0, 1.0));
                }
                x += 1.0;
            }
            None
        })
    })?;
    // Windows gives one name to both numbers of that key.
    let name = names.name(if usage == 0x32 { OVER_ENTER } else { usage });
    Some(match usage {
        // The number row: the digit is on the key, whatever it types alone.
        0x1E..=0x27 => {
            let digit = ((usage - 0x1D) % 10).to_string();
            let name = if name == digit { name } else { format!("{name} {digit}") };
            made(place, "numbers", &digit, name, None)
        }
        _ => {
            let letter = name.len() == 1 && name.starts_with(|c: char| c.is_ascii_alphabetic());
            let group = if letter { "letters" } else { "symbols" };
            // "\\ (ISO)": what is in brackets does not fit on the key.
            let label = name.split(" (").next().unwrap_or_default().to_owned();
            made(place, group, &label, name, None)
        }
    })
}

/// The keyboard with its colours; empty when none of its keys has one of its own.
pub fn board(lighting: Option<&DeviceLighting>, names: &KeyNames, french: bool) -> KeyboardView {
    let mut view = KeyboardView::default();
    let Some(lighting) = lighting else { return view };
    let zone_of = |usage: u8| lighting.keys.iter().any(|zone| key_usage(*zone) == Some(usage));
    let american_layout = match lighting.country {
        Some(country) => country == UNITED_STATES,
        None => zone_of(OVER_ENTER) && !zone_of(BESIDE_SHIFT),
    };
    let absent = |zone: u8| match key_usage(zone) {
        Some(BESIDE_SHIFT) => american_layout,
        // The two numbers of one key: the other one is there too.
        Some(OVER_ENTER) => !american_layout && zone_of(0x32),
        Some(0x32) => american_layout,
        _ => false,
    };
    let shown = lighting.keys.iter().filter(|zone| !absent(**zone));
    let mut keys: Vec<KeyboardKey> = shown
        .filter_map(|zone| {
            let mut key = key(*zone, american_layout, names, french)?;
            if let Some(colour) = lighting.light.as_ref().and_then(|light| light.key_colour(*zone)) {
                colour.clone_into(&mut key.color);
            }
            Some(key)
        })
        .collect();
    if keys.is_empty() {
        return view;
    }
    // A small keyboard has no row of F keys: Esc is then beside the 1.
    if !zone_of(0x3A) {
        let esc = keys.iter_mut().find(|key| key.label == "Esc" || key.label == "Échap");
        if let Some(place) = esc.and_then(|key| key.place.as_mut())
            && !zone_of(0x35)
        {
            place.y = 1.25;
        }
    }
    let mut places: Vec<&mut KeyPlace> = keys.iter_mut().filter_map(|key| key.place.as_mut()).collect();
    let left = places.iter().map(|place| place.x).fold(f32::INFINITY, f32::min);
    let top = places.iter().map(|place| place.y).fold(f32::INFINITY, f32::min);
    let (mut width, mut height) = (0.0f32, 0.0f32);
    for place in &mut places {
        place.x -= left;
        place.y -= top;
        width = width.max(place.x + place.w);
        height = height.max(place.y + place.h);
    }
    view.set(KeyboardDetails {
        device: String::new(),
        name: String::new(),
        firmware: String::new(),
        width: Some(width),
        height: Some(height),
        keys,
        stores: false,
        own_lighting: lighting.light.is_none(),
        tuned: false,
        can: KeyboardAbilities::default(),
        untested: false,
        onboard: 0,
        effects: false,
        plays_alone: false,
        show: rigsapp_core::light_show::Show::default(),
        matches: None,
        missing_games: Vec::new(),
        brightness: None,
        max_brightness: 0,
        profile: None,
        trial: false,
        pending: false,
        can_undo: false,
        not_written: None,
        vendor_app: None,
    });
    view
}

/// The lights with `color` on `keys`; on everything when none is named, or all are. An effect
/// that has a colour keeps going with that one.
pub fn painted(lighting: &DeviceLighting, keys: &[u8], every_key: bool, color: &str) -> DeviceLight {
    let color = color.to_owned();
    if keys.is_empty() || every_key {
        return match &lighting.light {
            Some(DeviceLight::Breathing {
                period_ms, brightness, ..
            }) => DeviceLight::Breathing {
                color,
                period_ms: *period_ms,
                brightness: *brightness,
            },
            Some(DeviceLight::Ripple { .. }) => DeviceLight::Ripple { color },
            Some(DeviceLight::Reactive { .. }) => DeviceLight::Reactive { color },
            Some(DeviceLight::Starlight { .. }) => DeviceLight::Starlight { color },
            _ => DeviceLight::Fixed {
                color,
                keys: std::collections::BTreeMap::new(),
            },
        };
    }
    let mut light = match &lighting.light {
        Some(light @ DeviceLight::Fixed { .. }) => light.clone(),
        _ => DeviceLight::Fixed {
            color: UNLIT.to_owned(),
            keys: std::collections::BTreeMap::new(),
        },
    };
    light.paint(keys, &color);
    light
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lighting(keys: impl IntoIterator<Item = u8>, country: Option<u8>) -> DeviceLighting {
        DeviceLighting {
            effects: vec!["fixed".to_owned()],
            paced: true,
            keys: keys.into_iter().collect(),
            country,
            light: None,
        }
    }

    fn full(country: Option<u8>) -> DeviceLighting {
        let keys = (1..=45).chain(47..=98).chain(104..=111).chain(153..=158);
        lighting(keys.chain(180..=184).chain([210]), country)
    }

    fn overlaps(view: &KeyboardView) -> Vec<(String, String)> {
        let keys = &view.details().unwrap().keys;
        let mut found = Vec::new();
        for (index, a) in keys.iter().enumerate() {
            for b in &keys[index + 1..] {
                let (p, q) = (a.place.unwrap(), b.place.unwrap());
                if p.x < q.x + q.w && q.x < p.x + p.w && p.y < q.y + q.h && q.y < p.y + p.h {
                    found.push((a.name.clone(), b.name.clone()));
                }
            }
        }
        found
    }

    #[test]
    fn every_key_has_a_place_of_its_own_on_both_layouts() {
        let european = board(Some(&full(Some(4))), &KeyNames::english(), false);
        // All but 154, which nobody has described.
        let count = full(None).keys.len() - 1;
        assert_eq!(european.details().unwrap().keys.len(), count);
        assert_eq!(overlaps(&european), []);
        let keys = (1..=46).chain(48..=96).chain(98..=98).chain(104..=111);
        let american = board(Some(&lighting(keys, Some(1))), &KeyNames::english(), false);
        assert_eq!(overlaps(&american), []);
        assert_eq!(american.key_at(13.9, 2.5).as_deref(), Some("46"), "over Enter");
        assert_eq!(american.key_at(13.0, 3.5).as_deref(), Some("37"), "Enter");
        // Corsair's own keys and lights: of a keyboard, then of a mouse and of a headset.
        let keys = (1..=98).chain(104..=110).chain(155..=163).chain([153, 170, 208, 210]);
        let keyboard = keys.chain(180..=187);
        let others = [
            vec![203, 204, 205, 206, 210, 211, 216],
            vec![207, 210],
            (220..=229).collect(),
        ];
        for zones in others.into_iter().chain([keyboard.collect()]) {
            let count = zones.len();
            let drawn = board(Some(&lighting(zones, None)), &KeyNames::english(), false);
            assert_eq!(overlaps(&drawn), []);
            assert!(drawn.details().unwrap().keys.len() + 3 > count);
        }
        // A keyboard that names both keys of a pair shows one.
        let both = board(Some(&lighting(1..=98, Some(4))), &KeyNames::english(), false);
        assert_eq!(overlaps(&both), []);
    }

    #[test]
    fn a_smaller_keyboard_makes_a_smaller_drawing() {
        let size = |view: &KeyboardView| {
            let details = view.details().unwrap();
            (details.width.unwrap(), details.height.unwrap())
        };
        let whole = board(Some(&full(Some(4))), &KeyNames::english(), false);
        assert_eq!(size(&whole), (23.75, 7.5));
        // No F keys, no arrows: Esc comes down.
        let sixty = (1..=39).chain(40..=49).chain(51..=53).chain([97]).chain(104..=111);
        let small = board(
            Some(&lighting(sixty.filter(|key| *key != 50), Some(4))),
            &KeyNames::english(),
            false,
        );
        assert_eq!(size(&small), (15.0, 5.0));
        assert_eq!(small.key_at(0.5, 0.5).as_deref(), Some("38"));
        assert!(
            board(Some(&lighting([], None)), &KeyNames::english(), false)
                .details()
                .is_none()
        );
    }

    #[test]
    fn keys_are_named_as_the_layout_types_them() {
        let azerty = KeyNames::with(&[(0x14, "A"), (0x04, "Q"), (0x33, "M"), (0x10, ","), (0x1E, "&")]);
        let view = board(Some(&full(Some(4))), &azerty, true);
        let key = |zone: &str| {
            view.details()
                .unwrap()
                .keys
                .iter()
                .find(|key| key.key == zone)
                .cloned()
                .unwrap()
        };
        assert_eq!(key("17").label, "A");
        assert_eq!(key("48").group.as_deref(), Some("letters"));
        assert_eq!(key("13").group.as_deref(), Some("symbols"));
        assert_eq!((key("27").label.as_str(), key("27").name.as_str()), ("1", "& 1"));
        assert_eq!(key("38").label, "Échap");
        assert_eq!((key("47").label.as_str(), key("97").label.as_str()), ("\\", "\\"));
        assert_eq!(view.group_keys("game").len(), 5);
    }

    #[test]
    fn a_colour_goes_to_the_keys_chosen_or_to_all() {
        let mut lights = full(None);
        lights.light = Some(DeviceLight::Cycle {
            period_ms: 5000,
            brightness: 100,
        });
        let light = painted(&lights, &[1, 2], false, "FF0000");
        assert_eq!(light.key_colour(1), Some("FF0000"));
        assert_eq!(light.key_colour(3), Some(UNLIT));
        lights.light = Some(light);
        let all = painted(&lights, &[1, 2], true, "00FF00");
        assert_eq!((all.key_colour(1), all.key_colour(3)), (Some("00FF00"), Some("00FF00")));
        lights.light = Some(DeviceLight::Ripple {
            color: "FF0000".to_owned(),
        });
        assert_eq!(painted(&lights, &[], false, "00FF00").kind(), "ripple");
    }
}
