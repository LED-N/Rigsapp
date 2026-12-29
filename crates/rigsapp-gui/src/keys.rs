use slint::winit_030::winit::keyboard::KeyCode;

/// HID usage of Escape: pressed alone, it ends the wait for a key without choosing it.
pub const ESCAPE: u8 = 0x29;

/// The groups of the list of every key, in the order shown.
pub const GROUPS: [&str; 8] = [
    "letters",
    "digits",
    "basic",
    "symbols",
    "function",
    "navigation",
    "numpad",
    "modifiers",
];

/// `(HID usage, winit key, group, English name)`: every key a button can send, in the order
/// the list shows them.
const KEYS: &[(u8, KeyCode, &str, &str)] = &[
    (0x04, KeyCode::KeyA, "letters", "A"),
    (0x05, KeyCode::KeyB, "letters", "B"),
    (0x06, KeyCode::KeyC, "letters", "C"),
    (0x07, KeyCode::KeyD, "letters", "D"),
    (0x08, KeyCode::KeyE, "letters", "E"),
    (0x09, KeyCode::KeyF, "letters", "F"),
    (0x0A, KeyCode::KeyG, "letters", "G"),
    (0x0B, KeyCode::KeyH, "letters", "H"),
    (0x0C, KeyCode::KeyI, "letters", "I"),
    (0x0D, KeyCode::KeyJ, "letters", "J"),
    (0x0E, KeyCode::KeyK, "letters", "K"),
    (0x0F, KeyCode::KeyL, "letters", "L"),
    (0x10, KeyCode::KeyM, "letters", "M"),
    (0x11, KeyCode::KeyN, "letters", "N"),
    (0x12, KeyCode::KeyO, "letters", "O"),
    (0x13, KeyCode::KeyP, "letters", "P"),
    (0x14, KeyCode::KeyQ, "letters", "Q"),
    (0x15, KeyCode::KeyR, "letters", "R"),
    (0x16, KeyCode::KeyS, "letters", "S"),
    (0x17, KeyCode::KeyT, "letters", "T"),
    (0x18, KeyCode::KeyU, "letters", "U"),
    (0x19, KeyCode::KeyV, "letters", "V"),
    (0x1A, KeyCode::KeyW, "letters", "W"),
    (0x1B, KeyCode::KeyX, "letters", "X"),
    (0x1C, KeyCode::KeyY, "letters", "Y"),
    (0x1D, KeyCode::KeyZ, "letters", "Z"),
    (0x1E, KeyCode::Digit1, "digits", "1"),
    (0x1F, KeyCode::Digit2, "digits", "2"),
    (0x20, KeyCode::Digit3, "digits", "3"),
    (0x21, KeyCode::Digit4, "digits", "4"),
    (0x22, KeyCode::Digit5, "digits", "5"),
    (0x23, KeyCode::Digit6, "digits", "6"),
    (0x24, KeyCode::Digit7, "digits", "7"),
    (0x25, KeyCode::Digit8, "digits", "8"),
    (0x26, KeyCode::Digit9, "digits", "9"),
    (0x27, KeyCode::Digit0, "digits", "0"),
    (0x28, KeyCode::Enter, "basic", "Enter"),
    (0x29, KeyCode::Escape, "basic", "Esc"),
    (0x2A, KeyCode::Backspace, "basic", "Backspace"),
    (0x2B, KeyCode::Tab, "basic", "Tab"),
    (0x2C, KeyCode::Space, "basic", "Space"),
    (0x39, KeyCode::CapsLock, "basic", "Caps Lock"),
    (0x46, KeyCode::PrintScreen, "basic", "Print Screen"),
    (0x47, KeyCode::ScrollLock, "basic", "Scroll Lock"),
    (0x48, KeyCode::Pause, "basic", "Pause"),
    (0x65, KeyCode::ContextMenu, "basic", "Menu"),
    (0x2D, KeyCode::Minus, "symbols", "-"),
    (0x2E, KeyCode::Equal, "symbols", "="),
    (0x2F, KeyCode::BracketLeft, "symbols", "["),
    (0x30, KeyCode::BracketRight, "symbols", "]"),
    (0x31, KeyCode::Backslash, "symbols", "\\"),
    (0x33, KeyCode::Semicolon, "symbols", ";"),
    (0x34, KeyCode::Quote, "symbols", "'"),
    (0x35, KeyCode::Backquote, "symbols", "`"),
    (0x36, KeyCode::Comma, "symbols", ","),
    (0x37, KeyCode::Period, "symbols", "."),
    (0x38, KeyCode::Slash, "symbols", "/"),
    (0x64, KeyCode::IntlBackslash, "symbols", "\\ (ISO)"),
    (0x3A, KeyCode::F1, "function", "F1"),
    (0x3B, KeyCode::F2, "function", "F2"),
    (0x3C, KeyCode::F3, "function", "F3"),
    (0x3D, KeyCode::F4, "function", "F4"),
    (0x3E, KeyCode::F5, "function", "F5"),
    (0x3F, KeyCode::F6, "function", "F6"),
    (0x40, KeyCode::F7, "function", "F7"),
    (0x41, KeyCode::F8, "function", "F8"),
    (0x42, KeyCode::F9, "function", "F9"),
    (0x43, KeyCode::F10, "function", "F10"),
    (0x44, KeyCode::F11, "function", "F11"),
    (0x45, KeyCode::F12, "function", "F12"),
    (0x68, KeyCode::F13, "function", "F13"),
    (0x69, KeyCode::F14, "function", "F14"),
    (0x6A, KeyCode::F15, "function", "F15"),
    (0x6B, KeyCode::F16, "function", "F16"),
    (0x6C, KeyCode::F17, "function", "F17"),
    (0x6D, KeyCode::F18, "function", "F18"),
    (0x6E, KeyCode::F19, "function", "F19"),
    (0x6F, KeyCode::F20, "function", "F20"),
    (0x70, KeyCode::F21, "function", "F21"),
    (0x71, KeyCode::F22, "function", "F22"),
    (0x72, KeyCode::F23, "function", "F23"),
    (0x73, KeyCode::F24, "function", "F24"),
    (0x52, KeyCode::ArrowUp, "navigation", "Up"),
    (0x51, KeyCode::ArrowDown, "navigation", "Down"),
    (0x50, KeyCode::ArrowLeft, "navigation", "Left"),
    (0x4F, KeyCode::ArrowRight, "navigation", "Right"),
    (0x49, KeyCode::Insert, "navigation", "Insert"),
    (0x4C, KeyCode::Delete, "navigation", "Delete"),
    (0x4A, KeyCode::Home, "navigation", "Home"),
    (0x4D, KeyCode::End, "navigation", "End"),
    (0x4B, KeyCode::PageUp, "navigation", "Page Up"),
    (0x4E, KeyCode::PageDown, "navigation", "Page Down"),
    (0x53, KeyCode::NumLock, "numpad", "Num Lock"),
    (0x54, KeyCode::NumpadDivide, "numpad", "Num /"),
    (0x55, KeyCode::NumpadMultiply, "numpad", "Num *"),
    (0x56, KeyCode::NumpadSubtract, "numpad", "Num -"),
    (0x57, KeyCode::NumpadAdd, "numpad", "Num +"),
    (0x58, KeyCode::NumpadEnter, "numpad", "Num Enter"),
    (0x59, KeyCode::Numpad1, "numpad", "Num 1"),
    (0x5A, KeyCode::Numpad2, "numpad", "Num 2"),
    (0x5B, KeyCode::Numpad3, "numpad", "Num 3"),
    (0x5C, KeyCode::Numpad4, "numpad", "Num 4"),
    (0x5D, KeyCode::Numpad5, "numpad", "Num 5"),
    (0x5E, KeyCode::Numpad6, "numpad", "Num 6"),
    (0x5F, KeyCode::Numpad7, "numpad", "Num 7"),
    (0x60, KeyCode::Numpad8, "numpad", "Num 8"),
    (0x61, KeyCode::Numpad9, "numpad", "Num 9"),
    (0x62, KeyCode::Numpad0, "numpad", "Num 0"),
    (0x63, KeyCode::NumpadDecimal, "numpad", "Num ."),
    (0xE0, KeyCode::ControlLeft, "modifiers", "Ctrl"),
    (0xE1, KeyCode::ShiftLeft, "modifiers", "Shift"),
    (0xE2, KeyCode::AltLeft, "modifiers", "Alt"),
    (0xE3, KeyCode::SuperLeft, "modifiers", "Windows"),
    (0xE4, KeyCode::ControlRight, "modifiers", "Right Ctrl"),
    (0xE5, KeyCode::ShiftRight, "modifiers", "Right Shift"),
    (0xE6, KeyCode::AltRight, "modifiers", "Right Alt"),
    (0xE7, KeyCode::SuperRight, "modifiers", "Right Windows"),
];

/// The HID usage of a key pressed in the window, if a button can send it.
pub fn usage_of(code: KeyCode) -> Option<u8> {
    KEYS.iter().find(|key| key.1 == code).map(|key| key.0)
}

/// The modifier bit of a HID usage (Ctrl, Shift, Alt, Windows; left ones first), as a button's
/// key action holds them: 1 left Ctrl, 2 left Shift, 4 left Alt, 8 left Windows, 16 to 128 the
/// right ones.
pub fn modifier_bit(usage: u8) -> Option<u8> {
    (0xE0..=0xE7).contains(&usage).then(|| 1 << (usage - 0xE0))
}

/// What waiting for a key gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Captured {
    /// A key, with the modifiers held. A modifier pressed and released alone is itself the
    /// key, its bit set too: a button then holds it as a keyboard holds it.
    Key { usage: u8, modifiers: u8 },
    /// Escape alone: the wait ends, nothing chosen.
    Cancelled,
}

/// Waiting for a key: the modifiers held, and the one pressed alone so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Capture {
    held: u8,
    alone: Option<u8>,
}

impl Capture {
    /// A key went down: a key other than a modifier ends the wait.
    pub fn press(&mut self, usage: u8) -> Option<Captured> {
        if let Some(bit) = modifier_bit(usage) {
            // Alone only if no other modifier was held (AltGr is Ctrl + Right Alt: no).
            self.alone = (self.held == 0).then_some(usage);
            self.held |= bit;
            return None;
        }
        self.alone = None;
        if usage == ESCAPE && self.held == 0 {
            return Some(Captured::Cancelled);
        }
        Some(Captured::Key {
            usage,
            modifiers: self.held,
        })
    }

    /// A key went up: a modifier released alone is the key chosen.
    pub fn release(&mut self, usage: u8) -> Option<Captured> {
        let bit = modifier_bit(usage)?;
        self.held &= !bit;
        if self.alone.take() == Some(usage) {
            return Some(Captured::Key { usage, modifiers: bit });
        }
        None
    }
}

/// The names of the keys, on the user's keyboard layout where Windows has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyNames {
    /// By HID usage.
    names: Vec<(u8, String)>,
}

impl KeyNames {
    /// The English names of the table (tests, and a key Windows does not name).
    pub fn english() -> Self {
        Self {
            names: KEYS.iter().map(|key| (key.0, key.3.to_owned())).collect(),
        }
    }

    /// Windows' names on the keyboard layout in use: read again when the mouse page opens
    /// (the user may have switched layouts). In English, a key with a name ("Backspace") keeps
    /// the table's, since Windows may speak another language; what a key types is always the layout's.
    #[cfg(windows)]
    pub fn of_layout() -> Self {
        use slint::winit_030::winit::platform::scancode::PhysicalKeyExtScancode;
        let windows_names = rigsapp_core::language::is_french();
        Self {
            names: KEYS
                .iter()
                .map(|key| {
                    let name = key
                        .1
                        .to_scancode()
                        .and_then(crate::key_names::key_name)
                        .filter(|name| windows_names || name.chars().count() == 1)
                        .map_or_else(|| key.3.to_owned(), |name| readable(&name));
                    (key.0, name)
                })
                .collect(),
        }
    }

    #[cfg(not(windows))]
    pub fn of_layout() -> Self {
        Self::english()
    }

    /// The English names, some replaced: another layout, for tests.
    #[cfg(test)]
    pub fn with(names: &[(u8, &str)]) -> Self {
        let mut all = Self::english();
        for (usage, name) in names {
            if let Some(known) = all.names.iter_mut().find(|(known, _)| known == usage) {
                known.1 = (*name).to_owned();
            }
        }
        all
    }

    /// A key's name; unknown to the table: its usage in hexadecimal.
    pub fn name(&self, usage: u8) -> String {
        self.names
            .iter()
            .find(|(known, _)| *known == usage)
            .map_or_else(|| format!("0x{usage:02X}"), |(_, name)| name.clone())
    }

    /// A key with its modifiers: "Ctrl+Shift+C". A modifier alone is just its name.
    pub fn text(&self, usage: u8, modifiers: u8) -> String {
        let own = modifier_bit(usage).unwrap_or(0);
        let mut parts: Vec<String> = (0..8u8)
            .filter(|bit| modifiers & (1 << bit) != 0 && 1 << bit != own)
            .map(|bit| self.name(0xE0 + bit))
            .collect();
        parts.push(self.name(usage));
        parts.join("+")
    }

    /// Every key of the table, with its group: the list the page shows.
    pub fn all(&self) -> impl Iterator<Item = (u8, &'static str, String)> + '_ {
        KEYS.iter().map(|key| (key.0, key.2, self.name(key.0)))
    }
}

/// What is printed on a keyboard's keys, for a user of the app in English. The device base holds
/// a French keyboard's ("Maj", and A where a US keyboard has Q), which stay as they are in French.
pub struct Caps {
    /// The names on the user's layout; none: they type on the keyboard of the device base.
    layout: Option<KeyNames>,
}

/// The French words of the device base, by key id, in as few letters.
const CAPS: &[(&str, &str)] = &[
    ("esc", "Esc"),
    ("capslock", "Caps"),
    ("leftshift", "Shift"),
    ("rightshift", "Shift"),
    ("enter", "Enter"),
    ("space", "Space"),
    ("delete", "Del"),
    ("insert", "Ins"),
    ("home", "Home"),
    ("end", "End"),
    ("scrolllock", "ScrLk"),
    ("printscreen", "PrtSc"),
    ("brightness", "Light"),
    ("lightbar", "Bar"),
    ("winlock", "Lock"),
    ("kpenter", "Ent"),
    ("media", "Media"),
    ("mute", "Mute"),
    ("playpause", "Play"),
    ("previous", "Prev"),
    ("next", "Next"),
];

/// The keys whose sign depends on the layout: their id, named after a French keyboard, and
/// their HID usage.
const MOVED: &[(&str, u8)] = &[
    ("a", 0x14),
    ("q", 0x04),
    ("z", 0x1A),
    ("w", 0x1D),
    ("y", 0x1C),
    ("m", 0x33),
    ("comma", 0x10),
    ("semicolon", 0x36),
    ("colon", 0x37),
    ("exclam", 0x38),
    ("less", 0x64),
    ("ugrave", 0x34),
    ("asterisk", 0x31),
    ("caret", 0x2F),
    ("dollar", 0x30),
    ("rparen", 0x2D),
    ("equal", 0x2E),
    ("square", 0x35),
];

/// The other keys of the device base, by their id.
const PLACED: &[(&str, u8)] = &[
    ("enter", 0x28),
    ("esc", 0x29),
    ("backspace", 0x2A),
    ("tab", 0x2B),
    ("space", 0x2C),
    ("capslock", 0x39),
    ("printscreen", 0x46),
    ("scrolllock", 0x47),
    ("pause", 0x48),
    ("insert", 0x49),
    ("home", 0x4A),
    ("pageup", 0x4B),
    ("delete", 0x4C),
    ("end", 0x4D),
    ("pagedown", 0x4E),
    ("right", 0x4F),
    ("left", 0x50),
    ("down", 0x51),
    ("up", 0x52),
    ("numlock", 0x53),
    ("kpslash", 0x54),
    ("kpasterisk", 0x55),
    ("kpminus", 0x56),
    ("kpplus", 0x57),
    ("kpenter", 0x58),
    ("kp0", 0x62),
    ("kpperiod", 0x63),
    ("menu", 0x65),
    ("leftctrl", 0xE0),
    ("leftshift", 0xE1),
    ("leftalt", 0xE2),
    ("leftwin", 0xE3),
    ("rightctrl", 0xE4),
    ("rightshift", 0xE5),
    ("altgr", 0xE6),
    ("rightwin", 0xE7),
];

/// The HID usage of a key of the device base; `None`: it types nothing (a light, a media key,
/// Fn).
pub fn usage_of_id(id: &str) -> Option<u8> {
    if let Some((_, usage)) = MOVED.iter().chain(PLACED).find(|(key, _)| *key == id) {
        return Some(*usage);
    }
    let digit = |text: &str| text.parse::<u8>().ok();
    if let Some(number) = id.strip_prefix("kp").and_then(digit) {
        return (1..=9).contains(&number).then(|| 0x58 + number);
    }
    if let Some(number) = id.strip_prefix('f').and_then(digit) {
        return (1..=12).contains(&number).then(|| 0x39 + number);
    }
    match id.as_bytes() {
        [letter @ b'b'..=b'z'] => Some(0x04 + letter - b'a'),
        [b'0'] => Some(0x27),
        [number @ b'1'..=b'9'] => Some(0x1E + number - b'1'),
        _ => None,
    }
}

impl Caps {
    /// `None`: the app is in French, everything stays as the device base says.
    pub fn now() -> Option<Self> {
        if rigsapp_core::language::is_french() {
            return None;
        }
        Some(Self::on(cfg!(all(windows, not(test))).then(KeyNames::of_layout)))
    }

    fn on(layout: Option<KeyNames>) -> Self {
        // The key a French keyboard calls A.
        let layout = layout.filter(|names| names.name(0x14) != "A");
        Self { layout }
    }

    /// The short word or sign on a key; `None`: as the device base says.
    pub fn label(&self, id: &str) -> Option<String> {
        if let Some((_, word)) = CAPS.iter().find(|(key, _)| *key == id) {
            return Some((*word).to_owned());
        }
        self.sign(id)
    }

    /// What a key types on the user's layout, when the device base may say something else.
    pub fn sign(&self, id: &str) -> Option<String> {
        let (_, usage) = MOVED.iter().find(|(key, _)| *key == id)?;
        let name = self.layout.as_ref()?.name(*usage);
        // Beside the left Shift: the table calls it "\\ (ISO)".
        Some(name.chars().take(1).collect())
    }

    /// The keys of a keyboard the service describes.
    pub fn put_on(&self, keys: &mut [rigsapp_ipc::KeyboardKey]) {
        for key in keys {
            if let Some(label) = self.label(&key.key) {
                key.label = label;
            }
            if let Some(sign) = self.sign(&key.key) {
                key.name = sign;
            }
        }
    }
}

/// Windows names many keys in capitals ("ÉCHAP", "VERR.MAJ"): as a word instead ("Échap",
/// "Verr.maj"). A single sign stays as it is ("Q", "&"), and an accent alone becomes its sign:
/// "ACCENT CIRCONFLEXE" fits on no key.
fn readable(name: &str) -> String {
    let sign = match name.to_uppercase().as_str() {
        "ACCENT CIRCONFLEXE" => "^",
        "TRÉMA" | "TREMA" => "¨",
        "ACCENT GRAVE" => "`",
        "ACCENT AIGU" => "´",
        "TILDE" => "~",
        _ => "",
    };
    if !sign.is_empty() {
        return sign.to_owned();
    }
    if name.chars().count() < 2 || name.chars().any(char::is_lowercase) {
        return name.to_owned();
    }
    let mut chars = name.chars();
    let first: String = chars.next().into_iter().collect();
    first + &chars.as_str().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_accent_alone_shows_as_its_sign() {
        for (windows, shown) in [("ACCENT CIRCONFLEXE", "^"), ("ECHAP", "Echap"), ("Q", "Q")] {
            assert_eq!(readable(windows), shown);
        }
    }

    #[test]
    fn a_keyboard_drawn_in_english_has_english_words_and_the_layouts_letters() {
        let french = KeyNames::with(&[(0x14, "A"), (0x04, "Q")]);
        let same = Caps::on(Some(french));
        assert_eq!(same.label("leftshift").as_deref(), Some("Shift"));
        assert_eq!((same.label("a"), same.sign("square")), (None, None));

        let american = Caps::on(Some(KeyNames::english()));
        assert_eq!(american.label("a").as_deref(), Some("Q"));
        assert_eq!(american.label("m").as_deref(), Some(";"));
        assert_eq!(american.label("less").as_deref(), Some("\\"));
        assert_eq!(american.label("f1"), None);
    }

    #[test]
    fn the_keys_of_the_device_base_are_known_by_what_they_type() {
        let mut types_nothing = std::collections::BTreeSet::new();
        for spec in rigsapp_core::device_db::DeviceDb::builtin().unwrap().devices() {
            let mut seen = std::collections::BTreeSet::new();
            for key in &spec.keys {
                match usage_of_id(&key.id) {
                    Some(usage) => assert!(seen.insert(usage), "{}: {}", spec.id, key.id),
                    None => drop(types_nothing.insert(key.id.clone())),
                }
                let known = rigsapp_devices::keyboard::stage::key_of_usage(spec, usage_of_id(&key.id).unwrap_or(0));
                assert!(
                    known.is_none_or(|place| spec.keys[place].id == key.id),
                    "{}: {}",
                    spec.id,
                    key.id
                );
            }
        }
        let known: Vec<&str> = types_nothing.iter().map(String::as_str).collect();
        assert!(
            known.iter().all(|id| {
                id.starts_with("zone")
                    || id.strip_prefix('g').is_some_and(|number| number.parse::<u8>().is_ok())
                    || [
                        "brightness",
                        "fn",
                        "fnlock",
                        "lights",
                        "lightbar",
                        "logo",
                        "logoleft",
                        "logoright",
                        "m1",
                        "m2",
                        "m3",
                        "media",
                        "mr",
                        "mute",
                        "next",
                        "plate",
                        "playpause",
                        "previous",
                        "profile",
                        "stop",
                        "winlock",
                    ]
                    .contains(id)
            }),
            "{known:?}"
        );
    }

    /// A word of the device base with a French form needs its English one.
    #[test]
    fn no_french_word_stays_on_a_key_in_english() {
        let caps = Caps::on(None);
        for spec in rigsapp_core::device_db::DeviceDb::builtin().unwrap().devices() {
            for key in &spec.keys {
                let shown = caps.label(&key.id).unwrap_or_else(|| key.label().to_owned());
                let known = [
                    "Alt Gr", "Num", "Fn", "Pg ↑", "Pg ↓", "Pause", "Tab", "Ctrl", "Win", "Alt", "Menu", "Stop",
                    "Prof", "Logo",
                ];
                assert!(
                    CAPS.iter().any(|(id, _)| *id == key.id)
                        || known.contains(&shown.as_str())
                        || shown.chars().count() == 1
                        || shown == key.name,
                    "{}: {shown} on {}",
                    spec.id,
                    key.id
                );
            }
        }
    }

    #[test]
    fn the_table_is_whole_and_unique() {
        let mut usages: Vec<u8> = KEYS.iter().map(|key| key.0).collect();
        usages.sort_unstable();
        usages.dedup();
        assert_eq!(usages.len(), KEYS.len(), "a usage twice");
        for key in KEYS {
            assert!(GROUPS.contains(&key.2), "{}: unknown group {}", key.3, key.2);
            assert_eq!(usage_of(key.1), Some(key.0), "{}", key.3);
        }
        // Every key the mouse's onboard profiles name (rigsapp-hid's table) is here.
        for usage in (0x04..=0x31).chain(0x33..=0x65).chain(0x68..=0x73).chain(0xE0..=0xE7) {
            assert!(KEYS.iter().any(|key| key.0 == usage), "0x{usage:02X} missing");
        }
    }

    #[test]
    fn waits_for_a_key_with_its_modifiers() {
        let mut capture = Capture::default();
        assert_eq!(capture.press(0xE0), None, "Ctrl alone waits");
        assert_eq!(capture.press(0xE1), None);
        assert_eq!(
            capture.press(0x06),
            Some(Captured::Key {
                usage: 0x06,
                modifiers: 0b11
            }),
            "Ctrl+Shift+C"
        );

        // A modifier pressed and released alone is the key.
        let mut capture = Capture::default();
        assert_eq!(capture.press(0xE1), None);
        assert_eq!(
            capture.release(0xE1),
            Some(Captured::Key {
                usage: 0xE1,
                modifiers: 0b10
            })
        );

        // AltGr (Ctrl, then Right Alt), released without a key: nothing chosen yet.
        let mut capture = Capture::default();
        assert_eq!(capture.press(0xE0), None);
        assert_eq!(capture.press(0xE6), None);
        assert_eq!(capture.release(0xE6), None);
        assert_eq!(capture.release(0xE0), None);
        assert_eq!(
            capture.press(0x1F),
            Some(Captured::Key {
                usage: 0x1F,
                modifiers: 0
            })
        );

        // Escape alone ends the wait; with a modifier, it is the key.
        assert_eq!(Capture::default().press(ESCAPE), Some(Captured::Cancelled));
        let mut capture = Capture::default();
        capture.press(0xE2);
        assert_eq!(
            capture.press(ESCAPE),
            Some(Captured::Key {
                usage: ESCAPE,
                modifiers: 0b100
            })
        );
    }

    #[test]
    fn names_keys_and_their_modifiers() {
        let names = KeyNames::english();
        assert_eq!(names.text(0x06, 0b11), "Ctrl+Shift+C");
        assert_eq!(names.text(0xE1, 0b10), "Shift", "a modifier alone");
        assert_eq!(names.text(0x2C, 0b1000_0000), "Right Windows+Space");
        assert_eq!(names.name(0x99), "0x99");
        assert_eq!(readable("ÉCHAP"), "Échap");
        assert_eq!(readable("VERR.MAJ"), "Verr.maj");
        assert_eq!(readable("Q"), "Q");
        assert_eq!(readable("Num 1"), "Num 1");
    }
}
