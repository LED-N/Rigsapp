//! What the device under test sends, for as long as the test is open: Windows' Raw Input, which
//! gives this window a copy of what every program gets. No hook, no device opened, nothing held
//! back; a mouse, a keyboard or a controller is asked for only while its own test is open.

#[cfg(windows)]
mod win32;

use std::sync::OnceLock;
use std::time::Instant;

use crate::demo::check::Script;
use crate::view::check::Heard;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mouse,
    Keyboard,
    Controller,
}

/// The USB IDs of the device the page is about, when they are known. By its receiver a device
/// has other ones than by its cable.
#[derive(Debug, Clone, Copy)]
pub struct Wanted(pub Option<(u16, u16)>);

/// Which of the devices plugged in are the one tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ours {
    These(u16, u16),
    /// Anything by this maker.
    Maker(u16),
    Any,
}

impl Ours {
    /// The closest to `wanted` among the devices there.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn among(wanted: Wanted, there: &[(u16, u16)]) -> Self {
        match wanted.0 {
            Some((vendor, product)) if there.contains(&(vendor, product)) => Self::These(vendor, product),
            Some((vendor, _)) if there.iter().any(|ids| ids.0 == vendor) => Self::Maker(vendor),
            _ => Self::Any,
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn is(self, ids: Option<(u16, u16)>) -> bool {
        match self {
            Self::These(vendor, product) => ids == Some((vendor, product)),
            Self::Maker(vendor) => ids.is_some_and(|ids| ids.0 == vendor),
            Self::Any => true,
        }
    }
}

/// Milliseconds since the first call, on every thread.
pub fn now() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

pub enum Listener {
    /// Made-up events (`--demo`).
    Script(Script),
    #[cfg(windows)]
    Windows(win32::Ear),
}

impl Listener {
    #[cfg(windows)]
    pub fn start(kind: Kind, wanted: Wanted) -> std::io::Result<Self> {
        win32::Ear::open(kind, wanted).map(Self::Windows)
    }

    #[cfg(not(windows))]
    pub fn start(_: Kind, Wanted(_): Wanted) -> std::io::Result<Self> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    /// What was heard since the last call.
    pub fn take(&mut self, now: f64) -> Vec<Heard> {
        match self {
            Self::Script(script) => script.take(now),
            #[cfg(windows)]
            Self::Windows(ear) => ear.take(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_device_of_the_page_is_told_from_the_others() {
        let there = [(0x046D, 0xC547), (0x1038, 0x1642)];
        let ours = |ids| Ours::among(Wanted(ids), &there);
        assert_eq!(ours(Some((0x1038, 0x1642))), Ours::These(0x1038, 0x1642));
        // Known by its cable, there by its receiver.
        assert_eq!(ours(Some((0x046D, 0xC098))), Ours::Maker(0x046D));
        assert_eq!(ours(Some((0x1532, 0x0099))), Ours::Any);
        assert_eq!(ours(None), Ours::Any);
        assert!(Ours::Maker(0x046D).is(Some((0x046D, 0xC547))));
        assert!(!Ours::Maker(0x046D).is(None) && Ours::Any.is(None));
    }
}
