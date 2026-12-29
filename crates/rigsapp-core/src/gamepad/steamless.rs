//! Read-only import of SteamlessController's HKCU preferences. This is a draft,
//! never a request to start a mapper or to change either program's startup.
//! Adapted from TrayApp::LoadSettings, GameProfiles and SteamWatcher. See
//! rigsapp-controllers/NOTICES.txt for the upstream revision and MIT license.
use super::{Binding, MAX_GAMES, Output, Profile, Settings, Stick, Trackpad, Trigger, selector, valid_title};

const REG_KEY: &str = r"Software\SteamlessController";

#[cfg(windows)]
pub fn steam_game_running() -> bool {
    use crate::registry::read_user_dword;
    let app = read_user_dword(r"Software\Valve\Steam", "RunningAppID").unwrap_or(0);
    running(app, |id| {
        read_user_dword(&format!(r"Software\Valve\Steam\Apps\{id}"), "Running")
    })
}

#[cfg(any(test, windows))]
fn running(app: u32, flag: impl FnOnce(u32) -> Option<u32>) -> bool {
    app != 0 && (app & 0x8000_0000 != 0 || flag(app) == Some(1))
}

/// Preview only. When the source format is unsupported, leave the editor intact.
pub fn preview() -> Result<Settings, &'static str> {
    #[cfg(windows)]
    {
        read(crate::registry::read_user_dword, crate::registry::read_user_string)
    }
    #[cfg(not(windows))]
    {
        Err("SteamlessController profiles require Windows")
    }
}

#[cfg(any(test, windows))]
fn read(
    dw: impl Fn(&str, &str) -> Option<u32>,
    string: impl Fn(&str, &str) -> Option<String>,
) -> Result<Settings, &'static str> {
    if ![
        "PadsMigrated",
        "ControllerPlatform",
        "AutoSteamMode",
        "BackBtnL4",
        "BackButtons",
        "TrackpadMouse",
        "Rumble",
    ]
    .iter()
    .any(|name| dw(REG_KEY, name).is_some())
    {
        return Err("SteamlessController preferences not found");
    }
    let mut settings = Settings {
        family: super::Family::Steam,
        profile: profile(true, |name| dw(REG_KEY, name))?,
        games_only: dw(REG_KEY, "AutoSteamMode") == Some(3),
        ..Settings::default()
    };
    for index in 0..=MAX_GAMES {
        let reg = format!(r"{REG_KEY}\GameProfiles\{index}");
        let Some(id) = string(&reg, "Id") else { break };
        if index == MAX_GAMES {
            return Err("too many games");
        }
        let key = selector(&id).ok_or("unsupported profile identity")?;
        let title = string(&reg, "Name")
            .filter(|s| valid_title(s))
            .unwrap_or_else(|| format!("#{}", index + 1));
        let profile = profile(false, |name| dw(&reg, name))?;
        if settings.games.insert(key.clone(), profile).is_some() {
            return Err("duplicate profile");
        }
        settings.titles.insert(key, title);
    }
    settings.validate()?;
    Ok(settings)
}

#[cfg(any(test, windows))]
fn profile(default: bool, value: impl Fn(&str) -> Option<u32>) -> Result<Profile, &'static str> {
    let number = |key: &str, fallback: u32| value(key).unwrap_or(fallback);
    let bind = |key: &str, def: u32| Binding(number(key, def));
    let output = if number(if default { "ControllerPlatform" } else { "Platform" }, 0) == 1 {
        Output::DualShock
    } else {
        Output::Xbox
    };
    let mut p = Profile {
        output,
        rumble: number("Rumble", 100).min(100) as u8,
        follow_default: !default && number("UseDefaultMappings", 0) == 1,
        back: ["L4", "L5", "R4", "R5", "QAM"]
            .map(|name| bind(&format!("{}{name}", if default { "BackBtn" } else { "" }), 14)),
        ..Profile::default()
    };
    if default && number("BackButtons", 0) != 0 {
        for i in [0, 2] {
            if p.back[i] == Binding::OFF {
                p.back[i] = Binding(12)
            }
        }
    }
    for (i, prefix) in ["Left", "Right"].into_iter().enumerate() {
        let pad = |field: &str| format!("{prefix}Pad{field}");
        let speed = number(&pad("ScrollSpeed"), 100);
        let mode = number(&pad("Mode"), 0);
        // Touch data cannot be routed to an XInput target.
        let mode = if mode > 5 || (mode == 3 && output == Output::Xbox) {
            0
        } else {
            mode as u8
        };
        p.pads[i] = Trackpad {
            mode,
            speed: if speed == 0 { 100 } else { speed.clamp(10, 400) as u16 },
            invert: number(&pad("ScrollDir"), 0) == 1,
            four_way: number(&pad("Diagonals"), 0) == 1,
            click: bind(&pad("Click"), 14),
            touch: bind(&pad("Touch"), 14),
            directions: [("Up", 8), ("Down", 9), ("Left", 10), ("Right", 11)].map(|(name, d)| bind(&pad(name), d)),
        };
        let trigger = |field: &str| format!("{prefix}Trigger{field}");
        let press = number(&trigger("Press"), 95).clamp(20, 100) as u8;
        p.triggers[i] = Trigger {
            dual: number(&trigger("Mode"), 0) == 1,
            press,
            release: number(&trigger("Release"), 80).clamp(5, u32::from(press) - 3) as u8,
            haptic: number(&trigger("Haptic"), 2).min(2) as u8,
            full: bind(&trigger("Full"), 14),
        };
        let inner = number(&format!("{prefix}StickInner"), 8).min(95);
        p.sticks[i] = Stick {
            mode: number(&format!("{prefix}StickMode"), 0).min(2) as u8,
            inner: inner as u8,
            outer: number(&format!("{prefix}StickOuter"), 100).clamp(inner + 5, 100) as u8,
        };
    }
    if default && number("PadsMigrated", 0) == 0 {
        p.pads = [Trackpad {
            mode: if output == Output::DualShock { 3 } else { 0 },
            ..Trackpad::default()
        }; 2];
        if number("TrackpadMouse", 0) != 0 {
            let pad = &mut p.pads[usize::from(number("UseLeftTrackpad", 0) == 0)];
            pad.mode = 1;
            pad.click = Binding(12);
        }
    }
    p.validate()?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_confirmed_running_game_or_shortcut_suppresses_bindings() {
        assert!(!running(0, |_| Some(1)));
        assert!(!running(10, |_| None));
        assert!(running(10, |_| Some(1)));
        assert!(running(0x8000_0001, |_| None));
    }

    #[test]
    fn imports_draft_and_preserves_a_game_following_the_defaults() {
        let mut s = read(
            |key, name| match (key == REG_KEY, name) {
                (true, "AutoSteamMode") => Some(3),
                (true, "PadsMigrated" | "ControllerPlatform") => Some(1),
                (true, "BackBtnR5") => Some(Binding::key(65, 3).0),
                (true, "RightPadMode") => Some(4),
                (true, "RightPadUp") => Some(11),
                (false, "UseDefaultMappings") => Some(1),
                (false, "LeftStickInner") => Some(25),
                _ => None,
            },
            |reg, name| match (reg.ends_with('0'), name) {
                (true, "Id") => Some("steam://rungameid/100".into()),
                (true, "Name") => Some("Title".into()),
                _ => None,
            },
        )
        .unwrap();
        assert!(!s.enabled);
        assert!(s.games_only);
        assert_eq!(s.priority, super::super::Priority::Steam);
        assert_eq!(s.profile.pads[1].directions[0], Binding(11));
        assert_eq!(s.title("steam#100"), "Title");
        s.enabled = true;
        s.profile.rumble = 11;
        let context = super::super::Context {
            session_active: true,
            scan_ok: true,
            foreground: "steam#100",
            ..Default::default()
        };
        let (_, live) = s.select(&context).unwrap();
        assert_eq!(live.sticks[0].inner, 25);
        assert_eq!(live.back[3], Binding::key(65, 3));
        assert_eq!(live.rumble, 11);
        assert_eq!(live.output, Output::DualShock);
    }

    #[test]
    fn legacy_defaults_are_migrated_without_mutation_and_unknown_actions_are_rejected() {
        let p = profile(true, |k| matches!(k, "BackButtons" | "TrackpadMouse").then_some(1)).unwrap();
        assert_eq!(p.pads[1].click, Binding(12));
        assert_eq!(p.back[0], Binding(12));
        assert!(profile(true, |k| (k == "BackBtnR5").then_some(u32::MAX)).is_err());
        assert!(read(|_, _| None, |_, _| None).is_err());
    }
}
