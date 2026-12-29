//! Where Steam's games are on this PC: Steam's own folder (the user's registry), then the
//! library folders its `libraryfolders.vdf` names. Only read.

use std::fs;
use std::path::PathBuf;

/// The folder of a game, by the name of its folder in `steamapps\common`; `None`: not
/// installed through Steam.
pub fn game_folder(name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    let steam = crate::registry::read_user_string(r"Software\Valve\Steam", "SteamPath")?;
    #[cfg(not(windows))]
    let steam = String::new();
    let steam = PathBuf::from(steam);
    let list = fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")).unwrap_or_default();
    // Steam's own folder is a library too, named in the file or not.
    std::iter::once(steam)
        .chain(library_folders(&list))
        .map(|library| library.join("steamapps").join("common").join(name))
        .find(|folder| folder.is_dir())
}

/// The `"path"` lines of `libraryfolders.vdf`: `"path"    "D:\\SteamLibrary"`.
fn library_folders(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|line| {
            let value = line.trim().strip_prefix("\"path\"")?.trim();
            let value = value.strip_prefix('"')?.strip_suffix('"')?;
            Some(PathBuf::from(value.replace(r"\\", r"\")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_library_folders() {
        let text = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t\t\"label\"\t\t\"\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\Jeux\"\n\t}\n}\n";
        assert_eq!(
            library_folders(text),
            [
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\Jeux")
            ]
        );
        assert!(library_folders("").is_empty());
    }
}
