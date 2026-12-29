//! Names of standard HID usages (USB HID Usage Tables): keyboard keys and consumer controls.
//!
//! Shared by every protocol that binds a button to a key: these codes are standard, not
//! vendor specific. Names are lowercase and are also what the CLI accepts.

/// Keyboard usages (page 0x07) with a name, in usage order.
const KEYBOARD: &[(u8, &str)] = &[
    (0x04, "a"),
    (0x05, "b"),
    (0x06, "c"),
    (0x07, "d"),
    (0x08, "e"),
    (0x09, "f"),
    (0x0A, "g"),
    (0x0B, "h"),
    (0x0C, "i"),
    (0x0D, "j"),
    (0x0E, "k"),
    (0x0F, "l"),
    (0x10, "m"),
    (0x11, "n"),
    (0x12, "o"),
    (0x13, "p"),
    (0x14, "q"),
    (0x15, "r"),
    (0x16, "s"),
    (0x17, "t"),
    (0x18, "u"),
    (0x19, "v"),
    (0x1A, "w"),
    (0x1B, "x"),
    (0x1C, "y"),
    (0x1D, "z"),
    (0x1E, "1"),
    (0x1F, "2"),
    (0x20, "3"),
    (0x21, "4"),
    (0x22, "5"),
    (0x23, "6"),
    (0x24, "7"),
    (0x25, "8"),
    (0x26, "9"),
    (0x27, "0"),
    (0x28, "enter"),
    (0x29, "esc"),
    (0x2A, "backspace"),
    (0x2B, "tab"),
    (0x2C, "space"),
    (0x2D, "minus"),
    (0x2E, "equal"),
    (0x2F, "leftbracket"),
    (0x30, "rightbracket"),
    (0x31, "backslash"),
    (0x33, "semicolon"),
    (0x34, "quote"),
    (0x35, "grave"),
    (0x36, "comma"),
    (0x37, "period"),
    (0x38, "slash"),
    (0x39, "capslock"),
    (0x3A, "f1"),
    (0x3B, "f2"),
    (0x3C, "f3"),
    (0x3D, "f4"),
    (0x3E, "f5"),
    (0x3F, "f6"),
    (0x40, "f7"),
    (0x41, "f8"),
    (0x42, "f9"),
    (0x43, "f10"),
    (0x44, "f11"),
    (0x45, "f12"),
    (0x46, "printscreen"),
    (0x47, "scrolllock"),
    (0x48, "pause"),
    (0x49, "insert"),
    (0x4A, "home"),
    (0x4B, "pageup"),
    (0x4C, "delete"),
    (0x4D, "end"),
    (0x4E, "pagedown"),
    (0x4F, "right"),
    (0x50, "left"),
    (0x51, "down"),
    (0x52, "up"),
    (0x53, "numlock"),
    (0x54, "kpslash"),
    (0x55, "kpasterisk"),
    (0x56, "kpminus"),
    (0x57, "kpplus"),
    (0x58, "kpenter"),
    (0x59, "kp1"),
    (0x5A, "kp2"),
    (0x5B, "kp3"),
    (0x5C, "kp4"),
    (0x5D, "kp5"),
    (0x5E, "kp6"),
    (0x5F, "kp7"),
    (0x60, "kp8"),
    (0x61, "kp9"),
    (0x62, "kp0"),
    (0x63, "kpperiod"),
    (0x64, "nonusbackslash"),
    (0x65, "menu"),
    (0x68, "f13"),
    (0x69, "f14"),
    (0x6A, "f15"),
    (0x6B, "f16"),
    (0x6C, "f17"),
    (0x6D, "f18"),
    (0x6E, "f19"),
    (0x6F, "f20"),
    (0x70, "f21"),
    (0x71, "f22"),
    (0x72, "f23"),
    (0x73, "f24"),
    (0xE0, "leftctrl"),
    (0xE1, "leftshift"),
    (0xE2, "leftalt"),
    (0xE3, "leftwin"),
    (0xE4, "rightctrl"),
    (0xE5, "rightshift"),
    (0xE6, "rightalt"),
    (0xE7, "rightwin"),
];

/// Consumer control usages (page 0x0C) with a name.
const CONSUMER: &[(u16, &str)] = &[
    (0x00B5, "next"),
    (0x00B6, "previous"),
    (0x00B7, "stop"),
    (0x00CD, "playpause"),
    (0x00E2, "mute"),
    (0x00E9, "volumeup"),
    (0x00EA, "volumedown"),
    (0x0183, "mediaplayer"),
    (0x018A, "mail"),
    (0x0192, "calculator"),
    (0x0194, "explorer"),
    (0x0221, "browsersearch"),
    (0x0223, "browserhome"),
    (0x0224, "browserback"),
    (0x0225, "browserforward"),
    (0x0226, "browserstop"),
    (0x0227, "browserrefresh"),
    (0x022A, "browserfavorites"),
];

pub fn keyboard_name(usage: u8) -> Option<&'static str> {
    KEYBOARD.iter().find(|&&(code, _)| code == usage).map(|&(_, name)| name)
}

/// Keyboard usage of a key name (case-insensitive).
pub fn keyboard_usage(name: &str) -> Option<u8> {
    KEYBOARD
        .iter()
        .find(|&&(_, known)| known.eq_ignore_ascii_case(name))
        .map(|&(code, _)| code)
}

pub fn consumer_name(usage: u16) -> Option<&'static str> {
    CONSUMER.iter().find(|&&(code, _)| code == usage).map(|&(_, name)| name)
}

/// Consumer usage of a control name (case-insensitive).
pub fn consumer_usage(name: &str) -> Option<u16> {
    CONSUMER
        .iter()
        .find(|&&(_, known)| known.eq_ignore_ascii_case(name))
        .map(|&(code, _)| code)
}

/// Every named key, for help messages.
pub fn keyboard_names() -> impl Iterator<Item = &'static str> {
    KEYBOARD.iter().map(|&(_, name)| name)
}

/// Every named consumer control, for help messages.
pub fn consumer_names() -> impl Iterator<Item = &'static str> {
    CONSUMER.iter().map(|&(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_usages_round_trip() {
        assert_eq!(keyboard_name(0x06), Some("c"));
        assert_eq!(keyboard_usage("F4"), Some(0x3D));
        assert_eq!(keyboard_name(0x01), None);
        assert_eq!(consumer_usage("VolumeUp"), Some(0x00E9));
        assert_eq!(consumer_name(0x00CD), Some("playpause"));
        for (code, name) in KEYBOARD {
            assert_eq!(keyboard_usage(name), Some(*code), "{name}");
        }
        for (code, name) in CONSUMER {
            assert_eq!(consumer_usage(name), Some(*code), "{name}");
        }
    }
}
