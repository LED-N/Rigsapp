use std::collections::BTreeSet;

use rigsapp_core::light_show::Show;
use rigsapp_ipc::{KeyboardDetails, KeyboardEdit, KeyboardKey};
use slint::{Color, SharedString};

use super::mouse::colour_of;
use crate::{KeyCap, KeyCapGroup, KeyboardCard};

/// The keys chosen: their ids. A `BTreeSet` is a sorted set (a `std::set`).
pub type Chosen = BTreeSet<String>;

/// What the page knows of the keyboard.
#[derive(Debug, Default)]
pub struct KeyboardView {
    details: Option<KeyboardDetails>,
    /// Why it could not be read, while it has not been.
    error: String,
}

impl KeyboardView {
    pub fn set(&mut self, details: KeyboardDetails) {
        self.error.clear();
        self.details = Some(details);
    }

    /// Nothing to show (the service is gone, the keyboard unplugged).
    pub fn clear(&mut self) {
        self.error.clear();
        self.details = None;
    }

    /// It could not be read. `false`: what was read before still shows.
    pub fn failed(&mut self, error: &str) -> bool {
        if self.details.is_some() {
            return false;
        }
        error.clone_into(&mut self.error);
        true
    }

    /// It could not be read so far.
    pub fn has_failed(&self) -> bool {
        !self.error.is_empty()
    }

    pub fn details(&self) -> Option<&KeyboardDetails> {
        self.details.as_ref()
    }

    /// A change of the user, shown at once (the service's answer shows it as it then is).
    /// `false`: nothing the page shows changes.
    pub fn show_ahead(&mut self, edit: &KeyboardEdit, ram: bool) -> bool {
        let Some(details) = self.details.as_mut() else {
            return false;
        };
        let before = details.clone();
        apply(details, edit);
        let changed = *details != before;
        if changed && ram {
            details.trial = true;
        } else if changed {
            details.pending = true;
            details.can_undo = true;
        }
        changed
    }

    pub fn card(&self, present: bool, ram: bool, chosen: &Chosen) -> KeyboardCard {
        let Some(details) = &self.details else {
            return KeyboardCard {
                present,
                error: self.error.as_str().into(),
                ..KeyboardCard::default()
            };
        };
        let mut colours = details
            .keys
            .iter()
            .filter(|key| chosen.contains(&key.key))
            .map(|key| key.color.as_str());
        let first = colours.next();
        let mixed = first.is_some_and(|first| colours.any(|colour| colour != first));
        KeyboardCard {
            present,
            read: true,
            error: SharedString::default(),
            device: details.device.as_str().into(),
            name: details.name.as_str().into(),
            firmware: details.firmware.as_str().into(),
            width: details.width.unwrap_or(0.0),
            height: details.height.unwrap_or(0.0),
            stores: details.stores,
            own_lighting: details.own_lighting,
            brightness: match details.brightness {
                Some(level) => i32::from(level),
                // Colours Rigsapp shows itself, never dimmed: at their fullest.
                None if !details.stores && !details.own_lighting => i32::from(details.max_brightness),
                None => -1,
            },
            max_brightness: i32::from(details.max_brightness),
            profile: details.profile.as_deref().unwrap_or_default().into(),
            ram,
            pending: details.pending,
            can_undo: details.can_undo,
            vendor_app: details.vendor_app.as_deref().unwrap_or_default().into(),
            not_written: details.not_written.as_deref().unwrap_or_default().into(),
            chosen: i32::try_from(details.keys.iter().filter(|key| chosen.contains(&key.key)).count())
                .unwrap_or(i32::MAX),
            all_chosen: self.all_chosen(chosen),
            effects: details.effects,
            plays_alone: details.plays_alone,
            has_depth: details.can.depth,
            has_second: details.can.second,
            has_tap: details.can.tap,
            has_actions: details.can.actions,
            has_screen: details.can.screen,
            has_memory: details.can.memory,
            gives_back: details.can.own_lighting,
            untested: details.untested,
            unplaced: details.keys.iter().any(|key| key.place.is_none()),
            chosen_names: SharedString::default(),
            colour: first.map_or(Color::from_rgb_u8(255, 255, 255), colour_of),
            mixed,
        }
    }

    /// The first keys chosen, by their names: "Z, Q, S, D".
    pub fn chosen_names(&self, chosen: &Chosen, french: bool) -> String {
        const SHOWN: usize = 6;
        let mut names = self
            .details
            .iter()
            .flat_map(|details| &details.keys)
            .filter(|key| chosen.contains(&key.key))
            .map(|key| key.fr.as_deref().filter(|_| french).unwrap_or(&key.name));
        let mut text = names.by_ref().take(SHOWN).collect::<Vec<_>>().join(", ");
        if names.next().is_some() {
            text.push('…');
        }
        text
    }

    /// The keys, in the keyboard's order.
    pub fn keys(&self, chosen: &Chosen) -> Vec<KeyCap> {
        let Some(details) = &self.details else {
            return Vec::new();
        };
        details
            .keys
            .iter()
            .map(|key| {
                let colour = colour_of(&key.color);
                let place = key.place.unwrap_or(rigsapp_ipc::KeyPlace {
                    x: 0.0,
                    y: 0.0,
                    w: 1.0,
                    h: 1.0,
                });
                KeyCap {
                    key: key.key.as_str().into(),
                    name: key.name.as_str().into(),
                    fr: key.fr.as_deref().unwrap_or_default().into(),
                    label: key.label.as_str().into(),
                    placed: key.place.is_some(),
                    x: place.x,
                    y: place.y,
                    w: place.w,
                    h: place.h,
                    colour,
                    lit: key.color != "000000",
                    chosen: chosen.contains(&key.key),
                    note: SharedString::default(),
                    hue: slint::Color::default(),
                }
            })
            .collect()
    }

    /// The groups of the device base, in the order their first key comes, with how many keys
    /// each has and whether they are all chosen.
    pub fn groups(&self, chosen: &Chosen) -> Vec<KeyCapGroup> {
        let Some(details) = &self.details else {
            return Vec::new();
        };
        let mut groups: Vec<(&str, i32, bool)> = Vec::new();
        for key in &details.keys {
            let Some(group) = key.group.as_deref() else { continue };
            let is_chosen = chosen.contains(&key.key);
            match groups.iter_mut().find(|(name, _, _)| *name == group) {
                Some((_, count, all)) => {
                    *count += 1;
                    *all &= is_chosen;
                }
                None => groups.push((group, 1, is_chosen)),
            }
        }
        groups
            .into_iter()
            .map(|(group, count, all)| KeyCapGroup {
                group: SharedString::from(group),
                count,
                chosen: all,
            })
            .collect()
    }

    /// Every key chosen (and there is one).
    fn all_chosen(&self, chosen: &Chosen) -> bool {
        self.details
            .as_ref()
            .is_some_and(|details| !details.keys.is_empty() && details.keys.iter().all(|key| chosen.contains(&key.key)))
    }

    /// The key drawn at this point of the drawing (in key units), if any.
    pub fn key_at(&self, x: f32, y: f32) -> Option<String> {
        self.placed()
            .find(|(_, place)| x >= place.x && x < place.x + place.w && y >= place.y && y < place.y + place.h)
            .map(|(key, _)| key.key.clone())
    }

    /// The keys a rectangle dragged on the drawing touches (in key units, its corners in any
    /// order).
    pub fn keys_in(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<String> {
        let (left, right) = (x0.min(x1), x0.max(x1));
        let (top, bottom) = (y0.min(y1), y0.max(y1));
        self.placed()
            .filter(|(_, place)| {
                place.x < right && place.x + place.w > left && place.y < bottom && place.y + place.h > top
            })
            .map(|(key, _)| key.key.clone())
            .collect()
    }

    /// The keys of `group`; every key for "", those one moves with for "wasd".
    pub fn group_keys(&self, group: &str) -> Vec<String> {
        let Some(details) = &self.details else {
            return Vec::new();
        };
        // On a French keyboard, Z is over S.
        let line = |id: &str| {
            details
                .keys
                .iter()
                .find(|key| key.key == id)?
                .place
                .map(|place| place.y)
        };
        let french = matches!((line("z"), line("s")), (Some(z), Some(s)) if z < s);
        let moving = if french {
            ["z", "q", "s", "d"]
        } else {
            ["w", "a", "s", "d"]
        };
        details
            .keys
            .iter()
            .filter(|key| match group {
                "" => true,
                "wasd" => moving.contains(&key.key.as_str()),
                _ => key.group.as_deref() == Some(group),
            })
            .map(|key| key.key.clone())
            .collect()
    }

    fn placed(&self) -> impl Iterator<Item = (&KeyboardKey, rigsapp_ipc::KeyPlace)> {
        self.details
            .iter()
            .flat_map(|details| &details.keys)
            .filter_map(|key| Some((key, key.place?)))
    }
}

/// What a click or a drag does to the keys chosen: `keys` are the ones it names (none: it
/// fell beside every key).
///
/// - plain: these keys, and only them (beside every key: none);
/// - `adding` (Ctrl or Shift held): they join the others; if they were all chosen already,
///   they leave (a second Ctrl+click on a key lets it go).
pub fn choose(chosen: &mut Chosen, keys: Vec<String>, adding: bool) {
    if !adding {
        *chosen = keys.into_iter().collect();
    } else if !keys.is_empty() && keys.iter().all(|key| chosen.contains(key)) {
        for key in &keys {
            chosen.remove(key);
        }
    } else {
        chosen.extend(keys);
    }
}

/// Makes `edit` on `details`, as the service will: the page shows it ahead, the demo keeps it.
pub fn apply(details: &mut KeyboardDetails, edit: &KeyboardEdit) {
    match edit {
        KeyboardEdit::Colour { keys, color } => {
            // The keyboard leaves its own lighting: the keys not named are unlit.
            details.own_lighting = false;
            details.show.set_effect(keys, None);
            for key in &mut details.keys {
                if keys.contains(&key.key) {
                    key.color.clone_from(color);
                }
            }
        }
        KeyboardEdit::Brightness { level } => {
            if *level <= details.max_brightness && !details.own_lighting {
                details.brightness = Some(*level);
            }
        }
        KeyboardEdit::OwnLighting => {
            if !details.stores {
                details.own_lighting = true;
                details.brightness = None;
                details.show = Show::default();
                for key in &mut details.keys {
                    "000000".clone_into(&mut key.color);
                }
            }
        }
        KeyboardEdit::Effect { .. } | KeyboardEdit::Reaction { .. } | KeyboardEdit::Idle { .. } => {
            if !details.effects {
                return;
            }
            match edit {
                KeyboardEdit::Effect { keys, effect } => details.show.set_effect(keys, effect.clone()),
                KeyboardEdit::Reaction { reaction } => details.show.reaction = *reaction,
                KeyboardEdit::Idle { idle } => details.show.idle.clone_from(idle),
                _ => {}
            }
            details.own_lighting &= details.show.is_empty();
        }
        KeyboardEdit::Match { game, look } => {
            if let Some(looks) = &mut details.matches {
                looks.set(*game, look.clone());
            }
        }
        // What is kept comes back with the service's answer.
        KeyboardEdit::EndTrial | KeyboardEdit::Unknown => {}
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use rigsapp_ipc::KeyPlace;

    use super::*;

    fn key(id: &str, group: Option<&str>, place: Option<(f32, f32, f32)>, color: &str) -> KeyboardKey {
        KeyboardKey {
            key: id.to_owned(),
            name: id.to_uppercase(),
            fr: None,
            label: id.to_uppercase(),
            group: group.map(str::to_owned),
            place: place.map(|(x, y, w)| KeyPlace { x, y, w, h: 1.0 }),
            color: color.to_owned(),
        }
    }

    /// Four keys in a row (the last one wide), one below, one with no place.
    pub(crate) fn small_keyboard() -> KeyboardDetails {
        KeyboardDetails {
            device: "k70".to_owned(),
            name: "Corsair K70 LUX RGB".to_owned(),
            firmware: "3.08".to_owned(),
            width: Some(5.0),
            height: Some(2.0),
            keys: vec![
                key("esc", Some("function"), Some((0.0, 0.0, 1.0)), "000000"),
                key("a", Some("letters"), Some((1.0, 0.0, 1.0)), "202020"),
                key("z", Some("letters"), Some((2.0, 0.0, 1.0)), "FF0000"),
                key("enter", None, Some((3.0, 0.0, 2.0)), "202020"),
                key("space", None, Some((1.0, 1.0, 3.0)), "FFFFFF"),
                key("logo", None, None, "202020"),
            ],
            stores: true,
            own_lighting: false,
            tuned: false,
            can: rigsapp_ipc::protocol::KeyboardAbilities::default(),
            untested: false,
            onboard: 0,
            brightness: None,
            max_brightness: 3,
            effects: false,
            plays_alone: false,
            show: Show::default(),
            matches: None,
            missing_games: Vec::new(),
            profile: None,
            trial: false,
            pending: false,
            can_undo: false,
            not_written: None,
            vendor_app: None,
        }
    }

    fn view() -> KeyboardView {
        let mut view = KeyboardView::default();
        view.set(small_keyboard());
        view
    }

    fn chosen(keys: &[&str]) -> Chosen {
        keys.iter().map(|key| (*key).to_owned()).collect()
    }

    #[test]
    fn a_keyboard_that_stores_nothing_leaves_its_own_lighting_and_goes_back() {
        let mut details = small_keyboard();
        details.stores = false;
        apply(&mut details, &KeyboardEdit::OwnLighting);
        let mut view = KeyboardView::default();
        view.set(details);
        let card = view.card(true, false, &Chosen::new());
        assert!(card.own_lighting && !card.stores);
        assert_eq!(card.brightness, -1);
        assert!(view.keys(&Chosen::new()).iter().all(|key| !key.lit));
        // No colours of Rigsapp's to dim.
        assert!(!view.show_ahead(&KeyboardEdit::Brightness { level: 1 }, false));

        let red = KeyboardEdit::Colour {
            keys: vec!["a".to_owned()],
            color: "FF0000".to_owned(),
        };
        assert!(view.show_ahead(&red, false));
        let card = view.card(true, false, &Chosen::new());
        assert!(!card.own_lighting);
        assert_eq!(card.brightness, 3);
        assert_eq!(view.keys(&Chosen::new()).iter().filter(|key| key.lit).count(), 1);

        assert!(view.show_ahead(&KeyboardEdit::OwnLighting, false));
        assert!(view.card(true, false, &Chosen::new()).own_lighting);

        // One that stores its colours has no such thing.
        let mut storing = small_keyboard();
        apply(&mut storing, &KeyboardEdit::OwnLighting);
        assert_eq!(storing, small_keyboard());
    }

    #[test]
    fn shows_the_keys_and_those_chosen() {
        let empty = KeyboardView::default();
        assert!(!empty.card(true, false, &Chosen::new()).read);
        assert!(empty.keys(&Chosen::new()).is_empty());

        let view = view();
        let picked = chosen(&["a", "enter"]);
        let card = view.card(true, false, &picked);
        assert!(card.present && card.read && !card.ram && card.unplaced);
        assert_eq!((card.width, card.height), (5.0, 2.0));
        assert_eq!((card.brightness, card.max_brightness), (-1, 3));
        assert_eq!((card.chosen, card.mixed), (2, false));
        assert_eq!(card.colour, Color::from_rgb_u8(0x20, 0x20, 0x20));
        // Keys of several colours: the first one's, and the page says they differ.
        let card = view.card(true, true, &chosen(&["a", "z"]));
        assert!(card.mixed && card.ram);
        // A key that left the keyboard (another model read) does not count.
        assert_eq!(view.card(true, false, &chosen(&["nope"])).chosen, 0);

        let keys = view.keys(&picked);
        assert_eq!(keys.len(), 6);
        assert!(!keys[0].lit && !keys[0].chosen && keys[0].placed);
        assert!(keys[1].lit && keys[1].chosen);
        assert!(!keys[5].placed);
        assert_eq!((keys[3].x, keys[3].w), (3.0, 2.0));

        let groups = view.groups(&chosen(&["a", "z"]));
        let names: Vec<(&str, i32, bool)> = groups
            .iter()
            .map(|group| (group.group.as_str(), group.count, group.chosen))
            .collect();
        assert_eq!(names, [("function", 1, false), ("letters", 2, true)]);
        assert!(!card.all_chosen);
        let all: Chosen = view.group_keys("").into_iter().collect();
        assert!(view.card(true, false, &all).all_chosen);
    }

    #[test]
    fn finds_the_keys_under_a_click_or_a_drag() {
        let view = view();
        assert_eq!(view.key_at(1.5, 0.5).as_deref(), Some("a"));
        assert_eq!(view.key_at(4.9, 0.2).as_deref(), Some("enter"));
        assert_eq!(view.key_at(0.5, 1.5), None, "beside every key");
        assert_eq!(view.key_at(-1.0, 0.5), None);
        // Dragged from the bottom right to the top left: the same keys.
        assert_eq!(view.keys_in(2.5, 1.5, 1.5, 0.5), ["a", "z", "space"]);
        assert!(view.keys_in(0.2, 1.2, 0.8, 1.8).is_empty());
        assert_eq!(view.group_keys("letters"), ["a", "z"]);
        assert_eq!(view.group_keys("").len(), 6);
        assert!(view.group_keys("numpad").is_empty());
    }

    #[test]
    fn a_click_chooses_and_ctrl_adds_or_lets_go() {
        let mut picked = Chosen::new();
        let keys = |keys: &[&str]| keys.iter().map(|key| (*key).to_owned()).collect::<Vec<_>>();
        choose(&mut picked, keys(&["a"]), false);
        choose(&mut picked, keys(&["z"]), false);
        assert_eq!(picked, chosen(&["z"]), "a plain click chooses only its key");
        choose(&mut picked, keys(&["a"]), true);
        assert_eq!(picked, chosen(&["a", "z"]));
        choose(&mut picked, keys(&["a"]), true);
        assert_eq!(picked, chosen(&["z"]), "a second Ctrl+click lets the key go");
        // A group partly chosen is completed; wholly chosen, it leaves.
        choose(&mut picked, keys(&["a", "z"]), true);
        assert_eq!(picked, chosen(&["a", "z"]));
        choose(&mut picked, keys(&["a", "z"]), true);
        assert!(picked.is_empty());
        // Beside every key: a plain click chooses nothing, Ctrl keeps what is chosen.
        choose(&mut picked, keys(&["a"]), false);
        choose(&mut picked, Vec::new(), true);
        assert_eq!(picked, chosen(&["a"]));
        choose(&mut picked, Vec::new(), false);
        assert!(picked.is_empty());
    }

    #[test]
    fn shows_changes_ahead() {
        let mut view = view();
        let colour = KeyboardEdit::Colour {
            keys: vec!["a".to_owned(), "z".to_owned()],
            color: "00FF00".to_owned(),
        };
        assert!(view.show_ahead(&colour, false));
        let details = view.details().unwrap();
        assert_eq!(
            (details.keys[1].color.as_str(), details.keys[2].color.as_str()),
            ("00FF00", "00FF00")
        );
        assert_eq!(details.keys[0].color, "000000");
        assert!(details.pending && details.can_undo && !details.trial);
        // The same again: nothing changes.
        assert!(!view.show_ahead(&colour, false));

        let mut tried = self::view();
        assert!(tried.show_ahead(&KeyboardEdit::Brightness { level: 2 }, true));
        let details = tried.details().unwrap();
        assert_eq!(details.brightness, Some(2));
        assert!(details.trial && !details.pending && !details.can_undo);
        assert!(
            !tried.show_ahead(&KeyboardEdit::Brightness { level: 9 }, true),
            "refused by the service"
        );
        assert!(!tried.show_ahead(&KeyboardEdit::EndTrial, true));
        assert!(!KeyboardView::default().show_ahead(&colour, false));
    }
}
