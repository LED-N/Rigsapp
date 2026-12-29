//! The log of a program without a console, in `%LOCALAPPDATA%\Rigsapp`: `service.log` for the
//! service, `gui.log` for the interface. It is the only place where they can say what they do
//! and what went wrong.
//!
//! One line per event, prefixed by the UTC time. The file is kept across runs. When it
//! passes 1 MB, it is set aside (`service.old.log`, in place of the one before) and a new one starts. One log per process: [`open`] once, at the start.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Beyond this size, the log is set aside and another one starts.
const MAX_SIZE: u64 = 1024 * 1024;

struct Log {
    path: PathBuf,
    file: File,
    size: u64,
}

impl Log {
    fn open(path: PathBuf) -> io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let size = file.metadata()?.len();
        Ok(Self { path, file, size })
    }

    fn write(&mut self, line: &str) {
        if self.size > MAX_SIZE {
            self.set_aside();
        }
        if self.file.write_all(line.as_bytes()).is_ok() {
            self.size += line.len() as u64;
        }
    }

    /// Windows renames a file that is open: Rust opens it so.
    fn set_aside(&mut self) {
        let _ = fs::rename(&self.path, set_aside_path(&self.path));
        match Self::open(self.path.clone()) {
            // Still the same file (another program holds it): cut, rather than growing for ever.
            Ok(new) if new.size > MAX_SIZE => {
                let _ = new.file.set_len(0);
                *self = Self { size: 0, ..new };
            }
            Ok(new) => *self = new,
            // Not tried at each line.
            Err(_) => self.size = 0,
        }
    }
}

/// Where the log `path` goes when it is full.
pub fn set_aside_path(path: &Path) -> PathBuf {
    path.with_extension("old.log")
}

/// The open log. `None` until [`open`] succeeds: logging is then silently skipped.
static FILE: Mutex<Option<Log>> = Mutex::new(None);

/// Opens the log `file_name` (creating the folder if needed) and returns its path.
pub fn open(file_name: &str) -> io::Result<PathBuf> {
    let folder = crate::user_folders::var("LOCALAPPDATA")
        .map(|local| PathBuf::from(local).join("Rigsapp"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not set"))?;
    fs::create_dir_all(&folder)?;
    let path = folder.join(file_name);
    let log = Log::open(path.clone())?;
    *FILE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(log);
    Ok(path)
}

/// Writes one line. Errors are ignored: there is nowhere else to report them.
pub fn line(message: impl fmt::Display) {
    let mut file = FILE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    write_line(&mut file, &message);
}

/// Logs panics (the release build then aborts): otherwise a crash would leave no trace.
pub fn log_panics() {
    std::panic::set_hook(Box::new(|info| {
        // `try_lock`: the panic may have happened while the log was being written.
        if let Ok(mut file) = FILE.try_lock() {
            write_line(&mut file, &format_args!("Panic: {info}"));
        }
    }));
}

fn write_line(log: &mut Option<Log>, message: &dyn fmt::Display) {
    if let Some(log) = log.as_mut() {
        let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        log.write(&format!("{} {message}\n", utc_time(since_epoch)));
    }
}

/// `YYYY-MM-DD hh:mm:ssZ` for a time since 1970-01-01 00:00 UTC, computed here rather than
/// with a date library (dependencies must be justified).
fn utc_time(since_epoch: Duration) -> String {
    let seconds = since_epoch.as_secs();
    // u64 seconds / 86 400 always fits in an i64.
    let days = i64::try_from(seconds / 86_400).unwrap_or(i64::MAX);
    let (year, month, day) = civil_from_days(days);
    let in_day = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}Z",
        in_day / 3600,
        in_day / 60 % 60,
        in_day % 60
    )
}

/// The date of `days` after 1970-01-01, in the proleptic Gregorian calendar. Howard Hinnant's
/// public-domain algorithm: count in 400-year eras starting on March 1st, so that the leap day
/// is the last day of a year.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468; // days since 0000-03-01
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097); // [0, 146096]
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365; // [0, 399]
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100); // [0, 365]
    let month_index = (5 * day_of_year + 2) / 153; // [0, 11], 0 = March
    let day = day_of_year - (153 * month_index + 2) / 5 + 1; // [1, 31]
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    }; // [1, 12]
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    // Both are within [1, 31]: the casts are lossless.
    (year, month as u32, day as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_log_is_set_aside_not_lost() {
        let folder = std::env::temp_dir().join(format!("rigsapp-log-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("service.log");
        fs::write(&path, vec![b'x'; MAX_SIZE as usize]).unwrap();
        let mut log = Log::open(path.clone()).unwrap();
        log.write("last\n");
        log.write("first\n");
        log.write("second\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), "first\nsecond\n");
        let old = fs::read_to_string(folder.join("service.old.log")).unwrap();
        assert!(old.ends_with("xlast\n"));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn formats_utc_times() {
        assert_eq!(utc_time(Duration::ZERO), "1970-01-01 00:00:00Z");
        assert_eq!(utc_time(Duration::from_secs(951_782_400)), "2000-02-29 00:00:00Z");
        assert_eq!(utc_time(Duration::from_secs(951_868_799)), "2000-02-29 23:59:59Z");
        assert_eq!(utc_time(Duration::from_secs(951_868_800)), "2000-03-01 00:00:00Z");
        assert_eq!(
            utc_time(Duration::from_millis(1_796_053_743_900)),
            "2026-11-30 15:49:03Z"
        );
        assert_eq!(utc_time(Duration::from_secs(4_102_444_799)), "2099-12-31 23:59:59Z");
    }

    #[test]
    fn counts_days_across_leap_years() {
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(59), (1970, 3, 1));
        assert_eq!(civil_from_days(10_956), (1999, 12, 31));
        // 2100 is not a leap year: February 28th is followed by March 1st.
        assert_eq!(civil_from_days(47_540), (2100, 2, 28));
        assert_eq!(civil_from_days(47_541), (2100, 3, 1));
    }
}
