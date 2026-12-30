//! The four profiles of a STREAK: read, backed up, written, put back.
//!
//! What a profile holds is kept as the keyboard sent it ([`ProfileImage`]): what Rigsapp does
//! not understand is backed up and left alone all the same.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::Deserialize;

use super::{Error, PROFILES, StreakDevice, command};
use crate::backup_file::{BackupIdentity, parse_hex, write_hex_block};
use crate::transport::Transport;

/// One profile, as the keyboard keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileImage {
    pub lighting: Vec<u8>,
    pub competition: Vec<u8>,
    /// What each key does, by its number ([`FN_LAYER`](super::keys::FN_LAYER) more: with Fn).
    pub keys: BTreeMap<u8, Vec<u8>>,
}

impl ProfileImage {
    /// Each property and its data.
    fn properties(&self) -> impl Iterator<Item = (u8, &[u8])> {
        let keys = self.keys.iter();
        [
            (command::LIGHTING, self.lighting.as_slice()),
            (command::COMPETITION, self.competition.as_slice()),
        ]
        .into_iter()
        .chain(keys.map(|(key, action)| (command::FIRST_KEY.saturating_add(*key), action.as_slice())))
    }
}

/// The four profiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memory(Vec<ProfileImage>);

impl Memory {
    pub fn new(profiles: Vec<ProfileImage>) -> Option<Self> {
        (profiles.len() == usize::from(PROFILES)).then_some(Self(profiles))
    }

    /// Profile `profile`, from 1.
    pub fn profile(&self, profile: u8) -> Option<&ProfileImage> {
        self.0.get(usize::from(profile).checked_sub(1)?)
    }
}

/// A backup file: which keyboard, and its four profiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryBackup {
    pub identity: BackupIdentity,
    pub memory: Memory,
}

/// The file as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackupText {
    device: String,
    usb_id: String,
    unit_id: Option<String>,
    firmware: Option<String>,
    created: String,
    profile: Vec<ProfileText>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileText {
    lighting: String,
    competition: String,
    keys: BTreeMap<String, String>,
}

impl MemoryBackup {
    pub fn to_text(&self) -> String {
        let mut text = String::from("# Backup of the four profiles of a keyboard, made by Rigsapp.\n");
        self.identity.write_toml(&mut text);
        for profile in &self.memory.0 {
            text.push_str("\n[[profile]]\n");
            write_hex_block(&mut text, "lighting", &profile.lighting);
            write_hex_block(&mut text, "competition", &profile.competition);
            text.push_str("[profile.keys]\n");
            for (key, action) in &profile.keys {
                let hex: Vec<String> = action.iter().map(|byte| format!("{byte:02X}")).collect();
                // `write!` into a `String` cannot fail.
                let _ = writeln!(text, "{key} = \"{}\"", hex.join(" "));
            }
        }
        text
    }

    pub fn from_text(text: &str) -> Result<Self, Error> {
        Self::parse(text).map_err(|error| Error::Backup(format!("this backup cannot be read: {error}")))
    }

    fn parse(text: &str) -> Result<Self, String> {
        let file: BackupText = toml::from_str(text).map_err(|error| error.to_string())?;
        let profiles: Result<Vec<ProfileImage>, String> = file
            .profile
            .into_iter()
            .map(|profile| {
                let keys = profile.keys.iter().map(|(key, action)| {
                    let key = key.parse().map_err(|_| format!("\"{key}\" is not a key"))?;
                    Ok((key, parse_hex(action)?))
                });
                Ok(ProfileImage {
                    lighting: parse_hex(&profile.lighting)?,
                    competition: parse_hex(&profile.competition)?,
                    keys: keys.collect::<Result<_, String>>()?,
                })
            })
            .collect();
        Ok(Self {
            identity: BackupIdentity::from_fields(
                file.device,
                &file.usb_id,
                file.unit_id,
                file.firmware,
                file.created,
            )?,
            memory: Memory::new(profiles?).ok_or_else(|| format!("it does not hold {PROFILES} profiles"))?,
        })
    }
}

impl<T: Transport> StreakDevice<T> {
    /// Reads profile `profile` (from 1); `keys`: the numbers of the keys to read, both alone
    /// and with Fn.
    pub fn read_profile(&mut self, profile: u8, keys: &[u8]) -> Result<ProfileImage, Error> {
        let lighting = self.property(profile, command::LIGHTING)?;
        let competition = self.property(profile, command::COMPETITION)?;
        let mut actions = BTreeMap::new();
        for layer in [0, super::keys::FN_LAYER] {
            for key in keys.iter().map(|key| key + layer) {
                match self.property(profile, command::FIRST_KEY.saturating_add(key)) {
                    Ok(action) => _ = actions.insert(key, action),
                    // One key without an answer does not hide the others; it is never written.
                    Err(Error::EmptyProperty { .. }) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(ProfileImage {
            lighting,
            competition,
            keys: actions,
        })
    }

    pub fn read_memory(&mut self, keys: &[u8]) -> Result<Memory, Error> {
        let profiles: Result<_, Error> = (1..=PROFILES).map(|profile| self.read_profile(profile, keys)).collect();
        Ok(Memory(profiles?))
    }

    /// **Writes** what differs between `image` and `before` (the profile, just read) in profile
    /// `profile`, then reads it back; a property that did not take has its old value back, and
    /// the write stops there. The profile in use stays the same, and shows the changes.
    /// Returns how many properties were written.
    ///
    /// `_backup` is the proof that the four profiles were saved first.
    pub fn write_profile(
        &mut self,
        profile: u8,
        image: &ProfileImage,
        before: &ProfileImage,
        _backup: &MemoryBackup,
    ) -> Result<usize, Error> {
        // Written in another form, it would mean something else.
        self.format()?;
        let active = self.active_profile()?;
        let old: BTreeMap<u8, &[u8]> = before.properties().collect();
        let mut written = 0;
        let mut outcome = Ok(());
        for (property, data) in image.properties() {
            // What was never read could not be put back.
            let Some(&old) = old.get(&property) else {
                continue;
            };
            if old == data || data.is_empty() {
                continue;
            }
            written += 1;
            outcome = self.write_and_check(profile, property, data, old);
            if outcome.is_err() {
                break;
            }
        }
        if written > 0 {
            // The keyboard takes a change into account when its profile is chosen again.
            self.use_profile(profile)?;
            if active != profile {
                self.use_profile(active)?;
            }
        }
        outcome.map(|()| written)
    }

    /// Puts profile `profile` back as `backup` has it. Returns how many properties were
    /// written.
    pub fn restore_profile(
        &mut self,
        profile: u8,
        original: &MemoryBackup,
        before: &ProfileImage,
        backup: &MemoryBackup,
    ) -> Result<usize, Error> {
        let image = original.memory.profile(profile).ok_or(Error::Blocked(command::SET))?;
        self.write_profile(profile, image, before, backup)
    }

    fn write_and_check(&mut self, profile: u8, property: u8, data: &[u8], old: &[u8]) -> Result<(), Error> {
        self.set_property(profile, property, data)?;
        // The keyboard may send zeros after what it keeps.
        if self.property(profile, property)?.starts_with(data) {
            return Ok(());
        }
        self.set_property(profile, property, old)?;
        Err(Error::NotTaken(property))
    }
}

#[cfg(test)]
mod tests {
    use super::super::keys::{FN_LAYER, KeyAction, Stroke};
    use super::*;
    use crate::fake::SimulatedStreak;

    const KEYS: [u8; 4] = [0, 46, 61, 85];

    fn backup(streak: &mut StreakDevice<SimulatedStreak>) -> MemoryBackup {
        MemoryBackup {
            identity: BackupIdentity {
                device: "Fnatic miniSTREAK".to_owned(),
                vendor_id: 0x2F0E,
                product_id: 0x0102,
                unit_id: None,
                firmware: None,
                created: "today".to_owned(),
            },
            memory: streak.read_memory(&KEYS).unwrap(),
        }
    }

    /// A macro longer than a packet.
    fn long() -> KeyAction {
        let stroke = |index: u16| Stroke {
            key: 46,
            down: index % 2 == 0,
            after_ms: index,
        };
        KeyAction::Macro((0..60).map(stroke).collect())
    }

    #[test]
    fn a_profile_is_read_changed_and_put_back() {
        for mut streak in [SimulatedStreak::mini(), SimulatedStreak::second()].map(StreakDevice::new) {
            let backup = backup(&mut streak);
            assert_eq!(MemoryBackup::from_text(&backup.to_text()).unwrap(), backup);
            let before = streak.read_profile(3, &KEYS).unwrap();
            assert_eq!(before.keys.len(), 8);
            let mut image = before.clone();
            image.keys.insert(85, long().to_bytes());
            image.keys.insert(46 + FN_LAYER, KeyAction::Key(0).to_bytes());
            // Never read: not written.
            image.keys.insert(12, KeyAction::Key(0).to_bytes());
            assert_eq!(streak.write_profile(3, &image, &before, &backup).unwrap(), 2);
            image.keys.remove(&12);
            assert_eq!(streak.read_profile(3, &KEYS).unwrap(), image);
            assert_eq!(streak.transport().active, 1, "the profile in use stays");
            for other in [1, 2, 4] {
                let now = streak.read_profile(other, &KEYS).unwrap();
                assert_eq!(Some(&now), backup.memory.profile(other));
            }
            assert_eq!(streak.write_profile(3, &image, &image, &backup).unwrap(), 0);
            assert_eq!(streak.restore_profile(3, &backup, &image, &backup).unwrap(), 2);
            assert_eq!(streak.read_memory(&KEYS).unwrap(), backup.memory);
            assert!(streak.transport().unknown.is_empty());
        }
    }

    #[test]
    fn a_change_that_does_not_take_is_undone_and_said() {
        let mut streak = StreakDevice::new(SimulatedStreak::mini());
        let backup = backup(&mut streak);
        let before = streak.read_profile(1, &KEYS).unwrap();
        let mut image = before.clone();
        image.keys.insert(0, KeyAction::Key(46).to_bytes());
        streak.transport_mut().garbles = true;
        let refused = streak.write_profile(1, &image, &before, &backup);
        assert!(matches!(refused, Err(Error::NotTaken(0x0A))), "{refused:?}");
        assert_eq!(streak.read_profile(1, &KEYS).unwrap(), before);
    }

    #[test]
    fn nothing_is_written_for_a_firmware_nobody_described() {
        let mut keyboard = SimulatedStreak::mini();
        keyboard.version = [0, 0, 0, 3];
        let mut streak = StreakDevice::new(keyboard);
        let backup = backup(&mut streak);
        let before = streak.read_profile(1, &KEYS).unwrap();
        let mut image = before.clone();
        image.lighting = vec![6, 1, 0, 0, 0, 9];
        let refused = streak.write_profile(1, &image, &before, &backup);
        assert!(matches!(refused, Err(Error::UnknownFirmware(3))), "{refused:?}");
        assert_eq!(streak.read_memory(&KEYS).unwrap(), backup.memory);
    }

    #[test]
    fn a_key_the_keyboard_says_nothing_about_does_not_hide_the_others() {
        let mut keyboard = SimulatedStreak::second();
        keyboard.profiles[0].insert(0x0A + 46, Vec::new());
        let mut streak = StreakDevice::new(keyboard);
        let read = streak.read_profile(1, &KEYS).unwrap();
        assert_eq!((read.keys.len(), read.keys.get(&46)), (7, None));
        streak.transport_mut().profiles[0].insert(0x02, Vec::new());
        let refused = streak.read_profile(1, &KEYS);
        assert!(
            matches!(
                refused,
                Err(Error::EmptyProperty {
                    profile: 1,
                    property: 2
                })
            ),
            "{refused:?}"
        );
    }

    #[test]
    fn a_damaged_backup_is_refused() {
        let mut streak = StreakDevice::new(SimulatedStreak::mini());
        let text = backup(&mut streak).to_text();
        assert!(MemoryBackup::from_text(&text.replacen("46 = \"01\"", "46 = \"0\"", 1)).is_err());
        let short = text.rfind("\n[[profile]]").unwrap();
        assert!(MemoryBackup::from_text(&text[..short]).is_err());
    }
}
