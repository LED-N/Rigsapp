//! Keyboard key lists (`z,q,s,d`, `letters`, `all`, `0x0A`) and colours given to them, as
//! `led set` and the profiles write them.

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::key_colours::KeyColours;

/// One `<keys> <colour>` pair: the LED indices and their colour.
pub type Change = (Vec<u8>, Rgb);

/// `a,z,e ff0000 numpad 00ff00` → the LEDs of each list and their colour.
pub fn parse_changes(spec: &DeviceSpec, words: &[&str]) -> Result<Vec<Change>, String> {
    if words.len() % 2 != 0 {
        return Err("expected pairs of <keys> <colour>, e.g. `all 202020 z,q,s,d ff0000`".to_owned());
    }
    words
        .chunks_exact(2)
        .map(|pair| parse_change(spec, pair[0], pair[1]))
        .collect()
}

/// The pairs of a profile, `[["all", "202020"], ["z,q,s,d", "ff0000"]]`.
pub fn parse_pairs(spec: &DeviceSpec, pairs: &[(String, String)]) -> Result<Vec<Change>, String> {
    pairs
        .iter()
        .map(|(keys, colour)| parse_change(spec, keys, colour))
        .collect()
}

fn parse_change(spec: &DeviceSpec, keys: &str, colour: &str) -> Result<Change, String> {
    Ok((resolve_keys(spec, keys)?, colour.parse::<Rgb>()?))
}

/// `a,z,letters,0x0A` → LED indices: key ids, groups, `all` (every key of the device file)
/// and raw LED indices in hexadecimal (to find a key missing from the file).
pub fn resolve_keys(spec: &DeviceSpec, list: &str) -> Result<Vec<u8>, String> {
    let mut leds = Vec::new();
    for word in list.split(',') {
        let found: Vec<u8> = if word.eq_ignore_ascii_case("all") {
            spec.keys.iter().map(|key| key.led).collect()
        } else if let Some(key) = spec.key(word) {
            vec![key.led]
        } else if let Some(hex) = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")) {
            let led = u8::from_str_radix(hex, 16).map_err(|_| format!("invalid LED index \"{word}\""))?;
            let count = spec.protocol.key_led_count().unwrap_or(0);
            if u16::from(led) >= count {
                return Err(format!("LED index {word}: the {} has {count}", spec.name));
            }
            vec![led]
        } else {
            let group: Vec<u8> = spec.keys_in_group(word).map(|key| key.led).collect();
            if group.is_empty() {
                return Err(format!(
                    "unknown key or group \"{word}\" (`rigsapp-cli led keys` lists them)"
                ));
            }
            group
        };
        leds.extend(found);
    }
    Ok(leds)
}

/// These keys, by their ids in the device file, in `colour`: what the interface asks. No
/// group, no raw LED index; one unknown key refuses the list.
pub fn change_for_keys<S: AsRef<str>>(spec: &DeviceSpec, ids: &[S], colour: Rgb) -> Result<Change, String> {
    if ids.is_empty() {
        return Err("no key given".to_owned());
    }
    let leds = ids
        .iter()
        .map(|id| {
            let id = id.as_ref();
            spec.key(id)
                .map(|key| key.led)
                .ok_or_else(|| format!("the {} has no key \"{id}\"", spec.name))
        })
        .collect::<Result<Vec<u8>, String>>()?;
    Ok((leds, colour))
}

/// The colour of every key of the device file in `colours`, as changes (one per colour): made
/// on other colours, they give `colours` on the keys and leave every other LED as it is.
pub fn picture_changes(spec: &DeviceSpec, colours: &KeyColours) -> Vec<Change> {
    let mut changes: Vec<Change> = Vec::new();
    for key in &spec.keys {
        let Some(colour) = colours.get(key.led) else { continue };
        match changes.iter_mut().find(|(_, of)| *of == colour) {
            Some((leds, _)) => leds.push(key.led),
            None => changes.push((vec![key.led], colour)),
        }
    }
    changes
}

/// The keys' colours in `colours` as a profile writes them, over every key off: the most
/// common colour for `all` (when it is not black), then the keys of each other colour.
/// [`parse_pairs`] reads them back to the same colours on the keys.
pub fn pairs_for(spec: &DeviceSpec, colours: &KeyColours) -> Vec<(String, String)> {
    // By colour, in the order of the device file: the ids of its keys.
    let mut by_colour: Vec<(Rgb, Vec<&str>)> = Vec::new();
    for key in &spec.keys {
        let Some(colour) = colours.get(key.led) else { continue };
        match by_colour.iter_mut().find(|(of, _)| *of == colour) {
            Some((_, ids)) => ids.push(&key.id),
            None => by_colour.push((colour, vec![&key.id])),
        }
    }
    // The first of the most common ones: `max_by_key` alone would take the last.
    let background = by_colour
        .iter()
        .rev()
        .max_by_key(|(_, ids)| ids.len())
        .map(|(colour, _)| *colour)
        .filter(|colour| *colour != Rgb::BLACK);
    let mut pairs = Vec::new();
    if let Some(colour) = background {
        pairs.push(("all".to_owned(), colour.to_string()));
    }
    for (colour, ids) in by_colour {
        // What the pairs start from: black without `all`.
        if colour != background.unwrap_or(Rgb::BLACK) {
            pairs.push((ids.join(","), colour.to_string()));
        }
    }
    pairs
}

/// The keys of the device file have the same colour in both (other LEDs may differ).
pub fn same_on_keys(spec: &DeviceSpec, one: &KeyColours, other: &KeyColours) -> bool {
    spec.keys.iter().all(|key| one.get(key.led) == other.get(key.led))
}

/// `colours` with each change applied, in order (a later pair wins).
pub fn with_changes(colours: &KeyColours, changes: &[Change]) -> KeyColours {
    let mut colours = colours.clone();
    for (leds, colour) in changes {
        for &led in leds {
            colours.set(led, *colour);
        }
    }
    colours
}

/// Number of LED indices whose colour differs (`get` is `None` for both beyond the last one).
pub fn changed_leds(before: &KeyColours, after: &KeyColours) -> usize {
    (0..=u8::MAX).filter(|&led| before.get(led) != after.get(led)).count()
}

#[cfg(test)]
mod tests {
    use rigsapp_core::device_db::DeviceDb;

    use super::*;

    fn k70() -> DeviceSpec {
        DeviceDb::builtin().unwrap().find_id("k70").unwrap().clone()
    }

    #[test]
    fn resolves_keys_groups_and_raw_leds() {
        let spec = k70();
        assert_eq!(resolve_keys(&spec, "a"), Ok(vec![0x0E]));
        assert_eq!(resolve_keys(&spec, "Z,Q,s,d"), Ok(vec![0x1A, 0x0F, 0x1B, 0x27]));
        assert_eq!(resolve_keys(&spec, "arrows").map(|leds| leds.len()), Ok(4));
        assert_eq!(resolve_keys(&spec, "all").map(|leds| leds.len()), Ok(113));
        assert_eq!(resolve_keys(&spec, "0x0a,esc"), Ok(vec![0x0A, 0x00]));
        for bad in ["nope", "a,,z", "0x90", "0xZZ", ""] {
            assert!(resolve_keys(&spec, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parses_key_colour_pairs() {
        let spec = k70();
        let changes = parse_changes(&spec, &["all", "202020", "a,z", "#FF0000"]).unwrap();
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[1], (vec![0x0E, 0x1A], Rgb::new(0xFF, 0, 0)));
        assert!(parse_changes(&spec, &["all"]).is_err());
        assert!(parse_changes(&spec, &["all", "red"]).is_err());
        let pairs = [("a,z".to_owned(), "FF0000".to_owned())];
        assert_eq!(parse_pairs(&spec, &pairs).unwrap(), changes[1..]);
    }

    #[test]
    fn takes_keys_by_their_ids_only() {
        let spec = k70();
        let red = Rgb::new(0xFF, 0, 0);
        assert_eq!(change_for_keys(&spec, &["z", "Q"], red), Ok((vec![0x1A, 0x0F], red)));
        // What a command line may say, the interface may not.
        for bad in [&["letters"][..], &["all"], &["0x0A"], &["z", "nope"], &[]] {
            assert!(change_for_keys(&spec, bad, red).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_picture_is_written_as_changes_and_as_profile_pairs() {
        let spec = k70();
        let red = Rgb::new(0xFF, 0, 0);
        let grey = Rgb::new(0x20, 0x20, 0x20);
        let black = KeyColours::default();

        // Every key off: nothing to say over black.
        assert!(pairs_for(&spec, &black).is_empty());
        assert_eq!(picture_changes(&spec, &black).len(), 1);

        // Grey, four keys red, one off, and a LED no key has in another colour.
        let mut picture = with_changes(
            &black,
            &parse_changes(&spec, &["all", "202020", "z,q,s,d", "ff0000", "esc", "000000"]).unwrap(),
        );
        let spare = (0..=143u8).find(|led| spec.key_at_led(*led).is_none()).unwrap();
        picture.set(spare, Rgb::new(1, 2, 3));
        let pairs = pairs_for(&spec, &picture);
        assert_eq!(
            pairs,
            [
                ("all".to_owned(), "202020".to_owned()),
                ("esc".to_owned(), "000000".to_owned()),
                ("z,q,s,d".to_owned(), "FF0000".to_owned()),
            ]
        );
        let read_back = with_changes(&black, &parse_pairs(&spec, &pairs).unwrap());
        assert!(same_on_keys(&spec, &read_back, &picture));
        assert_ne!(read_back, picture, "the spare LED is not a key");

        // As changes on other colours: the keys take the picture, the spare LED stays.
        let stored = KeyColours::uniform(Rgb::new(9, 9, 9));
        let changed = with_changes(&stored, &picture_changes(&spec, &picture));
        assert!(same_on_keys(&spec, &changed, &picture));
        assert_eq!(changed.get(spare), Some(Rgb::new(9, 9, 9)));
        assert_eq!(changed.get(spec.key("z").unwrap().led), Some(red));
        assert_eq!(changed.get(spec.key("a").unwrap().led), Some(grey));

        // Mostly off: no `all`, and the keys off are not named.
        let few = with_changes(&black, &parse_changes(&spec, &["z,q,s,d", "ff0000"]).unwrap());
        assert_eq!(pairs_for(&spec, &few), [("z,q,s,d".to_owned(), "FF0000".to_owned())]);
    }

    #[test]
    fn applies_changes_in_order_and_counts_them() {
        let red = Rgb::new(0xFF, 0, 0);
        let blue = Rgb::new(0, 0, 0xFF);
        let stored = KeyColours::uniform(Rgb::new(0x20, 0x20, 0x20));
        let changes = vec![(vec![0x0E, 0x1A], red), (vec![0x1A, 0x0F], blue)];
        let colours = with_changes(&stored, &changes);
        assert_eq!(colours.get(0x0E), Some(red));
        // A later pair wins over an earlier one.
        assert_eq!(colours.get(0x1A), Some(blue));
        assert_eq!(colours.get(0x0F), Some(blue));
        assert_eq!(colours.get(0x00), stored.get(0x00));
        assert_eq!(changed_leds(&stored, &colours), 3);
        assert_eq!(changed_leds(&stored, &stored), 0);
        assert_eq!(
            changed_leds(&KeyColours::default(), &KeyColours::uniform(red)),
            rigsapp_hid::key_colours::LED_COUNT
        );
    }
}
