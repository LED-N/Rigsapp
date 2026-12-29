//! Backups of what a Corsair NXP keyboard stores, as text files (same style as the HID++
//! onboard-memory backups).
//!
//! ```toml
//! format = 1
//! family = "corsair-nxp"
//! device = "Corsair K70 LUX RGB"
//! usb_id = "1B1C:1B33"
//! …
//! red = """
//! FF FF FF 00 …"""
//! ```

use std::fmt::Write as _;

use serde::Deserialize;

use super::Error;
use super::stored::{ID_LEN, NAME_LEN, StoredLighting};
use crate::backup_file::{BackupIdentity, parse_hex, quoted, write_hex_block};
use crate::key_colours::{KeyColours, LED_COUNT};

const FORMAT_VERSION: u32 = 1;
const FAMILY: &str = "corsair-nxp";

/// A backup: which keyboard it comes from, and what it stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBackup {
    pub identity: BackupIdentity,
    pub lighting: StoredLighting,
}

/// Layout of the file, for deserialization. `deny_unknown_fields`: a typo is an error.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackupFile {
    format: u32,
    family: String,
    device: String,
    usb_id: String,
    unit_id: Option<String>,
    firmware: Option<String>,
    created: String,
    profile_id: String,
    mode_id: String,
    profile_name: String,
    mode_name: String,
    red: String,
    green: String,
    blue: String,
}

impl StoredBackup {
    pub fn to_text(&self) -> String {
        let lighting = &self.lighting;
        let mut text = String::new();
        // `write!` into a `String` cannot fail: the results are deliberately ignored.
        let _ = writeln!(
            text,
            "# Rigsapp backup of what a keyboard stores in its memory (profile, mode, key colours)."
        );
        let _ = writeln!(text, "# Restore it with: rigsapp-cli memory restore <this file>");
        let _ = writeln!(text, "format = {FORMAT_VERSION}");
        let _ = writeln!(text, "family = {}", quoted(FAMILY));
        self.identity.write_toml(&mut text);
        let _ = writeln!(text, "\n# Profile name: {}", quoted(&lighting.profile_name_text()));
        write_hex_block(&mut text, "profile_name", &lighting.profile_name);
        let _ = writeln!(text, "# Mode name: {}", quoted(&lighting.mode_name_text()));
        write_hex_block(&mut text, "mode_name", &lighting.mode_name);
        write_hex_block(&mut text, "profile_id", &lighting.profile_id);
        write_hex_block(&mut text, "mode_id", &lighting.mode_id);
        let _ = writeln!(text, "\n# Colour of each LED index (see the device file for the keys).");
        for (key, channel) in ["red", "green", "blue"].into_iter().zip(super::Channel::ALL) {
            write_hex_block(&mut text, key, lighting.colours.channel(channel));
        }
        text
    }

    pub fn from_text(text: &str) -> Result<Self, Error> {
        let file: BackupFile =
            toml::from_str(text).map_err(|error| Error::Format(format!("not a Rigsapp keyboard backup: {error}")))?;
        if file.format != FORMAT_VERSION {
            return Err(Error::Format(format!(
                "backup format {} is not supported (expected {FORMAT_VERSION})",
                file.format
            )));
        }
        if file.family != FAMILY {
            return Err(Error::Format(format!(
                "backup of a \"{}\" device, not \"{FAMILY}\"",
                file.family
            )));
        }
        let identity =
            BackupIdentity::from_fields(file.device, &file.usb_id, file.unit_id, file.firmware, file.created)
                .map_err(Error::Format)?;
        let red = bytes::<LED_COUNT>("red", &file.red)?;
        let green = bytes::<LED_COUNT>("green", &file.green)?;
        let blue = bytes::<LED_COUNT>("blue", &file.blue)?;
        let profile_name = bytes::<NAME_LEN>("profile_name", &file.profile_name)?;
        let mode_name = bytes::<NAME_LEN>("mode_name", &file.mode_name)?;
        Ok(Self {
            identity,
            lighting: StoredLighting {
                profile_id: bytes::<ID_LEN>("profile_id", &file.profile_id)?,
                mode_id: bytes::<ID_LEN>("mode_id", &file.mode_id)?,
                profile_name,
                mode_name,
                colours: KeyColours::from_channels([red, green, blue]),
            },
        })
    }
}

/// Exactly `N` hexadecimal bytes.
fn bytes<const N: usize>(key: &str, text: &str) -> Result<[u8; N], Error> {
    let bytes = parse_hex(text).map_err(|what| Error::Format(format!("{key}: {what}")))?;
    <[u8; N]>::try_from(bytes.as_slice())
        .map_err(|_| Error::Format(format!("{key} holds {} bytes instead of {N}", bytes.len())))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::stored::tests::sample;
    use super::*;

    /// A backup of the test keyboard, holding [`sample`].
    pub(crate) fn backup() -> StoredBackup {
        StoredBackup {
            identity: BackupIdentity {
                device: "Corsair K70 LUX RGB".to_owned(),
                vendor_id: 0x1B1C,
                product_id: 0x1B33,
                unit_id: Some("0A1B2C".to_owned()),
                firmware: Some(super::super::format_version(0x0205)),
                created: "2026-11-29 20:00:00 UTC".to_owned(),
            },
            lighting: sample(),
        }
    }

    #[test]
    fn writes_what_it_reads() {
        let backup = backup();
        let text = backup.to_text();
        assert!(text.contains("family = \"corsair-nxp\""), "{text}");
        assert!(text.contains("# Profile name: \"Profile\""), "{text}");
        assert!(text.contains("firmware = \"2.05\""), "{text}");
        assert_eq!(StoredBackup::from_text(&text).unwrap(), backup);
    }

    #[test]
    fn rejects_damaged_backups() {
        let text = backup().to_text();
        let edits = [
            ("format = 1", "format = 2"),
            ("family = \"corsair-nxp\"", "family = \"logitech-hidpp20\""),
            ("1B1C:1B33", "1B1C-1B33"),
            ("red = \"\"\"\n00 01", "red = \"\"\"\n00"),
            ("red = \"\"\"\n00 01", "red = \"\"\"\n0G 01"),
            ("mode_id", "modeid"),
        ];
        for (from, to) in edits {
            let damaged = text.replacen(from, to, 1);
            assert_ne!(damaged, text, "the test edit {from:?} must apply");
            assert!(StoredBackup::from_text(&damaged).is_err(), "{to:?}");
        }
    }
}
