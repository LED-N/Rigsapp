//! Gamepad preferences shared by the UI, the service and its isolated worker.
//! The default is inert. Profiles never include executable paths, commands or scripts.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod generic;
pub mod steamless;

pub const MAX_GAMES: usize = 24;
pub const BUTTONS: [u8; 15] = [0, 1, 2, 3, 4, 5, 8, 9, 10, 11, 15, 16, 17, 18, 20];
pub const NONE: u32 = 14;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Priority {
    /// Release every physical and virtual pad while Steam is open.
    #[default]
    Steam,
    /// Do not yield on process launch. An existing exclusive owner still wins.
    Rigsapp,
    /// Keep desktop bindings until Steam starts a game.
    SteamGame,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Family {
    Steam,
    Sony,
    Windows,
    #[default]
    All,
    Generic,
    Classic,
}

impl Family {
    pub fn includes(self, kind: Self) -> bool {
        (self == Self::All && !matches!(kind, Self::Generic | Self::Classic)) || self == kind
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Output {
    #[default]
    Xbox,
    DualShock,
    /// Map directly to normal Windows keyboard and mouse events, without ViGEm.
    Desktop,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub priority: Priority,
    pub family: Family,
    #[serde(skip_serializing_if = "generic::Layout::is_default")]
    pub generic: generic::Layout,
    /// Skip the desktop and work only while a configured game is in front.
    pub games_only: bool,
    pub profile: Profile,
    pub games: BTreeMap<String, Profile>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub titles: BTreeMap<String, String>,
}

/// Stable action numbers match SteamlessController. Low word is the action / VK,
/// next byte is the kind (0 action, 1 keyboard, 2 extra mouse), top is modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Binding(pub u32);

impl Binding {
    pub const OFF: Self = Self(NONE);

    pub fn valid(self) -> bool {
        let code = self.0 & 0xffff;
        let mods = self.0 >> 24;
        match (self.0 >> 16) & 0xff {
            0 => code <= 21 && mods == 0,
            1 => (8..=254).contains(&code) && mods <= 15,
            2 => code < 3 && mods == 0,
            _ => false,
        }
    }

    /// Displayed aliases for virtual-pad actions in keyboard/mouse mode.
    /// Existing explicit keyboard and mouse assignments stay unchanged.
    pub const fn desktop(self) -> Self {
        match self.0 {
            0 => Self::key(13, 0), // Enter
            1 | 15 => Self::key(27, 0),
            2 => Self::key(b'E', 0),
            3 => Self::key(b'R', 0),
            4 => Self::key(33, 0),
            5 => Self::key(34, 0),
            6 => Self(13), // secondary mouse
            7 | 21 => Self(12),
            8 => Self::key(38, 0),
            9 => Self::key(40, 0),
            10 => Self::key(37, 0),
            11 => Self::key(39, 0),
            16 => Self::key(9, 0),
            17 => Self::key(b'C', 0),
            18 => Self::key(32, 0),
            20 => Self(19), // touch keyboard
            _ => self,
        }
    }

    pub const fn key(vk: u8, mods: u8) -> Self {
        Self((mods as u32) << 24 | 1 << 16 | vk as u32)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub output: Output,
    /// Keep this game’s own stick curves while following the default controls.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub follow_default: bool,
    pub rumble: u8,
    #[serde(skip_serializing_if = "Desktop::is_default")]
    pub desktop: Desktop,
    #[serde(skip_serializing_if = "Sony::is_default")]
    pub sony: Sony,
    /// Actions for A B X Y LB RB Up Down Left Right Menu View LS RS Guide.
    pub buttons: [Binding; 15],
    /// L4 L5 R4 R5 QAM.
    pub back: [Binding; 5],
    pub pads: [Trackpad; 2],
    pub triggers: [Trigger; 2],
    pub sticks: [Stick; 2],
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            output: Output::Xbox,
            follow_default: false,
            rumble: 100,
            desktop: Desktop::default(),
            sony: Sony::default(),
            buttons: BUTTONS.map(|v| Binding(v.into())),
            back: [Binding::OFF; 5],
            pads: [
                Trackpad {
                    mode: 2,
                    ..Trackpad::default()
                },
                Trackpad {
                    mode: 1,
                    click: Binding(12),
                    ..Trackpad::default()
                },
            ],
            triggers: [Trigger::default(); 2],
            sticks: [Stick::default(); 2],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sony {
    /// 0 native when DS4 is selected, 1 pointer, 2 wheel, 3 disabled.
    pub touch: u8,
    pub speed: u16,
    pub click: Binding,
    pub mic: Binding,
    pub motion: bool,
    #[serde(default)]
    pub vibration: bool,
}

impl Default for Sony {
    fn default() -> Self {
        Self {
            touch: 0,
            speed: 100,
            click: Binding(21),
            mic: Binding::OFF,
            motion: true,
            vibration: false,
        }
    }
}

impl Sony {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Desktop {
    /// 0 ignored, 1 four keyboard directions, 2 pointer.
    pub modes: [u8; 2],
    pub speed: u16,
    /// Up/down/left/right per stick and then LT/RT.
    pub actions: [Binding; 10],
}

impl Desktop {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            modes: [1, 2],
            speed: 100,
            actions: [
                Binding(8),
                Binding(9),
                Binding(10),
                Binding(11),
                Binding::key(b'W', 0),
                Binding::key(b'S', 0),
                Binding::key(b'A', 0),
                Binding::key(b'D', 0),
                Binding(13),
                Binding(12),
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Trackpad {
    /// Off, pointer, scroll, DS4 touch, directions, single button.
    pub mode: u8,
    pub invert: bool,
    pub speed: u16,
    pub four_way: bool,
    pub click: Binding,
    pub touch: Binding,
    pub directions: [Binding; 4],
}

impl Default for Trackpad {
    fn default() -> Self {
        Self {
            mode: 0,
            invert: false,
            speed: 100,
            four_way: false,
            click: Binding::OFF,
            touch: Binding::OFF,
            directions: [8, 9, 10, 11].map(Binding),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Trigger {
    pub dual: bool,
    pub press: u8,
    pub release: u8,
    /// Off, on press, on press and release.
    pub haptic: u8,
    pub full: Binding,
}

impl Default for Trigger {
    fn default() -> Self {
        Self {
            dual: false,
            press: 95,
            release: 80,
            haptic: 2,
            full: Binding::OFF,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Stick {
    /// Default (8% circular), circular, square.
    pub mode: u8,
    pub inner: u8,
    pub outer: u8,
}

impl Default for Stick {
    fn default() -> Self {
        Self {
            mode: 0,
            inner: 8,
            outer: 100,
        }
    }
}

impl Profile {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.sony.touch > 3
            || !(10..=300).contains(&self.sony.speed)
            || !self.sony.click.valid()
            || !self.sony.mic.valid()
        {
            return Err("invalid Sony touchpad or buttons");
        }
        if self.desktop.modes.iter().any(|mode| *mode > 2)
            || !(10..=300).contains(&self.desktop.speed)
            || self.desktop.actions.iter().any(|b| !b.valid())
        {
            return Err("invalid keyboard or mouse settings");
        }
        if self.rumble > 100 {
            return Err("rumble must be in 0..100");
        }
        if self.buttons.iter().any(|b| !b.valid()) {
            return Err("invalid main button");
        }
        if self.back.iter().any(|b| !b.valid()) {
            return Err("invalid paddle binding");
        }
        for p in &self.pads {
            if p.mode > 5
                || !(10..=400).contains(&p.speed)
                || !p.click.valid()
                || !p.touch.valid()
                || p.directions.iter().any(|b| !b.valid())
            {
                return Err("invalid trackpad settings");
            }
            if p.mode == 3 && self.output != Output::DualShock {
                return Err("DS4 touch requires DualShock output");
            }
        }
        for t in &self.triggers {
            if !(20..=100).contains(&t.press)
                || t.release < 5
                || t.release > t.press - 3
                || t.haptic > 2
                || !t.full.valid()
            {
                return Err("invalid trigger settings");
            }
        }
        for s in &self.sticks {
            if s.mode > 2 || s.inner > 95 || s.outer > 100 || s.outer < s.inner + 5 {
                return Err("invalid stick deadzone");
            }
        }
        Ok(())
    }
}

/// Picker data never carries an absolute path, arguments or a window title.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameChoice {
    pub key: String,
    pub title: String,
    pub source: u8,
}

pub fn game_token(kind: &str, value: &str) -> String {
    let normal = value.trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
    format!("{kind}#{}", &crate::trusted::digest(normal.as_bytes())[..32])
}

pub fn selector(id: &str) -> Option<String> {
    use std::path::Path;
    let key = if let Some(id) = id.strip_prefix("steam://rungameid/") {
        format!("steam#{id}")
    } else if let Some(dir) = id.strip_prefix("dir:") {
        if dir.len() < 4 || !Path::new(dir).is_absolute() {
            return None;
        }
        game_token("dir", dir)
    } else if let Some(package) = id.strip_prefix("aumid:").filter(|p| !p.is_empty()) {
        game_token("package", package)
    } else {
        let file = Path::new(id);
        if !file.is_absolute()
            || !file.extension()?.eq_ignore_ascii_case("exe")
            || file.file_name()?.to_str()?.to_ascii_lowercase().starts_with("rigsapp")
        {
            return None;
        }
        game_token("file", id)
    };
    scoped_game(&key).then_some(key)
}

pub fn scoped_game(key: &str) -> bool {
    match key.split_once('#') {
        Some(("steam", app)) => app.parse::<u32>().is_ok_and(|id| id > 0 && id.to_string() == app),
        Some(("file" | "dir" | "package", token)) => {
            token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        }
        _ => false,
    }
}

pub fn valid_title(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 144
        && !name.contains(['/', '\\'])
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

pub fn game_key(name: &str) -> Option<String> {
    let name = name.trim().to_lowercase();
    (name.len() > 4
        && name.len() <= 128
        && name.ends_with(".exe")
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control))
    .then_some(name)
}

impl Settings {
    pub fn validate(&self) -> Result<(), &'static str> {
        self.profile.validate()?;
        self.generic.validate()?;
        if self.profile.follow_default {
            return Err("the default profile cannot follow itself");
        }
        if self.games.len() > MAX_GAMES {
            return Err("too many game profiles");
        }
        if self
            .titles
            .iter()
            .any(|(key, title)| !self.games.contains_key(key) || !valid_title(title))
        {
            return Err("invalid or unbound title");
        }
        for (name, p) in &self.games {
            if game_key(name).as_deref() != Some(name.as_str()) && !scoped_game(name) {
                return Err("invalid game executable name");
            }
            p.validate()?;
        }
        Ok(())
    }

    pub fn title<'a>(&'a self, key: &'a str) -> &'a str {
        self.titles.get(key).map_or(key, String::as_str)
    }

    /// Check ownership before resolving a game, opening devices or loading a library.
    pub fn availability(&self, context: &Context<'_>) -> Result<(), State> {
        if !self.enabled {
            return Err(State::Off);
        }
        if !context.session_active {
            return Err(State::Locked);
        }
        if !context.scan_ok {
            return Err(State::Unknown);
        }
        if context.steam
            && (self.priority == Priority::Steam || (self.priority == Priority::SteamGame && context.steam_game))
        {
            return Err(State::Steam);
        }
        if context.other_mapper {
            return Err(State::Conflict);
        }
        Ok(())
    }

    pub fn select<'a>(&'a self, context: &Context<'_>) -> Result<(&'a str, Profile), State> {
        self.availability(context)?;
        if let Some((name, profile)) = self.games.get_key_value(context.foreground) {
            let effective = if profile.follow_default {
                Profile {
                    sticks: profile.sticks,
                    ..self.profile.clone()
                }
            } else {
                profile.clone()
            };
            return Ok((name, effective));
        }
        if self.games_only {
            return Err(State::WaitingGame);
        }
        Ok(("", self.profile.clone()))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Context<'a> {
    pub session_active: bool,
    pub scan_ok: bool,
    pub steam: bool,
    pub steam_game: bool,
    pub other_mapper: bool,
    pub foreground: &'a str,
}

impl<'a> Context<'a> {
    pub fn from_processes(processes: &'a [crate::process_list::Process], foreground_pid: u32, family: Family) -> Self {
        let has = |name: &str| processes.iter().any(|p| p.name.eq_ignore_ascii_case(name));
        let other_mapper = ((family.includes(Family::Steam) || family == Family::Classic)
            && has("SteamlessController.exe"))
            || (family.includes(Family::Sony) && (has("DS4Windows.exe") || has("DSX.exe")))
            || has("reWASD.exe")
            || has("InputMapper.exe");
        Self {
            session_active: true,
            scan_ok: !processes.is_empty(),
            steam: has("Steam.exe"),
            steam_game: false,
            other_mapper,
            foreground: processes
                .iter()
                .find(|p| p.id == foreground_pid)
                .map_or("", |p| p.name.as_str()),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    #[default]
    Off,
    Starting,
    Steam,
    Conflict,
    Locked,
    WaitingGame,
    WaitingDevice,
    Learning,
    NoDriver,
    Blocked,
    Shared,
    Active,
    Unknown,
    WorkerError,
    InvalidSettings,
}

/// Bounded to fit the 4 KiB worker envelope even with a long game title.
/// Only transient samples, never a serial number, PnP path or persistent key.
pub const MAX_METERS: usize = 16;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meter {
    pub family: Family,
    pub battery: Option<u8>,
    pub levels: [i16; 6],
    pub buttons: u16,
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub meters: Vec<Meter>,
    /// Set by the service, not by the input worker. Ties a draft to the
    /// configuration it was made from, independently of live button reports.
    pub revision: u64,
    pub feedback_unavailable: bool,
    pub state: State,
    pub steam: bool,
    pub other_mapper: bool,
    pub game: String,
    pub count: u16,
    pub battery: Option<u8>,
    /// Raw linear percentages, X/Y left and right then both triggers.
    pub levels: [i16; 6],
    pub buttons: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generic: Option<Box<generic::Reading>>,
}

impl Status {
    /// Keep the first complete controller as the summary for CLI clients.
    pub fn push_meter(&mut self, meter: Meter) {
        if self.meters.is_empty() {
            self.levels = meter.levels;
            self.buttons = meter.buttons;
            self.battery = meter.battery;
        }
        if self.meters.len() < MAX_METERS {
            self.meters.push(meter);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simultaneous_inputs_have_isolated_meters_with_a_bounded_envelope() {
        let mut status = Status {
            game: "\"".repeat(144),
            state: State::Active,
            ..Status::default()
        };
        let meter = Meter {
            family: Family::Windows,
            battery: Some(100),
            levels: [-100; 6],
            buttons: 65535,
        };
        status.push_meter(meter);
        for _ in 0..MAX_METERS {
            status.push_meter(Meter {
                family: Family::Classic,
                levels: [100; 6],
                buttons: 65534,
                ..meter
            });
        }
        assert_eq!(status.levels, meter.levels);
        assert_eq!(status.buttons, meter.buttons);
        assert_eq!(status.meters.len(), MAX_METERS);
        assert_eq!(status.meters[1].levels, [100; 6]);
        assert!(serde_json::to_vec(&status).unwrap().len() < 4096);
    }
    #[test]
    fn handoff_is_fail_closed_and_steam_wins_by_default() {
        let mut s = Settings::default();
        let mut c = Context {
            session_active: true,
            scan_ok: true,
            ..Context::default()
        };
        assert_eq!(s.select(&c), Err(State::Off));
        s.enabled = true;
        assert!(s.select(&c).is_ok());
        c.steam = true;
        assert_eq!(s.select(&c), Err(State::Steam));
        s.priority = Priority::Rigsapp;
        assert!(s.select(&c).is_ok());
        c.other_mapper = true;
        assert_eq!(s.select(&c), Err(State::Conflict));
        c.scan_ok = false;
        assert_eq!(s.select(&c), Err(State::Unknown));
        c.session_active = false;
        assert_eq!(s.select(&c), Err(State::Locked));
    }
    #[test]
    fn ownership_takes_precedence_over_game_profiles_for_every_family() {
        for family in [
            Family::All,
            Family::Steam,
            Family::Sony,
            Family::Windows,
            Family::Generic,
            Family::Classic,
        ] {
            let mut s = Settings {
                enabled: true,
                family,
                games_only: true,
                ..Settings::default()
            };
            let mut c = Context {
                session_active: true,
                scan_ok: true,
                steam: true,
                foreground: "game.exe",
                ..Context::default()
            };
            assert_eq!(s.select(&c), Err(State::Steam));
            s.games.insert("game.exe".into(), Profile::default());
            assert_eq!(s.select(&c), Err(State::Steam));
            s.priority = Priority::SteamGame;
            assert!(s.select(&c).is_ok());
            c.steam_game = true;
            assert_eq!(s.select(&c), Err(State::Steam));
            s.priority = Priority::Rigsapp;
            assert!(s.select(&c).is_ok());
            c.steam = false;
            s.priority = Priority::Steam;
            assert!(s.select(&c).is_ok()); // A stale game ID is not a running client.
        }
    }

    #[test]
    fn largest_preferences_fit_a_pipe_message_with_room_for_a_live_reading() {
        let b = Binding::key(254, 15);
        let mut s = Settings::default();
        let p = &mut s.profile;
        p.output = Output::DualShock;
        p.buttons.fill(b);
        p.back.fill(b);
        p.desktop.actions.fill(b);
        p.sony.click = b;
        p.sony.mic = b;
        p.pads.fill(Trackpad {
            speed: 400,
            click: b,
            touch: b,
            directions: [b; 4],
            ..Trackpad::default()
        });
        p.triggers.fill(Trigger {
            press: 100,
            release: 97,
            full: b,
            ..Trigger::default()
        });
        s.generic = generic::Layout {
            device: "a".repeat(32),
            output: true,
            buttons: [128; 15],
            axes: [-32; 6],
            triggers: [128; 2],
            hat: 8,
        };
        for i in 0..MAX_GAMES {
            let key = format!("{i:02}{}.exe", "x".repeat(122));
            s.games.insert(key.clone(), p.clone());
            s.titles.insert(key, "\"".repeat(144));
        }
        s.validate().unwrap();
        let bytes = serde_json::to_vec(&s).unwrap();
        assert!(bytes.len() < 60 * 1024, "{} bytes", bytes.len());
        assert_eq!(s, serde_json::from_slice(&bytes).unwrap());
    }

    #[test]
    fn detection_distinguishes_steam_from_its_helpers_and_competitors() {
        use crate::process_list::Process;
        let running = [
            Process {
                id: 5,
                parent_id: 0,
                name: "SteamWebHelper.exe".into(),
            },
            Process {
                id: 6,
                parent_id: 0,
                name: "steamlesscontroller.exe".into(),
            },
            Process {
                id: 7,
                parent_id: 0,
                name: "STEAM.EXE".into(),
            },
        ];
        let context = Context::from_processes(&running[..2], 6, Family::Steam);
        assert!(context.other_mapper && !context.steam);
        let context = Context::from_processes(&running, 7, Family::Windows);
        assert!(context.steam && !context.other_mapper);
        assert_eq!(context.foreground, "STEAM.EXE");
        assert!(!Context::from_processes(&[], 0, Family::All).scan_ok);
    }

    #[test]
    fn foreground_profiles_do_not_escape_to_other_apps() {
        let mut s = Settings {
            enabled: true,
            games_only: true,
            ..Settings::default()
        };
        s.games.insert(
            game_key(" Jeu.EXE ").unwrap(),
            Profile {
                rumble: 10,
                ..Profile::default()
            },
        );
        let mut c = Context {
            session_active: true,
            scan_ok: true,
            foreground: "jeu.exe",
            ..Context::default()
        };
        assert_eq!(s.select(&c).unwrap().1.rumble, 10);
        c.foreground = "other.exe";
        assert_eq!(s.select(&c), Err(State::WaitingGame));
        s.games_only = false;
        assert_eq!(s.select(&c).unwrap().1.rumble, 100);
        for bad in ["..\\a.exe", "game.exe --run", "*game.exe", "", ".exe"] {
            assert_eq!(game_key(bad), None);
        }
    }
    #[test]
    fn rejects_bad_actions_and_overlapping_thresholds() {
        assert!(Binding::key(0x41, 15).valid());
        for v in [22, 0x30000, 0x10000, 0x20003, 0xff000001] {
            assert!(!Binding(v).valid());
        }
        let mut s = Settings::default();
        assert!(s.validate().is_ok());
        s.profile.sticks[0].inner = 255;
        assert!(s.validate().is_err());
        s.profile.sticks[0].inner = 95;
        s.profile.triggers[0].release = 93;
        assert!(s.validate().is_err());
        s.profile.triggers[0].release = 92;
        assert!(s.validate().is_ok());
        s.profile.pads[1].mode = 3;
        assert!(s.validate().is_err());
        s.profile.output = Output::DualShock;
        assert!(s.validate().is_ok());
    }
}
