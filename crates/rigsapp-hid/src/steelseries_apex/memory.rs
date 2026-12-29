//! The five profiles in the keyboard's memory: read, backed up, written.
//!
//! ```text
//! feature 83 01 80+n size:2 offset:4   then the feature report read back: 83 error data…
//! output  02 01 80+n                   erases profile n; an input report comes once it is done
//! feature 03 01 80+n size:2 offset:4 data
//! output  B1 n                         the keyboard checks what it was given
//! output  B2 n                         the keyboard uses profile n (its RAM only)
//! ```
//!
//! Writing erases the whole profile first: [`ApexDevice::write_profile`] asks for a backup of
//! the memory, checks that the profile still is what the backup says, reads everything back,
//! and puts the old profile back when the new one did not take.

use std::fmt::Write as _;
use std::thread;
use std::time::Duration;

use serde::Deserialize;

use super::onboard::{self, IMAGE_LEN, ImageError, PROFILES, ProfileImage};
use super::{Access, ApexDevice, Error, Kind, turn};
use crate::backup_file::{BackupIdentity, parse_hex, quoted, write_hex_block};
use crate::transport::Transport;

/// Bytes of a profile in one report.
const CHUNK: usize = 500;
/// Between two parts of a profile: the keyboard writes its memory meanwhile.
const WRITE_PACE: Duration = Duration::from_millis(15);
const ERASE_TIMEOUT: Duration = Duration::from_secs(6);
/// After erasing. A 2023 lost what came in the first tenth of a second, though it had answered;
/// waiting this long, others wrote it whole (keyboard-protocol, see `boards`).
const AFTER_ERASE: Duration = Duration::from_secs(1);

/// How many more times a profile that looks damaged is read.
const REREADS: usize = 3;

const FORMAT_VERSION: u32 = 1;
const FAMILY: &str = "steelseries-apex";

/// The five profiles as the keyboard gave them: bytes, so that one it keeps damaged, or in a
/// format Rigsapp does not know, is backed up all the same.
#[derive(Clone, PartialEq, Eq)]
pub struct Memory(Vec<Vec<u8>>);

impl std::fmt::Debug for Memory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.profiles()).finish()
    }
}

impl Memory {
    /// `None`: not five profiles of the right length.
    pub fn new(profiles: Vec<Vec<u8>>) -> Option<Self> {
        let whole = profiles.len() == usize::from(PROFILES) && profiles.iter().all(|bytes| bytes.len() == IMAGE_LEN);
        whole.then_some(Self(profiles))
    }

    /// The bytes of profile `profile` (0 to 4).
    pub fn bytes(&self, profile: u8) -> Option<&[u8]> {
        self.0.get(usize::from(profile)).map(Vec::as_slice)
    }

    /// Each profile, or why it cannot be used.
    pub fn profiles(&self) -> impl Iterator<Item = Result<ProfileImage, ImageError>> {
        self.0.iter().map(|bytes| ProfileImage::new(bytes.clone()))
    }
}

/// A backup of the memory: which keyboard it comes from, and what it held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryBackup {
    pub identity: BackupIdentity,
    pub memory: Memory,
}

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
    profile: Vec<BackupProfile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackupProfile {
    bytes: String,
}

impl MemoryBackup {
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        // `write!` into a `String` cannot fail: the results are deliberately ignored.
        let _ = writeln!(text, "# Rigsapp backup of the five profiles of a keyboard's memory.");
        let _ = writeln!(text, "format = {FORMAT_VERSION}");
        let _ = writeln!(text, "family = {}", quoted(FAMILY));
        self.identity.write_toml(&mut text);
        for (bytes, image) in self.memory.0.iter().zip(self.memory.profiles()) {
            let name = image.map_or_else(|error| format!("unusable: {error}"), |image| quoted(&image.name()));
            let _ = writeln!(text, "\n# {name}\n[[profile]]");
            write_hex_block(&mut text, "bytes", bytes);
        }
        text
    }

    pub fn from_text(text: &str) -> Result<Self, Error> {
        let format = |what: String| Error::Format(what);
        let file: BackupFile =
            toml::from_str(text).map_err(|error| format(format!("not a Rigsapp keyboard backup: {error}")))?;
        if file.format != FORMAT_VERSION || file.family != FAMILY {
            return Err(format(format!(
                "backup of a \"{}\" device in format {}, not \"{FAMILY}\" in format {FORMAT_VERSION}",
                file.family, file.format
            )));
        }
        let profiles = file.profile.iter().map(|profile| parse_hex(&profile.bytes));
        let profiles = profiles.collect::<Result<_, _>>().map_err(format)?;
        Ok(Self {
            identity: BackupIdentity::from_fields(file.device, &file.usb_id, file.unit_id, file.firmware, file.created)
                .map_err(format)?,
            memory: Memory::new(profiles).ok_or_else(|| format("the backup is not whole".to_owned()))?,
        })
    }
}

impl<T: Transport> ApexDevice<T> {
    /// Reads profile `profile` (0 to 4) from the keyboard's memory.
    pub fn read_profile(&mut self, profile: u8) -> Result<ProfileImage, Error> {
        Ok(ProfileImage::new(self.read_profile_bytes(profile)?)?)
    }

    /// Only the name of profile `profile` (0 to 4): quicker than the whole. Damaged or in another
    /// format, a profile gives whatever is there.
    pub fn read_profile_name(&mut self, profile: u8) -> Result<String, Error> {
        Ok(onboard::name_in(&self.read_part(profile, 0, onboard::NAME_END)?))
    }

    /// The keys that play a macro in profile `profile` (0 to 4): quicker than the whole.
    pub fn read_macro_keys(&mut self, profile: u8) -> Result<Vec<u8>, Error> {
        let actions = self.read_part(profile, onboard::ACTIONS.start, onboard::ACTIONS.len())?;
        Ok(onboard::macro_keys_in(&actions))
    }

    /// Reads the five profiles, usable or not.
    pub fn read_memory(&mut self) -> Result<Memory, Error> {
        let profiles = (0..PROFILES).map(|profile| self.read_profile_bytes(profile));
        Ok(Memory(profiles.collect::<Result<_, _>>()?))
    }

    /// A part does not say which one it is: one mistaken for another shows in the checksum. A
    /// profile that looks damaged is therefore read until it comes twice the same.
    fn read_profile_bytes(&mut self, profile: u8) -> Result<Vec<u8>, Error> {
        let mut bytes = self.read_parts(profile)?;
        for _ in 0..REREADS {
            if ProfileImage::new(bytes.clone()).is_ok() {
                break;
            }
            let again = self.read_parts(profile)?;
            if again == bytes {
                break;
            }
            bytes = again;
        }
        Ok(bytes)
    }

    fn read_parts(&mut self, profile: u8) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::with_capacity(IMAGE_LEN);
        while bytes.len() < IMAGE_LEN {
            let size = CHUNK.min(IMAGE_LEN - bytes.len());
            bytes.extend(self.read_part(profile, bytes.len(), size)?);
        }
        Ok(bytes)
    }

    fn read_part(&mut self, profile: u8, offset: usize, size: usize) -> Result<Vec<u8>, Error> {
        // A 2023 was seen to answer FF instead of 0 for the end of a profile.
        let end = offset + size == IMAGE_LEN;
        self.exchange(&place(0x83, profile, offset, size), |reply| match reply {
            [0x83, status, data @ ..] if data.len() >= size && (*status == 0 || (*status == 0xFF && end)) => {
                Some(data[..size].to_vec())
            }
            _ => None,
        })
    }

    /// Writes `image` over profile `profile` (0 to 4), which `backup` holds. `false`: it already
    /// was so, nothing was written. A damaged profile is not written over: see
    /// [`Self::restore_profile`].
    ///
    /// The keyboard's memory wears out and is erased first: once per change the user wants
    /// kept, never for a preview. Nothing else is sent to it meanwhile, not even by another
    /// Rigsapp program: the lighting and the screen wait.
    pub fn write_profile(&mut self, profile: u8, image: &ProfileImage, backup: &MemoryBackup) -> Result<bool, Error> {
        let _turn = turn::take()?;
        let current = self.read_profile(profile)?;
        if backup.memory.bytes(profile) != Some(current.as_bytes()) {
            return Err(Error::StaleBackup);
        }
        if *image == current {
            return Ok(false);
        }
        let written = self.write_and_check(profile, image);
        if let Err(error) = written {
            // The profile may be erased: the old one goes back, then the failure is told.
            return Err(match self.write_and_check(profile, &current) {
                Ok(()) => Error::NotWritten(error.to_string()),
                Err(_) => Error::Damaged(profile, error.to_string()),
            });
        }
        Ok(true)
    }

    /// Puts profile `profile` (0 to 4) of a backup back over whatever the keyboard holds there,
    /// damaged or not. A profile that was damaged when the backup was taken is refused.
    pub fn restore_profile(&mut self, profile: u8, backup: &MemoryBackup) -> Result<bool, Error> {
        let bytes = backup.memory.bytes(profile).ok_or(Error::StaleBackup)?;
        let image = ProfileImage::new(bytes.to_vec())?;
        let _turn = turn::take()?;
        if self.read_profile_bytes(profile)? == bytes {
            return Ok(false);
        }
        self.write_and_check(profile, &image)
            .map_err(|error| Error::Damaged(profile, error.to_string()))?;
        Ok(true)
    }

    fn write_and_check(&mut self, profile: u8, image: &ProfileImage) -> Result<(), Error> {
        self.request_with(&[0x02, 0x01, 0x80 + profile], ERASE_TIMEOUT, Access::Flash)?;
        if !self.pace.is_zero() {
            thread::sleep(AFTER_ERASE);
        }
        for (index, data) in image.as_bytes().chunks(CHUNK).enumerate() {
            let mut report = place(0x03, profile, index * CHUNK, data.len());
            report.extend(data);
            self.command_as(Kind::Feature, &report, &[Access::Flash])?;
            if !self.pace.is_zero() {
                thread::sleep(WRITE_PACE);
            }
        }
        self.request_with(&[0xB1, profile], ERASE_TIMEOUT, Access::Flash)?;
        if self.read_profile(profile)? == *image {
            Ok(())
        } else {
            Err(Error::NotWritten("the keyboard gives back something else".to_owned()))
        }
    }

    /// The keyboard uses profile `profile` (0 to 4) from now on: everything set in its RAM is
    /// replaced.
    pub fn use_profile(&mut self, profile: u8) -> Result<(), Error> {
        self.command(Kind::Output, &[0xB2, profile])
    }
}

/// The start of a report about a part of a profile.
fn place(command: u8, profile: u8, offset: usize, size: usize) -> Vec<u8> {
    let mut report = vec![command, 0x01, 0x80 + profile];
    report.extend((size as u16).to_le_bytes());
    report.extend((offset as u32).to_le_bytes());
    report
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::color::Rgb;
    use crate::fake::{SharedApex, SimulatedApex};
    use crate::key_colours::KeyColours;
    use crate::steelseries_apex::keys;
    use crate::steelseries_apex::{Action, Layer};

    fn identity() -> BackupIdentity {
        BackupIdentity {
            device: "SteelSeries Apex Pro TKL Gen 3".to_owned(),
            vendor_id: 0x1038,
            product_id: 0x1642,
            unit_id: None,
            firmware: Some("1.19.7".to_owned()),
            created: "2026-12-22 20:00:00 UTC".to_owned(),
        }
    }

    fn backup(apex: &mut ApexDevice<SimulatedApex>) -> MemoryBackup {
        MemoryBackup {
            identity: identity(),
            memory: apex.read_memory().unwrap(),
        }
    }

    #[test]
    fn a_profile_is_read_changed_and_checked() {
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses();
        let before = apex.read_profile(1).unwrap();
        assert_eq!(before.name(), "Config 2");
        let kept = backup(&mut apex);
        assert_eq!(MemoryBackup::from_text(&kept.to_text()).unwrap(), kept);

        assert!(!apex.write_profile(1, &before, &kept).unwrap(), "nothing to write");
        assert_eq!(apex.transport().erased, 0);
        let mut image = before.clone();
        image.set_actions(Layer::Normal, &[(0x39, Action::Nothing)].into());
        assert!(apex.write_profile(1, &image, &kept).unwrap());
        assert_eq!(apex.read_profile(1).unwrap(), image);
        assert_eq!(apex.transport().erased, 1);
        assert_eq!(apex.read_profile(0).unwrap().name(), "Config 1", "the others stay");
        // The backup is no longer what the keyboard holds.
        assert!(matches!(apex.write_profile(1, &before, &kept), Err(Error::StaleBackup)));
        assert!(apex.restore_profile(1, &kept).unwrap());
        assert_eq!(apex.read_profile(1).unwrap(), before);
        assert!(apex.transport().unknown.is_empty());
        assert_eq!(keys::adjustable().count(), 68);
    }

    /// Sends pictures of the lighting without a pause while `work` runs, as a program playing an
    /// effect does; returns what `work` gives.
    fn while_lit<R>(
        keyboard: &SharedApex,
        send: impl Fn(&mut ApexDevice<SharedApex>) + Sync,
        work: impl FnOnce(&mut ApexDevice<SharedApex>) -> R,
    ) -> R {
        let device = || ApexDevice::new(keyboard.clone()).without_pauses();
        /// Also when `work` fails: the other thread would play for ever.
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let done = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                let mut lighting = device();
                while !done.load(Ordering::Relaxed) {
                    send(&mut lighting);
                    thread::yield_now();
                }
            });
            let _stop = Stop(&done);
            while keyboard.get().frames_shown == 0 {
                thread::yield_now();
            }
            work(&mut device())
        })
    }

    #[test]
    fn the_memory_is_read_and_written_while_an_effect_plays() {
        let keyboard = SharedApex::new(SimulatedApex::tkl_gen3());
        let before = ApexDevice::new(keyboard.clone())
            .without_pauses()
            .read_memory()
            .unwrap();

        // Out of turn, its pictures take the place of the answers.
        let mut picture = vec![0; 645];
        picture[1..7].copy_from_slice(&[0x40, 1, 0x04, 1, 2, 3]);
        let mut direct = vec![0; 65];
        direct[1] = 0x4B;
        let out_of_turn = |lighting: &mut ApexDevice<SharedApex>| {
            lighting.transport_mut().write(&direct).unwrap();
            lighting.transport_mut().send_feature(&picture).unwrap();
        };
        let lost = while_lit(&keyboard, out_of_turn, |apex| {
            (0..100).find_map(|_| apex.read_memory().err())
        });
        assert!(matches!(lost, Some(Error::Timeout(0x83))), "{lost:?}");
        let lost = while_lit(&keyboard, out_of_turn, |apex| {
            (0..100_000).find_map(|_| apex.request_with(&[0x90], Duration::ZERO, Access::Read).err())
        });
        assert!(matches!(lost, Some(Error::Timeout(0x90))), "{lost:?}");

        // In turn, everything is read, and nothing comes in the middle of a write.
        let colours = KeyColours::uniform(Rgb::new(1, 2, 3));
        let in_turn = |lighting: &mut ApexDevice<SharedApex>| lighting.show(&colours, 3).unwrap();
        keyboard.get().frames_shown = 0;
        while_lit(&keyboard, in_turn, |apex| {
            for _ in 0..20 {
                assert_eq!(apex.read_memory().unwrap(), before);
            }
            // Asked once each time: none is lost.
            for _ in 0..1_000 {
                apex.request_with(&[0x90], Duration::ZERO, Access::Read).unwrap();
            }
            let kept = MemoryBackup {
                identity: identity(),
                memory: before.clone(),
            };
            let mut image = apex.read_profile(4).unwrap();
            image.set_name("New");
            assert!(apex.write_profile(4, &image, &kept).unwrap());
            assert_eq!(apex.read_profile(4).unwrap(), image);
            assert!(apex.restore_profile(4, &kept).unwrap());
            assert_eq!(apex.read_memory().unwrap(), before);
        });
        let keyboard = keyboard.get();
        assert_eq!((keyboard.erased, keyboard.disturbed), (2, 0));
        assert!(keyboard.unknown.is_empty());
    }

    #[test]
    fn a_write_that_fails_puts_the_old_profile_back() {
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses();
        let before = apex.read_profile(0).unwrap();
        let kept = backup(&mut apex);
        let mut image = before.clone();
        image.set_name("New");
        // The keyboard loses one part.
        apex.transport_mut().lose_part = Some(3);
        let error = apex.write_profile(0, &image, &kept).unwrap_err();
        assert!(matches!(error, Error::NotWritten(_)), "{error}");
        assert_eq!(apex.read_profile(0).unwrap(), before);
    }

    #[test]
    fn a_damaged_profile_is_backed_up_and_only_restored() {
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3()).without_pauses();
        let good = backup(&mut apex);
        apex.transport_mut().profiles[4][100] ^= 1;
        let damaged = backup(&mut apex);
        assert_eq!(MemoryBackup::from_text(&damaged.to_text()).unwrap(), damaged);
        assert_eq!(damaged.memory.profiles().filter(Result::is_err).count(), 1);

        let image = apex.read_profile(3).unwrap();
        assert!(apex.write_profile(4, &image, &damaged).is_err());
        assert!(apex.restore_profile(4, &damaged).is_err());
        assert_eq!(apex.transport().erased, 0);
        assert!(apex.restore_profile(4, &good).unwrap());
        assert_eq!(apex.read_memory().unwrap(), good.memory);
    }
}
