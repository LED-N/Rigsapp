//! The words around the drawing of a keyboard: which keys have some, and where they go.

use crate::{Callout, KeyCap, KeyName, KeyShortcut, KeyboardEditor};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

/// Beside each other, over the drawing or under it.
const ACROSS: usize = 4;

/// The keys that do something else, each with its words over the drawing when it is in its upper
/// part, under it otherwise; those there is no room for are left out. `width`: of the drawing.
fn place(names: &[KeyName], keys: &[KeyCap], shortcuts: &[KeyShortcut], width: f32, height: f32) -> Vec<Callout> {
    let mut all: Vec<Callout> = (0..)
        .zip(shortcuts)
        .filter_map(|(at, shortcut)| {
            let name = names.iter().find(|name| {
                usize::try_from(name.key)
                    .ok()
                    .and_then(|key| keys.get(key))
                    .is_some_and(|key| key.key == shortcut.key)
            })?;
            let above = name.y + name.h / 2.0 < height * 0.3;
            Some(Callout {
                at,
                above,
                x: name.x + name.w / 2.0,
                y: if above { name.y } else { name.y + name.h },
                words: 0.0,
                step: 0,
            })
        })
        .collect();
    all.sort_by(|one, other| one.x.total_cmp(&other.x));
    let cell = width / ACROSS as f32;
    [true, false]
        .into_iter()
        .flat_map(|above| {
            let mut line: Vec<Callout> = all
                .iter()
                .filter(|one| one.above == above)
                .take(ACROSS)
                .cloned()
                .collect();
            let mut free = 0.0;
            for one in &mut line {
                one.words = f32::max(free, one.x - 4.0);
                free = one.words + cell;
            }
            let mut end = width;
            for one in line.iter_mut().rev() {
                one.words = f32::min(one.words, end - cell);
                end = one.words;
            }
            // Lines that go the same way turn one under the other.
            for (step, one) in (0..).zip(&mut line) {
                one.step = step;
            }
            line
        })
        .collect()
}

pub fn connect(window: &crate::AppWindow) {
    window
        .global::<KeyboardEditor>()
        .on_callouts(|names, keys, shortcuts, width, height| {
            let rows = |keys: &ModelRc<KeyCap>| keys.iter().collect::<Vec<_>>();
            ModelRc::new(VecModel::from(place(
                &names.iter().collect::<Vec<_>>(),
                &rows(&keys),
                &shortcuts.iter().collect::<Vec<_>>(),
                width,
                height,
            )))
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyboard(keys: &[(&str, f32, f32)]) -> (Vec<KeyName>, Vec<KeyCap>, Vec<KeyShortcut>) {
        let names = (0..).zip(keys).map(|(key, &(_, x, y))| KeyName {
            key,
            x,
            y,
            w: 20.0,
            h: 18.0,
        });
        let caps = keys.iter().map(|&(key, ..)| KeyCap {
            key: key.into(),
            ..KeyCap::default()
        });
        let shortcuts = keys.iter().map(|&(key, ..)| KeyShortcut {
            key: key.into(),
            ..KeyShortcut::default()
        });
        (names.collect(), caps.collect(), shortcuts.collect())
    }

    #[test]
    fn words_never_cover_each_other_nor_leave_the_drawing() {
        let (names, keys, shortcuts) = keyboard(&[
            ("f9", 300.0, 5.0),
            ("f10", 320.0, 5.0),
            ("f12", 360.0, 5.0),
            ("r", 90.0, 60.0),
        ]);
        let placed = place(&names, &keys, &shortcuts, 400.0, 150.0);
        assert_eq!(placed.len(), 4);
        let above: Vec<f32> = placed.iter().filter(|one| one.above).map(|one| one.words).collect();
        assert_eq!(above, [100.0, 200.0, 300.0]);
        let under = placed.iter().find(|one| !one.above).unwrap();
        assert_eq!((under.at, under.words, under.y), (3, 96.0, 78.0));
    }

    #[test]
    fn no_more_words_than_there_is_room_for() {
        let keys: Vec<(String, f32, f32)> = (0..9).map(|n| (format!("k{n}"), n as f32 * 30.0, 90.0)).collect();
        let keys: Vec<(&str, f32, f32)> = keys.iter().map(|(key, x, y)| (key.as_str(), *x, *y)).collect();
        let (names, keys, shortcuts) = keyboard(&keys);
        assert_eq!(place(&names, &keys, &shortcuts, 400.0, 150.0).len(), ACROSS);
    }
}
