//! What the backup files of every protocol family share: which device a backup comes from,
//! and helpers to write and read the hand-written TOML.
//!
//! Backups are written by hand (the `toml` crate's serializer is left out: the formats are
//! small and fixed) and read back with `toml`'s deserializer.

use std::fmt::Write as _;

/// Bytes per line of a hexadecimal dump.
const BYTES_PER_LINE: usize = 16;

/// Which device a backup comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupIdentity {
    pub device: String,
    pub vendor_id: u16,
    pub product_id: u16,
    /// Serial-like ID of this very unit, when the device reports one.
    pub unit_id: Option<String>,
    pub firmware: Option<String>,

    pub created: String,
}

impl BackupIdentity {
    /// Writes the `device`, `usb_id`, `unit_id`, `firmware` and `created` keys.
    pub(crate) fn write_toml(&self, text: &mut String) {
        // `write!` into a `String` cannot fail: the results are deliberately ignored.
        let _ = writeln!(text, "device = {}", quoted(&self.device));
        let _ = writeln!(text, "usb_id = \"{:04X}:{:04X}\"", self.vendor_id, self.product_id);
        if let Some(unit_id) = &self.unit_id {
            let _ = writeln!(text, "unit_id = {}", quoted(unit_id));
        }
        if let Some(firmware) = &self.firmware {
            let _ = writeln!(text, "firmware = {}", quoted(firmware));
        }
        let _ = writeln!(text, "created = {}", quoted(&self.created));
    }

    /// Rebuilds the identity from the keys written by [`Self::write_toml`].
    pub(crate) fn from_fields(
        device: String,
        usb_id: &str,
        unit_id: Option<String>,
        firmware: Option<String>,
        created: String,
    ) -> Result<Self, String> {
        let (vendor_id, product_id) = parse_usb_id(usb_id)?;
        Ok(Self {
            device,
            vendor_id,
            product_id,
            unit_id,
            firmware,
            created,
        })
    }
}

/// A TOML basic string: quotes, backslashes and control characters escaped.
pub(crate) fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {
                // `write!` into a `String` cannot fail.
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `"046D:C08B"` → `(0x046D, 0xC08B)`.
pub(crate) fn parse_usb_id(text: &str) -> Result<(u16, u16), String> {
    let invalid = || format!("invalid USB ID \"{text}\" (expected VVVV:PPPP)");
    let (vendor, product) = text.split_once(':').ok_or_else(invalid)?;
    let parse = |part: &str| {
        (part.len() == 4 && part.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| u16::from_str_radix(part, 16).ok())
            .flatten()
            .ok_or_else(invalid)
    };
    Ok((parse(vendor)?, parse(product)?))
}

/// Appends `key = """…"""`: the bytes in hexadecimal, 16 per line.
pub(crate) fn write_hex_block(text: &mut String, key: &str, bytes: &[u8]) {
    let _ = writeln!(text, "{key} = \"\"\"");
    for line in bytes.chunks(BYTES_PER_LINE) {
        let hex: Vec<String> = line.iter().map(|byte| format!("{byte:02X}")).collect();
        let _ = writeln!(text, "{}", hex.join(" "));
    }
    let _ = writeln!(text, "\"\"\"");
}

/// Hexadecimal bytes, whitespace ignored.
pub(crate) fn parse_hex(text: &str) -> Result<Vec<u8>, String> {
    let digits: Vec<u8> = text.bytes().filter(|byte| !byte.is_ascii_whitespace()).collect();
    if digits.len() % 2 != 0 {
        return Err("odd number of hexadecimal digits".to_owned());
    }
    digits
        .chunks_exact(2)
        .map(|pair| {
            let pair = std::str::from_utf8(pair).map_err(|_| "non-ASCII character".to_owned())?;
            if !pair.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(format!("invalid hexadecimal byte \"{pair}\""));
            }
            u8::from_str_radix(pair, 16).map_err(|error| error.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_strings() {
        assert_eq!(quoted("a \"b\" \\c\n"), "\"a \\\"b\\\" \\\\c\\u000A\"");
    }

    #[test]
    fn round_trips_hex_blocks() {
        let bytes: Vec<u8> = (0..=20).collect();
        let mut text = String::new();
        write_hex_block(&mut text, "data", &bytes);
        assert!(text.starts_with("data = \"\"\"\n00 01 02"), "{text}");
        let block = text
            .trim_start_matches("data = \"\"\"")
            .trim_end()
            .trim_end_matches("\"\"\"");
        assert_eq!(parse_hex(block), Ok(bytes));
        assert!(parse_hex("0").is_err());
        assert!(parse_hex("0G").is_err());
    }

    #[test]
    fn parses_usb_ids() {
        assert_eq!(parse_usb_id("1B1C:1B33"), Ok((0x1B1C, 0x1B33)));
        for bad in ["1B1C-1B33", "1B1C:1B3", "+B1C:1B33", "1B1C:"] {
            assert!(parse_usb_id(bad).is_err(), "{bad}");
        }
    }
}
