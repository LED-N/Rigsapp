//! Colours, shared by every protocol family.

use std::fmt;
use std::str::FromStr;

/// A colour, written `RRGGBB` in hexadecimal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgb {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

impl Rgb {
    pub const BLACK: Self = Self::new(0, 0, 0);

    pub const fn new(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }

    pub(crate) const fn from_bytes(bytes: [u8; 3]) -> Self {
        Self::new(bytes[0], bytes[1], bytes[2])
    }

    pub const fn to_bytes(self) -> [u8; 3] {
        [self.red, self.green, self.blue]
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02X}{:02X}{:02X}", self.red, self.green, self.blue)
    }
}

/// Parsing with `"FF8000".parse::<Rgb>()`: implementing `FromStr` is what makes `str::parse`
/// work for a type.
impl FromStr for Rgb {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let hex = text.strip_prefix('#').unwrap_or(text);
        // `from_str_radix` alone would also accept a leading '+'.
        let value = (hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(hex, 16).ok())
            .flatten()
            .ok_or_else(|| format!("invalid colour \"{text}\": expected RRGGBB in hexadecimal"))?;
        let [_, red, green, blue] = value.to_be_bytes();
        Ok(Self::new(red, green, blue))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints_colours() {
        assert_eq!("FF8000".parse::<Rgb>(), Ok(Rgb::new(0xFF, 0x80, 0x00)));
        assert_eq!("#00dcff".parse::<Rgb>(), Ok(Rgb::new(0x00, 0xDC, 0xFF)));
        assert_eq!(Rgb::new(0x00, 0xDC, 0xFF).to_string(), "00DCFF");
        for bad in ["FF80", "GG0000", "+F8000", "FF80000"] {
            assert!(bad.parse::<Rgb>().is_err(), "{bad}");
        }
    }
}
