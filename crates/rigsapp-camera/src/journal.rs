//! What the module did, in `module.log` beside its settings: the only way to know from outside
//! why a camera shows nothing. Written when a program starts or stops filming, never per picture.

use std::fs::OpenOptions;
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

use rigsapp_backdrop::settings;

const MOST: u64 = 64 * 1024;

pub fn line(text: std::fmt::Arguments) {
    let Some(folder) = settings::folder().filter(|folder| folder.is_dir()) else {
        return;
    };
    let path = folder.join("module.log");
    let full = std::fs::metadata(&path).is_ok_and(|file| file.len() > MOST);
    let mut options = OpenOptions::new();
    if full {
        options.write(true).truncate(true);
    } else {
        options.append(true).create(true);
    }
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    if let Ok(mut file) = options.open(path) {
        let _ = file.write_all(format!("{seconds} {text}\n").as_bytes());
    }
}
