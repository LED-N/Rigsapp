//! The devices of the home page and of the first start, at the foot of the window: which one is
//! which, in what order, and which one is shown first. No I/O.

use crate::{DockEntry, Gear};

/// Each device with its key, the same from one day to the next.
fn named(devices: Vec<Gear>) -> Vec<DockEntry> {
    let mut entries: Vec<DockEntry> = Vec::new();
    for gear in devices {
        let id = if gear.unit.is_empty() {
            gear.device.clone()
        } else {
            gear.unit.clone()
        };
        let same = entries
            .iter()
            .filter(|entry| entry.gear.unit == gear.unit && entry.gear.device == gear.device)
            .count();
        let key = if same == 0 {
            id
        } else {
            format!("{id} #{}", same + 1).into()
        };
        entries.push(DockEntry { gear, key });
    }
    entries
}

/// The devices at the foot of the window, always in the same order: those plugged in, and the
/// pages of the navigation none of them opens (no key: they are not on the home page).
pub fn dock(devices: Vec<Gear>, navigation: &[Gear]) -> Vec<DockEntry> {
    let order = |kind: &str| {
        [
            "mouse",
            "keyboard",
            "headset",
            "microphone",
            "webcam",
            "gamepad",
            "deck",
        ]
        .iter()
        .position(|known| *known == kind)
        .unwrap_or(7)
    };
    let mut entries = named(devices);
    let opens = |page: i32| entries.iter().any(|entry| entry.gear.page == page);
    let missing: Vec<_> = navigation
        .iter()
        .filter(|gear| gear.page > 0 && !opens(gear.page))
        .map(|gear| DockEntry {
            gear: gear.clone(),
            key: "".into(),
        })
        .collect();
    entries.extend(missing);
    entries.sort_by_key(|entry| order(&entry.gear.kind));
    // Two of a kind: their names tell them apart, not their kind.
    let kinds: Vec<_> = entries.iter().map(|entry| entry.gear.kind.clone()).collect();
    for (at, entry) in entries.iter_mut().enumerate() {
        // The lights of a microphone already have a name of their own.
        entry.gear.several = entry.gear.kind != "microphone"
            && kinds
                .iter()
                .enumerate()
                .any(|(other, kind)| other != at && *kind == entry.gear.kind);
    }
    entries
}

/// The device to show first: the keyboard, or the mouse, or any.
pub fn first(entries: &[DockEntry]) -> Option<&DockEntry> {
    let known = || entries.iter().filter(|entry| !entry.key.is_empty());
    ["keyboard", "mouse"]
        .iter()
        .find_map(|kind| known().find(|entry| entry.gear.kind == *kind))
        .or_else(|| known().next())
}

/// The device a choice of the first start is about: the one shown already when it is one of them.
/// `keyboard`: the one whose light is offered.
pub fn about<'a>(entries: &'a [DockEntry], what: &str, shown: &str, keyboard: &str) -> Option<&'a DockEntry> {
    let meant = |entry: &&DockEntry| {
        !entry.key.is_empty()
            && match what {
                "wireless" => entry.gear.wireless && entry.gear.percent >= 0,
                "keyboard" => entry.gear.kind == what && entry.gear.unit == keyboard,
                _ => entry.gear.kind == what,
            }
    };
    entries
        .iter()
        .filter(|entry| entry.key == shown)
        .find(meant)
        .or_else(|| entries.iter().find(meant))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gear(kind: &str, name: &str) -> Gear {
        Gear {
            kind: kind.into(),
            name: name.into(),
            device: name.into(),
            ..Gear::default()
        }
    }

    #[test]
    fn every_device_is_at_the_foot_of_the_window_once() {
        let page = |page, gear: Gear| Gear { page, ..gear };
        let devices = vec![
            page(0, gear("headset", "h")),
            page(3, gear("keyboard", "k")),
            page(2, gear("mouse", "m")),
            page(2, gear("mouse", "n")),
        ];
        let mut second = page(2, gear("mouse", "n"));
        second.several = true;
        // The page of a microphone not used yet, and a device that sleeps.
        let navigation = [second, page(3, gear("keyboard", "k")), page(1, gear("microphone", ""))];
        let found = dock(devices, &navigation);
        let shown: Vec<_> = found
            .iter()
            .map(|entry| (entry.key.as_str(), entry.gear.page))
            .collect();
        assert_eq!(shown, [("m", 2), ("n", 2), ("k", 3), ("h", 0), ("", 1)]);
        assert!(found[0].gear.several && found[1].gear.several && !found[2].gear.several);
    }

    #[test]
    fn two_of_the_same_are_told_apart() {
        let found = dock(vec![gear("mouse", "G203"), gear("mouse", "G203")], &[]);
        let keys: Vec<_> = found.iter().map(|entry| entry.key.as_str()).collect();
        assert_eq!(keys, ["G203", "G203 #2"]);
        assert_eq!(first(&found).unwrap().key, "G203");
    }

    #[test]
    fn a_choice_shows_the_device_it_is_about() {
        let wireless = |gear: Gear| Gear {
            wireless: true,
            percent: 60,
            ..gear
        };
        let unit = |unit: &str, gear: Gear| Gear {
            unit: unit.into(),
            ..gear
        };
        let devices = vec![
            gear("mouse", "m"),
            wireless(gear("mouse", "n")),
            unit("k70", gear("keyboard", "k")),
            unit("apex", gear("keyboard", "a")),
            wireless(gear("headset", "h")),
        ];
        let microphone = Gear {
            page: 1,
            ..gear("microphone", "")
        };
        let found = dock(devices, &[microphone]);
        let shown = |what, now| about(&found, what, now, "apex").map(|entry| entry.key.as_str());
        assert_eq!(shown("mouse", "h"), Some("m"));
        assert_eq!(shown("mouse", "n"), Some("n"), "it stays");
        assert_eq!(shown("wireless", "h"), Some("h"), "it stays");
        assert_eq!(shown("wireless", "k70"), Some("n"));
        assert_eq!(shown("keyboard", "k70"), Some("apex"));
        assert_eq!(shown("microphone", "m"), None, "it has a page only");
        assert_eq!(shown("computer", "m"), None);
    }
}
