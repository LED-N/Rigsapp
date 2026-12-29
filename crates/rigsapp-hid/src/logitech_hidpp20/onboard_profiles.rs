//! Onboard Profiles (0x8100): profile state and access to the onboard memory.
//!
//! Only the functions below are in the allow-list of `mod.rs`. setCurrentProfile and
//! setCurrentDpiIndex do what the profile and DPI buttons do (live state, valid in onboard
//! mode only). The memory writes (0x6-0x8) are only sent by [`Hidpp20Device::write_sector`],
//! after its safety checks. The others (0x1 setOnboardMode, undocumented 0x9 and 0xA) are
//! refused (principle 5).
//!
//! The formats of the memory itself (sectors, profiles, CRC) are in the `onboard` module.

use std::fmt;
use std::time::Duration;

use super::error::Error;
use super::onboard::{OnboardBackup, OnboardMemory, Sector, SectorData, sector_crc_ok};
use super::report::{Message, ReportKind};
use super::{Access, Hidpp20Device, access_of, feature};
use crate::transport::Transport;

pub(crate) const GET_DESCRIPTION: u8 = 0x0;
pub(crate) const GET_MODE: u8 = 0x2;
pub(crate) const SET_CURRENT_PROFILE: u8 = 0x3;
pub(crate) const GET_CURRENT_PROFILE: u8 = 0x4;
pub(crate) const MEMORY_READ: u8 = 0x5;
pub(crate) const MEMORY_ADDR_WRITE: u8 = 0x6;
pub(crate) const MEMORY_WRITE: u8 = 0x7;
pub(crate) const MEMORY_WRITE_END: u8 = 0x8;
pub(crate) const GET_CURRENT_DPI_INDEX: u8 = 0xB;
pub(crate) const SET_CURRENT_DPI_INDEX: u8 = 0xC;

/// DPI slots of a profile (indices 0 to 4).
const DPI_SLOTS: u8 = 5;

/// `memoryRead` returns 16 bytes; reading past `sector_size - 16` is refused by the device.
const READ_CHUNK: u16 = 16;
/// `memoryWrite` carries 16 bytes.
const WRITE_CHUNK: u16 = 16;
/// Flash writes may take longer than a plain request.
const FLASH_TIMEOUT: Duration = Duration::from_secs(3);

/// Who drives the device's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardMode {
    /// The device applies the active profile stored in its internal memory.
    Onboard,
    /// Host software drives the settings (G HUB's "software" mode).
    Host,
    Other(u8),
}

impl From<u8> for OnboardMode {
    fn from(value: u8) -> Self {
        match value {
            1 => Self::Onboard,
            2 => Self::Host,
            other => Self::Other(other),
        }
    }
}

/// Layout of the device's profile memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnboardDescription {
    pub memory_model: u8,
    pub profile_format: u8,
    pub macro_format: u8,
    pub profile_count: u8,
    pub profile_count_oob: u8,
    pub button_count: u8,
    pub sector_count: u8,
    pub sector_size: u16,
    /// Bits 0-1 = 2: the device has G-shift; bits 2-3 = 2: it has DPI shift.
    pub mechanical_layout: u8,
    /// Bits 0-2: 1 corded, 2 wireless, 4 both.
    pub connector: u8,
}

impl OnboardDescription {
    pub const fn has_g_shift(&self) -> bool {
        self.mechanical_layout & 0x03 == 0x02
    }

    pub const fn has_dpi_shift(&self) -> bool {
        (self.mechanical_layout >> 2) & 0x03 == 0x02
    }
}

/// What [`Hidpp20Device::write_sector`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    /// The sector already held these bytes: nothing was written (no flash wear).
    Unchanged,
    /// The sector was written, then read back identical.
    Written,
}

/// Reference to a profile: its number in the low byte, its memory area in the high byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProfileRef(u16);

impl ProfileRef {
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Profile number, starting at 1.
    pub const fn number(self) -> u8 {
        self.0.to_be_bytes()[1]
    }

    /// The sector holding this profile: the reference uses the same encoding.
    pub const fn sector(self) -> Sector {
        Sector::from_raw(self.0)
    }
}

impl fmt::Display for ProfileRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 >> 8 == 0 {
            write!(f, "{}", self.number())
        } else {
            // Not a regular user profile (e.g. a factory profile): show the raw reference.
            write!(f, "{} (reference 0x{:04X})", self.number(), self.0)
        }
    }
}

impl<T: Transport> Hidpp20Device<T> {
    pub fn onboard_description(&mut self) -> Result<OnboardDescription, Error> {
        let reply = self.call(feature::ONBOARD_PROFILES, GET_DESCRIPTION, &[])?;
        let params = reply.params();
        Ok(OnboardDescription {
            memory_model: params[0],
            profile_format: params[1],
            macro_format: params[2],
            profile_count: params[3],
            profile_count_oob: params[4],
            button_count: params[5],
            sector_count: params[6],
            sector_size: reply.u16_at(7),
            mechanical_layout: params[9],
            connector: params[10],
        })
    }

    pub fn onboard_mode(&mut self) -> Result<OnboardMode, Error> {
        Ok(self.call(feature::ONBOARD_PROFILES, GET_MODE, &[])?.params()[0].into())
    }

    pub fn onboard_current_profile(&mut self) -> Result<ProfileRef, Error> {
        Ok(ProfileRef(
            self.call(feature::ONBOARD_PROFILES, GET_CURRENT_PROFILE, &[])?
                .u16_at(0),
        ))
    }

    /// Index of the active DPI slot of the active profile (meaningful in onboard mode).
    pub fn onboard_current_dpi_index(&mut self) -> Result<u8, Error> {
        Ok(self
            .call(feature::ONBOARD_PROFILES, GET_CURRENT_DPI_INDEX, &[])?
            .params()[0])
    }

    /// Activates the profile stored in `sector`, as the profile button would. Only user
    /// profiles (writable pages 1 to `profile_count`) are accepted.
    pub fn set_onboard_current_profile(&mut self, sector: Sector) -> Result<(), Error> {
        let count = self.onboard_description()?.profile_count;
        if sector.is_rom() || !(1..=count).contains(&sector.page()) {
            return Err(Error::Refused(format!(
                "sector {sector} is not one of the {count} user profiles"
            )));
        }
        let [memory_type, page] = sector.raw().to_be_bytes();
        self.call(feature::ONBOARD_PROFILES, SET_CURRENT_PROFILE, &[memory_type, page])?;
        Ok(())
    }

    /// Selects DPI slot `index` (0-based) of the active profile, as the DPI buttons would.
    pub fn set_onboard_current_dpi_index(&mut self, index: u8) -> Result<(), Error> {
        if index >= DPI_SLOTS {
            return Err(Error::Refused(format!("there is no DPI slot {index} (slots 0 to 4)")));
        }
        self.call(feature::ONBOARD_PROFILES, SET_CURRENT_DPI_INDEX, &[index])?;
        Ok(())
    }

    /// Reads the 16 bytes at `offset` in `sector`.
    pub fn memory_read(&mut self, sector: Sector, offset: u16) -> Result<[u8; 16], Error> {
        let [memory_type, page] = sector.raw().to_be_bytes();
        let [high, low] = offset.to_be_bytes();
        let reply = self.call(feature::ONBOARD_PROFILES, MEMORY_READ, &[memory_type, page, high, low])?;
        // A short reply would only carry 3 of the 16 bytes.
        if reply.kind() != ReportKind::Long {
            return Err(Error::Malformed("memory read answered with a short report"));
        }
        Ok(*reply.params())
    }

    /// Reads a whole sector of `sector_size` bytes (CRC included), 16 bytes at a time.
    ///
    /// When the size is not a multiple of 16, the last read starts at `sector_size - 16` and
    /// only its unread tail is kept: the device refuses reads that would cross the end.
    pub fn read_sector(&mut self, sector: Sector, sector_size: u16) -> Result<Vec<u8>, Error> {
        if sector_size < READ_CHUNK {
            return Err(Error::Malformed("sector smaller than one memory read"));
        }
        let mut data = Vec::with_capacity(usize::from(sector_size));
        let mut offset = 0;
        while offset < sector_size {
            let start = offset.min(sector_size - READ_CHUNK);
            let chunk = self.memory_read(sector, start)?;
            data.extend_from_slice(&chunk[usize::from(offset - start)..]);
            offset = start + READ_CHUNK;
        }
        Ok(data)
    }

    /// Reads the whole onboard memory: every writable sector, then the ROM directory and
    /// factory profiles. A writable sector that cannot be read is an error (a backup must be
    /// complete); unreadable ROM sectors are skipped, they are only kept for reference.
    pub fn read_onboard_memory(&mut self) -> Result<OnboardMemory, Error> {
        let description = self.onboard_description()?;
        let size = description.sector_size;
        let mut sectors = Vec::new();
        for page in 0..description.sector_count {
            let sector = Sector::writable(page);
            let bytes = self.read_sector(sector, size)?;
            sectors.push(SectorData { sector, bytes });
        }
        for page in 0..=description.profile_count_oob {
            let sector = Sector::rom(page);
            if let Ok(bytes) = self.read_sector(sector, size) {
                sectors.push(SectorData { sector, bytes });
            }
        }
        Ok(OnboardMemory { description, sectors })
    }

    /// Writes one whole sector of the onboard memory: the only way Rigsapp writes to flash.
    ///
    /// Checked before anything is written:
    /// - writable memory only (never the ROM), page below `sector_count`;
    /// - exactly `sector_size` bytes, ending with a valid CRC;
    /// - `backup` is a complete backup of this kind of device. Asking for it is the point:
    ///   the caller cannot write without having saved the memory first;
    /// - identical content is not written again (flash wears out with each write).
    ///
    /// The sector is then read back and compared with what was sent.
    pub fn write_sector(
        &mut self,
        sector: Sector,
        bytes: &[u8],
        backup: &OnboardBackup,
    ) -> Result<WriteOutcome, Error> {
        let description = self.onboard_description()?;
        let size = description.sector_size;
        if sector.is_rom() || sector.page() >= description.sector_count {
            return Err(Error::Refused(format!(
                "sector {sector} is not in the writable memory ({} pages)",
                description.sector_count
            )));
        }
        if bytes.len() != usize::from(size) {
            return Err(Error::Refused(format!(
                "sector {sector} needs {size} bytes, got {}",
                bytes.len()
            )));
        }
        if !sector_crc_ok(bytes) {
            return Err(Error::Refused(format!("the data for sector {sector} has a wrong CRC")));
        }
        if backup.memory.description != description {
            return Err(Error::Refused(
                "the backup does not come from this kind of device (different memory layout)".to_owned(),
            ));
        }
        if let Some(page) =
            (0..description.sector_count).find(|&page| backup.memory.sector(Sector::writable(page)).is_none())
        {
            return Err(Error::Refused(format!(
                "the backup lacks sector {}",
                Sector::writable(page)
            )));
        }
        if self.read_sector(sector, size)? == bytes {
            return Ok(WriteOutcome::Unchanged);
        }

        let [memory_type, page] = sector.raw().to_be_bytes();
        let [size_high, size_low] = size.to_be_bytes();
        self.flash_call(MEMORY_ADDR_WRITE, &[memory_type, page, 0, 0, size_high, size_low])?;
        // A sector of 255 bytes ends with a chunk of 15: the request fills it up with a zero,
        // beyond the length just announced, which the device leaves out.
        for chunk in bytes.chunks(usize::from(WRITE_CHUNK)) {
            self.flash_call(MEMORY_WRITE, chunk)?;
        }
        self.flash_call(MEMORY_WRITE_END, &[])?;

        if self.read_sector(sector, size)? != bytes {
            return Err(Error::WriteMismatch(sector));
        }
        Ok(WriteOutcome::Written)
    }

    /// Sends a flash-write function of 0x8100. Private to this module, so that only
    /// `write_sector` can reach it; `call` refuses these functions.
    fn flash_call(&mut self, function: u8, params: &[u8]) -> Result<Message, Error> {
        let feature_id = feature::ONBOARD_PROFILES;
        if access_of(feature_id, function) != Some(Access::Flash) {
            return Err(Error::Blocked { feature_id, function });
        }
        let index = self
            .feature_index(feature_id)?
            .ok_or(Error::FeatureNotSupported(feature_id))?;
        let saved = self.timeout;
        self.timeout = saved.max(FLASH_TIMEOUT);
        let reply = self.request(index, function, params);
        self.timeout = saved;
        reply
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport, fsw, long, short};

    #[test]
    fn reads_the_onboard_state() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8100, 0x0C)
            .expect_call(0x0C, 2, &[], &[0x01])
            .expect_call(0x0C, 4, &[], &[0x00, 0x02])
            .expect_call(0x0C, 0xB, &[], &[0x01])
            .expect_call(0x0C, 0, &[], &[0x01, 0x01, 0x01, 0x05, 0x00, 0x0B, 0x10, 0x00, 0xFF]);
        let mut device = Hidpp20Device::new(fake, DEVICE);

        assert_eq!(device.onboard_mode().unwrap(), OnboardMode::Onboard);
        let profile = device.onboard_current_profile().unwrap();
        assert_eq!((profile.number(), profile.to_string()), (2, "2".to_owned()));
        assert_eq!(device.onboard_current_dpi_index().unwrap(), 1);
        let description = device.onboard_description().unwrap();
        assert_eq!(description.profile_count, 5);
        assert_eq!(description.button_count, 11);
        assert_eq!(description.sector_size, 255);
        device.transport.assert_script_done();
    }

    #[test]
    fn decodes_modes_and_profile_references() {
        assert_eq!(OnboardMode::from(2), OnboardMode::Host);
        assert_eq!(OnboardMode::from(7), OnboardMode::Other(7));
        assert_eq!(ProfileRef(0x0101).to_string(), "1 (reference 0x0101)");
    }

    /// 16 bytes counting up from `start`, as a memoryRead reply.
    fn counting(start: u8) -> Vec<u8> {
        (start..start + 16).collect()
    }

    #[test]
    fn reads_a_sector_whose_size_is_not_a_multiple_of_16() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8100, 0x0C)
            .expect_call(0x0C, 5, &[0x00, 0x02, 0x00, 0x00], &counting(0))
            .expect_call(0x0C, 5, &[0x00, 0x02, 0x00, 0x10], &counting(16))
            // 40 bytes: the last read starts at 24 and only bytes 32..40 are new.
            .expect_call(0x0C, 5, &[0x00, 0x02, 0x00, 0x18], &counting(24));
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let sector = device.read_sector(Sector::writable(2), 40).unwrap();
        assert_eq!(sector, (0..40).collect::<Vec<u8>>());
        device.transport.assert_script_done();
    }

    #[test]
    fn reads_rom_sectors_and_refuses_short_replies() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8100, 0x0C)
            .expect_call(0x0C, 5, &[0x01, 0x03, 0x00, 0x20], &counting(0))
            .expect(
                long(0x0C, fsw(5), &[0x00, 0x01, 0x00, 0x00]),
                vec![short(0x0C, fsw(5), &[1, 2, 3])],
            );
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.memory_read(Sector::rom(3), 0x20).unwrap().to_vec(), counting(0));
        assert!(matches!(
            device.memory_read(Sector::writable(1), 0),
            Err(Error::Malformed(_))
        ));
        assert!(device.read_sector(Sector::writable(1), 8).is_err());
    }

    /// getDescription of the G502 HERO: 5 profiles, 11 buttons, 16 sectors of 256 bytes.
    const G502_DESCRIPTION: [u8; 11] = [0x01, 0x02, 0x01, 0x05, 0x05, 0x0B, 0x10, 0x01, 0x00, 0x0A, 0x01];

    #[test]
    fn switches_profile_and_dpi_slot() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8100, 0x0C)
            .expect_call(0x0C, 0, &[], &G502_DESCRIPTION)
            .expect_call(0x0C, 3, &[0x00, 0x03], &[])
            .expect_call(0x0C, 0xC, &[0x04], &[]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        device.set_onboard_current_profile(Sector::writable(3)).unwrap();
        device.set_onboard_current_dpi_index(4).unwrap();
        device.transport.assert_script_done();
    }

    #[test]
    fn refuses_profiles_and_slots_that_do_not_exist() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8100, 0x0C);
        for _ in 0..3 {
            fake.expect_call(0x0C, 0, &[], &G502_DESCRIPTION);
        }
        let mut device = Hidpp20Device::new(fake, DEVICE);
        for sector in [Sector::DIRECTORY, Sector::writable(6), Sector::rom(1)] {
            let error = device.set_onboard_current_profile(sector).unwrap_err();
            assert!(matches!(error, Error::Refused(_)), "{sector}: {error}");
        }
        assert!(matches!(
            device.set_onboard_current_dpi_index(5),
            Err(Error::Refused(_))
        ));
        device.transport.assert_script_done();
    }

    // Writes are tested on a small memory: 4 sectors of 32 bytes (two 16-byte chunks each).
    const SMALL_DESCRIPTION: [u8; 11] = [0x01, 0x02, 0x01, 0x01, 0x00, 0x0B, 0x04, 0x00, 0x20, 0x0A, 0x01];
    const SMALL_SIZE: usize = 32;

    fn small_description() -> OnboardDescription {
        OnboardDescription {
            memory_model: 1,
            profile_format: 2,
            macro_format: 1,
            profile_count: 1,
            profile_count_oob: 0,
            button_count: 11,
            sector_count: 4,
            sector_size: 0x20,
            mechanical_layout: 0x0A,
            connector: 1,
        }
    }

    /// A 32-byte sector filled with `fill`, with a valid CRC.
    fn sealed(fill: u8) -> Vec<u8> {
        let mut bytes = vec![fill; SMALL_SIZE - 2];
        let crc = crate::logitech_hidpp20::onboard::crc16_ccitt(&bytes);
        bytes.extend_from_slice(&crc.to_be_bytes());
        bytes
    }

    fn small_backup() -> OnboardBackup {
        use crate::logitech_hidpp20::onboard::BackupIdentity;
        OnboardBackup {
            identity: BackupIdentity {
                device: "Test mouse".to_owned(),
                vendor_id: 0x046D,
                product_id: 0xC08B,
                unit_id: None,
                firmware: None,
                created: "2026-11-29 12:00:00 UTC".to_owned(),
            },
            memory: OnboardMemory {
                description: small_description(),
                sectors: (0..4)
                    .map(|page| SectorData {
                        sector: Sector::writable(page),
                        bytes: sealed(page),
                    })
                    .collect(),
            },
        }
    }

    fn expect_sector_read(fake: &mut FakeTransport, page: u8, bytes: &[u8]) {
        fake.expect_call(0x0C, 5, &[0x00, page, 0x00, 0x00], &bytes[..16])
            .expect_call(0x0C, 5, &[0x00, page, 0x00, 0x10], &bytes[16..]);
    }

    #[test]
    fn small_description_matches_its_bytes() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8100, 0x0C)
            .expect_call(0x0C, 0, &[], &SMALL_DESCRIPTION);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.onboard_description().unwrap(), small_description());
    }

    #[test]
    fn writes_a_sector_and_reads_it_back() {
        let (old, new) = (sealed(0x11), sealed(0x22));
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8100, 0x0C)
            .expect_call(0x0C, 0, &[], &SMALL_DESCRIPTION);
        expect_sector_read(&mut fake, 2, &old);
        fake.expect_call(0x0C, 6, &[0x00, 0x02, 0x00, 0x00, 0x00, 0x20], &[])
            .expect_call(0x0C, 7, &new[..16], &[])
            .expect_call(0x0C, 7, &new[16..], &[])
            .expect_call(0x0C, 8, &[], &[]);
        expect_sector_read(&mut fake, 2, &new);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let outcome = device.write_sector(Sector::writable(2), &new, &small_backup()).unwrap();
        assert_eq!(outcome, WriteOutcome::Written);
        device.transport.assert_script_done();
    }

    #[test]
    fn does_not_rewrite_identical_content() {
        let same = sealed(0x22);
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8100, 0x0C)
            .expect_call(0x0C, 0, &[], &SMALL_DESCRIPTION);
        expect_sector_read(&mut fake, 1, &same);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let outcome = device
            .write_sector(Sector::writable(1), &same, &small_backup())
            .unwrap();
        assert_eq!(outcome, WriteOutcome::Unchanged);
        device.transport.assert_script_done();
    }

    #[test]
    fn reports_a_sector_that_reads_back_different() {
        let (old, new) = (sealed(0x11), sealed(0x22));
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8100, 0x0C)
            .expect_call(0x0C, 0, &[], &SMALL_DESCRIPTION);
        expect_sector_read(&mut fake, 3, &old);
        fake.expect_call(0x0C, 6, &[0x00, 0x03, 0x00, 0x00, 0x00, 0x20], &[])
            .expect_call(0x0C, 7, &new[..16], &[])
            .expect_call(0x0C, 7, &new[16..], &[])
            .expect_call(0x0C, 8, &[], &[]);
        expect_sector_read(&mut fake, 3, &old);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let error = device
            .write_sector(Sector::writable(3), &new, &small_backup())
            .unwrap_err();
        assert!(
            matches!(error, Error::WriteMismatch(sector) if sector == Sector::writable(3)),
            "{error}"
        );
    }

    #[test]
    fn refuses_unsafe_writes_before_touching_the_memory() {
        let good = sealed(0x22);
        let mut bad_crc = good.clone();
        bad_crc[0] ^= 0x01;
        let mut other_device = small_backup();
        other_device.memory.description.sector_count = 5;
        let mut incomplete = small_backup();
        incomplete.memory.sectors.remove(3);
        let cases: [(Sector, &[u8], OnboardBackup); 6] = [
            (Sector::rom(1), &good, small_backup()),
            (Sector::writable(4), &good, small_backup()),
            (Sector::writable(1), &good[..30], small_backup()),
            (Sector::writable(1), &bad_crc, small_backup()),
            (Sector::writable(1), &good, other_device),
            (Sector::writable(1), &good, incomplete),
        ];
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8100, 0x0C);
        for _ in 0..cases.len() {
            fake.expect_call(0x0C, 0, &[], &SMALL_DESCRIPTION);
        }
        let mut device = Hidpp20Device::new(fake, DEVICE);
        for (sector, bytes, backup) in &cases {
            let error = device.write_sector(*sector, bytes, backup).unwrap_err();
            assert!(matches!(error, Error::Refused(_)), "{sector}: {error}");
        }
        // Only the feature lookup and the descriptions were sent: no read, no write.
        device.transport.assert_script_done();
    }
}
