//! What every permanent write to a device goes through (principle 5): refused while the
//! vendor's software runs, one Rigsapp program at a time, and only after a backup of all the
//! device stores.
//!
//! The parts that touch the system (the backup folder, the vendor's software, the session's
//! lock) are fields: the real ones for the programs ([`Safeguards::for_user`]), others for
//! the tests, which never write in the user's backup folder.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_hid::Transport;
use rigsapp_hid::corsair_nxp::{CorsairNxpDevice, StoredBackup, StoredLighting};
use rigsapp_hid::logitech_hidpp20::Hidpp20Device;
use rigsapp_hid::logitech_hidpp20::onboard::OnboardBackup;
use rigsapp_hid::rongyuan_mouse::{Backup, BlockMouse};

use crate::open::optional;
use crate::{Error, backups, vendor};

/// The lock Rigsapp's programs take around each permanent write: writing a sector of a mouse is
/// a sequence of requests (memoryAddrWrite, sixteen memoryWrite, memoryWriteEnd), storing a
/// keyboard's colours a sequence of packets (three stream chunks and a commit per channel), and
/// two programs mixing theirs would garble it.
pub const WRITE_LOCK: &str = r"Local\Rigsapp.DeviceWrites";

/// How long a write waits for another program's to end.
const WRITE_LOCK_WAIT: Duration = Duration::from_secs(5);

/// Tells whether the vendor's software for devices of a USB vendor ID runs, and its name.
/// A function pointer (like a C function pointer): the tests give one of their own.
pub type VendorCheck = fn(u16) -> Result<Option<&'static str>, Error>;

/// When writes take a backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupPolicy {
    /// Before each write (the CLI: one command, one write).
    EachWrite,
    /// Before the first write to each unit of a device; the next ones rely on it (the service,
    /// where a session of settings would otherwise leave dozens of files). A unit that has no
    /// unit ID gets one before each write: units could not be told apart.
    OncePerUnit,
}

/// The backup file a write relies on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupFile {
    pub path: PathBuf,
    /// Taken for this write; `false`: an earlier backup of the same unit.
    pub fresh: bool,
}

/// A backup kept for [`BackupPolicy::OncePerUnit`].
struct Kept {
    /// USB vendor ID, product ID and unit ID.
    unit: (u16, u16, String),
    file: PathBuf,
    backup: KeptBackup,
}

/// What a kept backup holds: each protocol family has its own. An enum with data, like a C++
/// `std::variant`; whoever reads it must say what it does with each kind.
enum KeptBackup {
    Mouse(OnboardBackup),
    /// On the heap (`Box`, like a `std::unique_ptr`): the colours are 432 bytes held in the
    /// value itself, and an enum is as large as its largest variant.
    Keyboard(Box<StoredBackup>),
    BlockMouse(Backup),
}

/// Held during a write: no other Rigsapp program writes meanwhile. Released when dropped, like
/// a C++ RAII guard.
pub struct WriteGuard {
    #[cfg(windows)]
    _lock: rigsapp_core::single_instance::SharedLock,
}

pub struct Safeguards {
    backup_dir: PathBuf,
    vendor_app: VendorCheck,
    lock_name: String,
    lock_wait: Duration,
    policy: BackupPolicy,
    kept: Vec<Kept>,
}

impl Safeguards {
    /// The real ones: backups in `%LOCALAPPDATA%\Rigsapp\backups`, G HUB and iCUE looked for,
    /// the session's write lock; a backup before each write.
    pub fn for_user() -> Result<Self, Error> {
        Ok(Self::new(
            backups::backup_dir()?,
            vendor::running_vendor_app,
            WRITE_LOCK.to_owned(),
        ))
    }

    /// Others: a backup folder, a vendor check and a lock name of the caller's choice.
    pub fn new(backup_dir: PathBuf, vendor_app: VendorCheck, lock_name: String) -> Self {
        Self {
            backup_dir,
            vendor_app,
            lock_name,
            lock_wait: WRITE_LOCK_WAIT,
            policy: BackupPolicy::EachWrite,
            kept: Vec::new(),
        }
    }

    /// The same, taking backups as `policy` says.
    #[must_use]
    pub fn with_policy(mut self, policy: BackupPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// The same, waiting at most `wait` for another program's write.
    #[must_use]
    pub fn with_lock_wait(mut self, wait: Duration) -> Self {
        self.lock_wait = wait;
        self
    }

    pub fn backup_dir(&self) -> &Path {
        &self.backup_dir
    }

    /// Refuses while the vendor's software runs: it keeps its own copy of the device's settings
    /// and may write it back over Rigsapp's changes.
    pub fn refuse_if_vendor_app_runs(&self, vendor_id: u16) -> Result<(), Error> {
        match (self.vendor_app)(vendor_id)? {
            Some(name) => Err(Error::Message(format!(
                "{name} is running: quit it before a permanent change (it may write its own settings back)"
            ))),
            None => Ok(()),
        }
    }

    /// Waits for the other Rigsapp programs' writes to end (5 s at most).
    pub fn lock(&self) -> Result<WriteGuard, Error> {
        #[cfg(windows)]
        {
            let lock = rigsapp_core::single_instance::wait(&self.lock_name, self.lock_wait)
                .map_err(|error| format!("the write lock cannot be taken: {error}"))?
                .ok_or("another Rigsapp program is writing to a device: try again in a moment")?;
            Ok(WriteGuard { _lock: lock })
        }
        #[cfg(not(windows))]
        {
            let _ = (&self.lock_name, self.lock_wait);
            Ok(WriteGuard {})
        }
    }

    /// The backup a write to a mouse's memory relies on: a new one, or an earlier one of the
    /// same unit ([`BackupPolicy::OncePerUnit`]).
    pub fn mouse_backup<T: Transport>(
        &mut self,
        hidpp: &mut Hidpp20Device<T>,
        spec: &DeviceSpec,
    ) -> Result<(BackupFile, OnboardBackup), Error> {
        let unit = match self.policy {
            BackupPolicy::EachWrite => None,
            BackupPolicy::OncePerUnit => optional(hidpp.unit_id())?
                .flatten()
                .map(|id| (spec.vendor_id, spec.product_id, id)),
        };
        let kept = unit.as_ref().and_then(|unit| {
            self.kept.iter().find_map(|kept| match &kept.backup {
                KeptBackup::Mouse(backup) if &kept.unit == unit => Some((kept.file.clone(), backup.clone())),
                _ => None,
            })
        });
        if let Some((path, backup)) = kept {
            return Ok((BackupFile { path, fresh: false }, backup));
        }
        let (path, backup) = backups::take_backup(hidpp, spec, &self.backup_dir)?;
        if let Some(unit) = unit {
            self.kept.push(Kept {
                unit,
                file: path.clone(),
                backup: KeptBackup::Mouse(backup.clone()),
            });
        }
        Ok((BackupFile { path, fresh: true }, backup))
    }

    /// The backup a write to a RongYuan mouse relies on, as [`Self::mouse_backup`]. `unit`:
    /// where the mouse is plugged in, as it gives no serial number.
    pub fn block_mouse_backup<T: Transport>(
        &mut self,
        mouse: &mut BlockMouse<T>,
        spec: &DeviceSpec,
        unit: &str,
    ) -> Result<(BackupFile, Backup), Error> {
        let unit = (spec.vendor_id, spec.product_id, unit.to_owned());
        let kept = self.kept.iter().find_map(|kept| match &kept.backup {
            KeptBackup::BlockMouse(backup) if kept.unit == unit => Some((kept.file.clone(), backup.clone())),
            _ => None,
        });
        if let Some((path, backup)) = kept {
            return Ok((BackupFile { path, fresh: false }, backup));
        }
        let (path, backup) = backups::take_block_mouse_backup(mouse, spec, &self.backup_dir)?;
        if self.policy == BackupPolicy::OncePerUnit {
            self.kept.push(Kept {
                unit,
                file: path.clone(),
                backup: KeptBackup::BlockMouse(backup.clone()),
            });
        }
        Ok((BackupFile { path, fresh: true }, backup))
    }

    /// The backup a write to a keyboard's stored colours relies on: a new one, holding
    /// `stored` (just read from the keyboard), or an earlier one of the same unit
    /// ([`BackupPolicy::OncePerUnit`]). `unit_id` is the keyboard's USB serial number, as
    /// Windows knows it: the protocol has none.
    pub fn keyboard_backup<T: Transport>(
        &mut self,
        nxp: &mut CorsairNxpDevice<T>,
        spec: &DeviceSpec,
        unit_id: Option<&str>,
        stored: StoredLighting,
    ) -> Result<(BackupFile, StoredBackup), Error> {
        let unit = match self.policy {
            BackupPolicy::EachWrite => None,
            BackupPolicy::OncePerUnit => unit_id.map(|id| (spec.vendor_id, spec.product_id, id.to_owned())),
        };
        let kept = unit.as_ref().and_then(|unit| {
            self.kept.iter().find_map(|kept| match &kept.backup {
                KeptBackup::Keyboard(backup) if &kept.unit == unit => {
                    Some((kept.file.clone(), StoredBackup::clone(backup)))
                }
                _ => None,
            })
        });
        if let Some((path, backup)) = kept {
            return Ok((BackupFile { path, fresh: false }, backup));
        }
        let (path, backup) = backups::save_keyboard_backup(nxp, spec, unit_id, stored, &self.backup_dir)?;
        if let Some(unit) = unit {
            self.kept.push(Kept {
                unit,
                file: path.clone(),
                backup: KeptBackup::Keyboard(Box::new(backup.clone())),
            });
        }
        Ok((BackupFile { path, fresh: true }, backup))
    }
}
