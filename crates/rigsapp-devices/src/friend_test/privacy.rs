//! What must not leave the PC of whoever runs the test: serial numbers, Bluetooth addresses, and
//! the names of the user and of the PC.

use rigsapp_hid::listing::HidList;

const HIDDEN: &str = "[hidden]";
/// A shorter word would also be found inside ordinary ones.
const SHORTEST: usize = 4;

/// Words to take out of a text, whatever their case.
#[derive(Debug, Default)]
pub struct Hidden(Vec<String>);

impl Hidden {
    /// The serial numbers of what is plugged in, and the names Windows gives the user and the PC.
    pub fn of(list: &HidList) -> Self {
        let mut hidden = Self::names();
        for collection in list.collections() {
            hidden.add_serial(collection.serial.as_deref().unwrap_or_default());
            // The end of `USB\VID_…\<serial>`.
            hidden.add_serial(collection.instance().rsplit('\\').next().unwrap_or_default());
        }
        hidden
    }

    /// The names Windows gives the user and the PC, alone.
    pub fn names() -> Self {
        let mut hidden = Self::default();
        for name in ["USERNAME", "COMPUTERNAME", "USERPROFILE"] {
            hidden.add(&std::env::var(name).unwrap_or_default());
        }
        hidden
    }

    /// What the user named, unless it is a word the logs need to make sense.
    pub fn add_name(&mut self, name: &str) {
        const NEEDED: [&str; 24] = [
            "active",
            "audio",
            "battery",
            "colours",
            "default",
            "device",
            "effect",
            "error",
            "game",
            "headset",
            "keyboard",
            "lights",
            "microphone",
            "mouse",
            "music",
            "normal",
            "output",
            "preset",
            "profile",
            "rigsapp",
            "service",
            "sound",
            "voice",
            "webcam",
        ];
        if !NEEDED.iter().any(|word| word.eq_ignore_ascii_case(name.trim())) {
            self.add(name);
        }
    }

    /// Many makers give all their devices "0001" or the like: it says nothing, and is found in
    /// every other number.
    fn add_serial(&mut self, serial: &str) {
        if serial.len() > SHORTEST && serial.trim_matches('0').len() > 1 {
            self.add(serial);
        }
    }

    pub fn add(&mut self, word: &str) {
        let word = word.trim();
        if word.chars().count() >= SHORTEST && !self.0.iter().any(|known| known.eq_ignore_ascii_case(word)) {
            self.0.push(word.to_owned());
            // The path of a folder goes before the name it holds.
            self.0.sort_by_key(|word| std::cmp::Reverse(word.len()));
        }
    }

    pub fn clean(&self, text: &str) -> String {
        let text = self.0.iter().fold(text.to_owned(), |text, word| without(&text, word));
        without_addresses(&text)
    }
}

fn without(text: &str, word: &str) -> String {
    let mut left = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(next) = rest.chars().next() {
        match rest.get(..word.len()) {
            Some(start) if start.eq_ignore_ascii_case(word) => {
                left.push_str(HIDDEN);
                rest = &rest[word.len()..];
            }
            _ => {
                left.push(next);
                rest = &rest[next.len_utf8()..];
            }
        }
    }
    left
}

/// `00:1A:7D:DA:71:13`, with colons or dashes.
fn without_addresses(text: &str) -> String {
    const LENGTH: usize = 17;
    let is_address = |part: &str| {
        let separator = part.as_bytes()[2];
        matches!(separator, b':' | b'-')
            && part.bytes().enumerate().all(|(at, byte)| {
                if at % 3 == 2 {
                    byte == separator
                } else {
                    byte.is_ascii_hexdigit()
                }
            })
    };
    let mut left = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(next) = rest.chars().next() {
        if rest.get(..LENGTH).is_some_and(is_address) {
            left.push_str(HIDDEN);
            rest = &rest[LENGTH..];
        } else {
            left.push(next);
            rest = &rest[next.len_utf8()..];
        }
    }
    left
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::listing::Collection;

    use super::*;

    #[test]
    fn serials_addresses_and_names_are_taken_out() {
        let mut mouse = Collection::sample((0x1532, 0x00B6), (0xFF00, 1), 0, r"USB\VID_1532&PID_00B6\PM2143H0", "p");
        mouse.serial = Some("PM2143H0".to_owned());
        let mut hidden = Hidden::of(&HidList::sample(vec![mouse]));
        hidden.add(r"C:\Users\Chloé");
        hidden.add("Chloé");
        let text =
            "unit pm2143h0 of Chloé, C:\\Users\\Chloé\\file, 00:1a:7D:DA:71:13 and 00-1A-7D-DA-71-13; é 1200 DPI";
        assert_eq!(
            hidden.clean(text),
            "unit [hidden] of [hidden], [hidden]\\file, [hidden] and [hidden]; é 1200 DPI"
        );
    }

    #[test]
    fn a_serial_every_unit_has_hides_nothing() {
        let mut hidden = Hidden::default();
        for serial in ["0001", "000000000001", "00000000", "A1B2"] {
            hidden.add_serial(serial);
        }
        assert_eq!(hidden.clean("usage FF00:0001"), "usage FF00:0001");
    }

    #[test]
    fn a_short_word_hides_nothing() {
        let mut hidden = Hidden::default();
        hidden.add("PC");
        hidden.add("");
        assert_eq!(hidden.clean("PC 10:20:30"), "PC 10:20:30");
    }
}
