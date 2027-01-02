//! The lightings of a keyboard the user kept, under names of their own, in
//! `%APPDATA%\\Rigsapp\\keyboard-looks.json`: the whole keyboard as it was, key by key. The service only
//! knows the lighting it shows.

use std::collections::{BTreeMap, BTreeSet};

use rigsapp_core::light_show::{Colour, Effect, Layer, Light, Motion, Reaction};
use rigsapp_ipc::KeyboardEdit;
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Image};

use crate::my_looks::MyLooks;
use crate::{Controller, KeptLook, LightEditor, with_controller};

pub const FILE: &str = "keyboard-looks.json";

/// What a keyboard shows while it is used: not how bright, nor what it does when nobody is there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeysLook {
    #[serde(default)]
    still: BTreeMap<String, Colour>,
    #[serde(default)]
    layers: Vec<Layer>,
    #[serde(default)]
    reaction: Option<Reaction>,
}

impl KeysLook {
    /// `None`: it plays a file of the user's, which is not kept here.
    pub fn of(light: &Light) -> Option<Self> {
        let plays = light
            .show
            .layers
            .iter()
            .any(|layer| layer.effect.motion == Motion::Clip);
        (!plays).then(|| Self {
            still: light.keys.clone(),
            layers: light.show.layers.clone(),
            reaction: light.show.reaction,
        })
    }

    /// What each of these keys does.
    fn on<'a>(&'a self, keys: &'a BTreeSet<String>) -> BTreeMap<&'a str, Result<&'a Effect, Colour>> {
        keys.iter()
            .map(|key| {
                let effect = self.layers.iter().find(|layer| layer.keys.contains(key));
                let still = self.still.get(key).copied().unwrap_or(Colour::BLACK);
                (key.as_str(), effect.map_or(Err(still), |layer| Ok(&layer.effect)))
            })
            .collect()
    }

    /// Whether a keyboard with these keys shows it now.
    pub fn is(&self, light: &Light, keys: &BTreeSet<String>) -> bool {
        Self::of(light).is_some_and(|now| now.reaction == self.reaction && now.on(keys) == self.on(keys))
    }

    /// The changes that show it on a keyboard with these keys, from `now`.
    pub fn edits(&self, now: &Light, keys: &BTreeSet<String>) -> Vec<KeyboardEdit> {
        let mut still: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut layers: Vec<(&Effect, Vec<String>)> = Vec::new();
        for (key, what) in self.on(keys) {
            match what {
                Err(colour) => still.entry(colour.to_string()).or_default().push(key.to_owned()),
                Ok(effect) => match layers.iter_mut().find(|(known, _)| *known == effect) {
                    Some((_, keys)) => keys.push(key.to_owned()),
                    None => layers.push((effect, vec![key.to_owned()])),
                },
            }
        }
        let mut edits: Vec<KeyboardEdit> = still
            .into_iter()
            .map(|(color, keys)| KeyboardEdit::Colour { keys, color })
            .collect();
        edits.extend(layers.into_iter().map(|(effect, keys)| KeyboardEdit::Effect {
            keys,
            effect: Some(effect.clone()),
        }));
        if now.show.reaction != self.reaction {
            edits.push(KeyboardEdit::Reaction {
                reaction: self.reaction,
            });
        }
        edits
    }

    fn moves(&self) -> bool {
        !self.layers.is_empty() || self.reaction.is_some()
    }

    /// The effect most of its keys do, or its still colours.
    fn picture(&self) -> Image {
        if let Some(layer) = self.layers.iter().max_by_key(|layer| layer.keys.len()) {
            return crate::effect_art::still(&layer.effect);
        }
        let mut colours: Vec<Colour> = Vec::new();
        for colour in self.still.values().filter(|colour| **colour != Colour::BLACK) {
            if !colours.contains(colour) && colours.len() < 6 {
                colours.push(*colour);
            }
        }
        crate::effect_art::colours(&colours)
    }
}

impl Controller {
    fn keyboard_keys(&self) -> BTreeSet<String> {
        let details = self.keyboard.details();
        details.map_or_else(BTreeSet::new, |details| {
            details.keys.iter().map(|key| key.key.clone()).collect()
        })
    }

    /// Those this keyboard can show, for the page.
    pub(crate) fn kept_looks(&self, light: &Light, effects: bool) -> Vec<KeptLook> {
        let keys = self.keyboard_keys();
        (0..)
            .zip(self.light.mine.list())
            .filter(|(_, one)| effects || !one.look.moves())
            .map(|(id, one)| KeptLook {
                id,
                name: one.name.as_str().into(),
                chosen: one.look.is(light, &keys),
            })
            .collect()
    }

    fn use_kept_look(&mut self, id: i32) {
        let (Some(now), Ok(at)) = (self.light_shown(), usize::try_from(id)) else {
            return;
        };
        let keys = self.keyboard_keys();
        let Some(one) = self.light.mine.list().get(at) else {
            return;
        };
        for edit in one.look.edits(&now, &keys) {
            self.change_light(edit);
        }
        self.show_keyboard();
    }

    fn change_kept_looks(&mut self, change: impl FnOnce(&mut MyLooks<KeysLook>)) {
        change(&mut self.light.mine);
        // Their places changed: so did their pictures.
        if let Some(window) = self.window.upgrade() {
            let editor = window.global::<LightEditor>();
            editor.set_kept_revision(editor.get_kept_revision().wrapping_add(1));
        }
        self.show_keyboard();
    }

    fn keep_look(&mut self, name: &str) {
        let Some(look) = self.light_shown().as_ref().and_then(KeysLook::of) else {
            return;
        };
        self.change_kept_looks(|mine| {
            mine.add(name, look);
        });
    }
}

pub fn connect(window: &crate::AppWindow) {
    let editor = window.global::<LightEditor>();
    editor.on_use_kept(|id| with_controller(|c| c.use_kept_look(id)));
    editor.on_keep(|name| with_controller(|c| c.keep_look(&name)));
    let place = |id: i32| usize::try_from(id).unwrap_or(usize::MAX);
    editor.on_rename_kept(move |id, name| {
        with_controller(|c| c.change_kept_looks(|mine| mine.rename(place(id), &name)));
    });
    editor.on_delete_kept(move |id| with_controller(|c| c.change_kept_looks(|mine| mine.delete(place(id)))));
    let weak = window.as_weak();
    editor.on_kept_picture(move |id, _| {
        let mut picture = Image::default();
        // Asked while the window is drawn: the controller is free.
        if weak.upgrade().is_some() {
            with_controller(|c| {
                if let Some(one) = c.light.mine.list().get(place(id)) {
                    picture = one.look.picture();
                }
            });
        }
        picture
    });
}

#[cfg(test)]
mod tests {
    use rigsapp_core::light_show::preset;

    use super::*;
    use crate::view::light::apply;

    #[test]
    fn a_look_kept_comes_back_key_by_key() {
        let keys: BTreeSet<String> = ["a", "b", "c", "d"].map(str::to_owned).into();
        let list = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect::<Vec<_>>();
        let red = Colour([255, 0, 0]);
        let mut light = Light::default();
        light.set_colour(&list(&["a", "b"]), red);
        light.show.set_effect(&list(&["c"]), preset("rainbow"));
        let kept = KeysLook::of(&light).unwrap();
        assert!(kept.is(&light, &keys));

        let mut now = Light::default();
        now.set_colour(&list(&["d"]), red);
        now.show.set_effect(&list(&["a", "b"]), preset("ice"));
        assert!(!kept.is(&now, &keys));
        for edit in kept.edits(&now.clone(), &keys) {
            apply(&mut now, &edit);
        }
        assert!(kept.is(&now, &keys), "{now:?}");

        // On a keyboard with fewer keys, those it has.
        let fewer: BTreeSet<String> = ["a".to_owned()].into();
        let asked = kept.edits(&Light::default(), &fewer);
        assert_eq!(
            asked,
            [KeyboardEdit::Colour {
                keys: list(&["a"]),
                color: red.to_string()
            }]
        );
    }
}
