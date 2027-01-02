//! The lights the user made from a ready-made one, under names of their own. Kept by the window,
//! in `%APPDATA%\Rigsapp\looks.json`: the service only knows the light it shows.

use std::path::PathBuf;

use rigsapp_core::light_show::Painted;
use rigsapp_core::light_sync::Look;
use rigsapp_core::{log, storage};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

const FILE: &str = "looks.json";
const MAX_FILE: u64 = 256 * 1024;
pub const MOST: usize = 60;
pub const LONGEST_NAME: usize = 40;

/// A light and its name: of every device (`Look`), or of a keyboard (`keyboard_looks`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Named<L> {
    pub name: String,
    pub look: L,
}

pub type MyLook = Named<Look>;

impl MyLook {
    pub fn scene(&self) -> Option<Painted> {
        self.look.scene
    }

    /// Whether `look` is this one, however bright.
    pub fn is(&self, look: &Look) -> bool {
        look.scene.is_some() && look.scene == self.look.scene && look.period_ms == self.look.period_ms
    }

    /// As bright as it is now: that depends on the room, not on the light.
    pub fn over(&self, now: &Look) -> Look {
        Look {
            brightness: now.brightness,
            ..self.look
        }
    }
}

pub struct MyLooks<L = Look> {
    list: Vec<Named<L>>,
    /// `None`: nothing is written (the demo).
    file: Option<PathBuf>,
}

impl<L> Default for MyLooks<L> {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            file: None,
        }
    }
}

impl MyLooks {
    pub fn load(demo: bool) -> Self {
        Self::load_from(FILE, demo)
    }
}

impl<L: Serialize + DeserializeOwned> MyLooks<L> {
    pub fn load_from(name: &str, demo: bool) -> Self {
        let file = (!demo).then(|| storage::folder().ok()).flatten();
        let file = file.map(|folder| folder.join(name));
        let list = file.as_ref().map(|file| storage::load_mended(file, MAX_FILE));
        Self {
            list: list.unwrap_or_default(),
            file,
        }
    }

    pub fn list(&self) -> &[Named<L>] {
        &self.list
    }

    /// Where it is kept; `None`: there are too many, or no name.
    pub fn add(&mut self, name: &str, look: L) -> Option<usize> {
        if self.list.len() >= MOST {
            return None;
        }
        let name = self.free(name, None)?;
        self.list.push(Named { name, look });
        self.save();
        Some(self.list.len() - 1)
    }

    pub fn replace(&mut self, index: usize, look: L) {
        if let Some(mine) = self.list.get_mut(index) {
            mine.look = look;
            self.save();
        }
    }

    pub fn rename(&mut self, index: usize, name: &str) {
        let name = self.free(name, Some(index));
        if let (Some(mine), Some(name)) = (self.list.get_mut(index), name) {
            mine.name = name;
            self.save();
        }
    }

    pub fn delete(&mut self, index: usize) {
        if index < self.list.len() {
            self.list.remove(index);
            self.save();
        }
    }

    /// The name asked for, with a number when another has it.
    fn free(&self, name: &str, but: Option<usize>) -> Option<String> {
        let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let name: String = name
            .chars()
            .filter(|one| !one.is_control())
            .take(LONGEST_NAME)
            .collect();
        let taken = |name: &str| {
            let mut others = self.list.iter().enumerate();
            others.any(|(at, one)| Some(at) != but && one.name.to_lowercase() == name.to_lowercase())
        };
        if name.is_empty() {
            return None;
        }
        if !taken(&name) {
            return Some(name);
        }
        (2..=MOST + 1)
            .map(|number| format!("{name} {number}"))
            .find(|name| !taken(name))
    }

    fn save(&self) {
        if let Some(file) = &self.file
            && let Err(error) = storage::save(file, &self.list)
        {
            log::line(format_args!("Lights: {} not written ({error}).", file.display()));
        }
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_core::light_show::SCENES;

    use super::*;

    #[test]
    fn a_look_is_kept_under_a_name_of_its_own() {
        let folder = std::env::temp_dir().join(format!("rigsapp-looks-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(FILE);
        let mut mine = MyLooks {
            file: Some(file.clone()),
            ..MyLooks::default()
        };
        let (red, rain) = (Look::of_scene(&SCENES[0], 80), Look::of_scene(&SCENES[2], 80));
        assert_eq!(mine.add("  Film \n du soir ", red), Some(0));
        assert_eq!(mine.add("film du soir", rain), Some(1));
        assert_eq!(mine.add("   ", rain), None);
        mine.rename(0, "Film du soir");
        mine.rename(1, "FILM DU SOIR");
        let names = |mine: &MyLooks| mine.list().iter().map(|one| one.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&mine), ["Film du soir", "FILM DU SOIR 2"]);

        let dark = Look { brightness: 20, ..red };
        assert!(mine.list()[0].is(&dark) && !mine.list()[0].is(&rain));
        assert_eq!(mine.list()[0].over(&Look { brightness: 20, ..rain }), dark);

        mine.replace(1, red);
        mine.delete(0);
        mine.delete(7);
        let read: Vec<MyLook> = storage::load_mended(&file, MAX_FILE);
        assert_eq!(read, mine.list());
        assert_eq!((read.len(), read[0].name.as_str()), (1, "FILM DU SOIR 2"));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
