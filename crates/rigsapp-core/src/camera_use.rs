//! Which programs film with a webcam now, to name the one that keeps it: what Windows shows in
//! Settings > Privacy > Camera, from the current user's registry, only read. Not documented by
//! Microsoft: nothing may depend on it but a message.

#[cfg(windows)]
const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam";

/// Their names ("Discord", "WindowsCamera"), Rigsapp's own programs left out.
#[cfg(windows)]
pub fn programs() -> Vec<String> {
    use crate::registry::{read_user_qword, user_subkeys};

    let films = |key: &str| {
        read_user_qword(key, "LastUsedTimeStart").is_some_and(|start| start != 0)
            && read_user_qword(key, "LastUsedTimeStop") == Some(0)
    };
    // A program that crashed while filming seems to film for ever.
    let running = crate::process_list::running_processes().unwrap_or_default();
    let desktop = format!(r"{KEY}\NonPackaged");
    let mut names: Vec<String> = user_subkeys(&desktop)
        .into_iter()
        .filter(|name| films(&format!(r"{desktop}\{name}")))
        .filter_map(|name| desktop_program(&name))
        .filter(|name| {
            let file = format!("{name}.exe");
            running.iter().any(|process| process.name.eq_ignore_ascii_case(&file))
        })
        .chain(
            user_subkeys(KEY)
                .into_iter()
                .filter(|name| films(&format!(r"{KEY}\{name}")))
                .map(|name| store_program(&name)),
        )
        .collect();
    names.sort();
    names.dedup();
    names
}

#[cfg(not(windows))]
pub fn programs() -> Vec<String> {
    Vec::new()
}

/// A desktop program is known by its path, with `#` for `\`.
#[cfg_attr(not(windows), allow(dead_code))]
fn desktop_program(key: &str) -> Option<String> {
    let file = key.rsplit(['#', '\\']).next()?;
    let name = match file.len().checked_sub(4) {
        Some(end) if file.is_char_boundary(end) && file[end..].eq_ignore_ascii_case(".exe") => &file[..end],
        _ => file,
    };
    let ours = name.to_ascii_lowercase().starts_with("rigsapp");
    (!name.is_empty() && !ours).then(|| name.to_owned())
}

/// A program of the Store, by its family: `Microsoft.WindowsCamera_8wekyb3d8bbwe`.
#[cfg_attr(not(windows), allow(dead_code))]
fn store_program(key: &str) -> String {
    let family = key.split('_').next().unwrap_or(key);
    family.rsplit('.').next().unwrap_or(family).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_named_shortly() {
        assert_eq!(
            desktop_program("C:#Program Files#obs-studio#bin#64bit#obs64.exe").as_deref(),
            Some("obs64")
        );
        assert_eq!(desktop_program("C:#Jeux#Été.EXE").as_deref(), Some("Été"));
        assert_eq!(desktop_program("C:#Apps#Rigsapp#Rigsapp.exe"), None);
        assert_eq!(desktop_program("C:#Apps#Rigsapp#rigsapp-setup.exe"), None);
        assert_eq!(store_program("Microsoft.WindowsCamera_8wekyb3d8bbwe"), "WindowsCamera");
    }
}
