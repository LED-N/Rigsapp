//! The file of the batteries' last days (`%LOCALAPPDATA%\Rigsapp\batteries.json`), and the
//! answer to a page that asks for them. What is remembered and how long a battery lasts:
//! `rigsapp_devices::battery::history`.
//!
//! Nothing runs for this: `battery.rs` calls it when it already has something to do. The file
//! is written every half hour at most, only if a level changed, and when the service stops.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use rigsapp_core::storage;
use rigsapp_devices::battery::history::{History, Look, Sample, Story};
use rigsapp_devices::battery::{BatteryLevel, Tracked};
use rigsapp_ipc::{BatteryHistory, BatteryPoint, ReplyBody};

use crate::battery::is_charging;
use crate::devices::DeviceQueue;
use crate::log;

const SAVE_EVERY: Duration = Duration::from_secs(30 * 60);
/// About ten times what the busiest devices need.
const LARGEST_FILE: u64 = 8 * 1024 * 1024;

/// By default, kept in memory only: the demonstration, the tests.
#[derive(Default)]
pub struct Remembered {
    history: History,
    file: Option<PathBuf>,
    /// A level changed since the file was written.
    changed: bool,
    saved: Option<Instant>,
}

impl Remembered {
    pub fn load() -> Self {
        let Some(local) = rigsapp_core::user_folders::var("LOCALAPPDATA") else {
            log::line("Battery: the last days are not kept (LOCALAPPDATA is not set).");
            return Self::default();
        };
        Self::from_file(&Path::new(&local).join("Rigsapp").join("batteries.json"))
    }

    fn from_file(file: &Path) -> Self {
        Self {
            history: storage::load_mended(file, LARGEST_FILE),
            file: Some(file.to_owned()),
            changed: false,
            saved: Some(Instant::now()),
        }
    }

    /// Takes in the levels known now; the file is written on `queue`'s thread when it is time.
    pub fn look(&mut self, devices: &[Tracked], queue: Option<&DeviceQueue>) {
        self.changed |= self.history.look(now(), devices.iter().filter_map(look));
        let is_time = self.saved.is_none_or(|saved| saved.elapsed() >= SAVE_EVERY);
        if let (true, true, Some(file), Some(queue)) = (self.changed, is_time, &self.file, queue) {
            let (file, history) = (file.clone(), self.history.clone());
            queue.run(move || write(&file, &history));
            (self.changed, self.saved) = (false, Some(Instant::now()));
        }
    }

    pub fn slept(&mut self) {
        self.history.interrupted();
    }

    /// Writes the file now. Called once the devices' thread has stopped: nothing else writes it.
    pub fn save(&mut self) {
        if let Some(file) = &self.file
            && self.history != History::default()
        {
            write(file, &self.history);
            self.changed = false;
        }
    }

    pub fn told(&self, name: &str) -> ReplyBody {
        let now = now();
        // Not seen yet: no last days, which is an answer.
        let story = self.history.story(name, now).unwrap_or_default();
        ReplyBody::BatteryHistory(to_protocol(name, now, story))
    }
}

fn write(file: &Path, history: &History) {
    let written = serde_json::to_vec(history)
        .map_err(std::io::Error::from)
        .and_then(|bytes| storage::atomic(file, &bytes));
    if let Err(error) = written {
        log::line(format_args!("Battery: the last days could not be written: {error}"));
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(0))
}

/// What is known of a device; `None`: no name, or no level in percent.
fn look(device: &Tracked) -> Option<Look<'_>> {
    let last = device.last?;
    Some(Look {
        name: device.name.as_deref()?,
        percent: last.level.percent()?,
        guessed: matches!(last.level, BatteryLevel::Estimated { .. }),
        charging: is_charging(last.charging),
        linked: device.connected,
    })
}

fn to_protocol(name: &str, now: i64, story: Story) -> BatteryHistory {
    let point = |sample: &Sample| BatteryPoint {
        at: sample.at,
        percent: sample.percent,
        charging: sample.charging,
        gap: sample.gap,
    };
    BatteryHistory {
        name: name.to_owned(),
        now: now.div_euclid(60),
        points: story.samples.iter().map(point).collect(),
        use_left: story.use_left,
        time_left: story.time_left,
        full_use: story.full_use,
        full_use_before: story.full_use_before,
        wear_known: story.wear_known,
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_devices::battery::{BatteryStatus, Charging, DeviceKey, Silence, Via};

    use super::*;

    fn device(level: BatteryLevel) -> Tracked {
        Tracked {
            key: DeviceKey {
                endpoint: "test".to_owned(),
                index: 1,
            },
            name: Some("Mouse".to_owned()),
            kind: None,
            via: Via::Bluetooth,
            source: None,
            connected: true,
            silence: Silence::None,
            off: false,
            last: Some(BatteryStatus {
                feature: 0,
                level,
                charging: Charging::Discharging,
                raw: [0; 4],
            }),
            heard_at: None,
            unit: None,
            product_id: None,
        }
    }

    fn points(remembered: &Remembered) -> Vec<u8> {
        match remembered.told("Mouse") {
            ReplyBody::BatteryHistory(history) => history.points.iter().map(|point| point.percent).collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_levels_are_found_again_after_a_restart() {
        let folder = std::env::temp_dir().join(format!("rigsapp-batteries-{}", std::process::id()));
        let file = folder.join("batteries.json");
        let mut remembered = Remembered::from_file(&file);
        assert_eq!(points(&remembered), Vec::<u8>::new());
        remembered.save();
        assert!(!file.exists(), "nothing to keep");
        remembered.look(&[device(BatteryLevel::Percent(80))], None);
        remembered.look(&[device(BatteryLevel::Percent(79))], None);
        assert!(remembered.changed && !file.exists(), "not at each change");
        remembered.save();
        assert_eq!(points(&Remembered::from_file(&file)), [80, 79]);
        // Damaged: it starts again rather than fail.
        std::fs::write(&file, b"{").unwrap();
        let _ = std::fs::remove_file(folder.join("batteries.json.bak"));
        remembered = Remembered::from_file(&file);
        remembered.look(&[device(BatteryLevel::Percent(50))], None);
        assert_eq!(points(&remembered).last(), Some(&50));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_level_without_a_percentage_is_left_out() {
        let mut remembered = Remembered::default();
        remembered.look(&[device(BatteryLevel::Unknown)], None);
        assert_eq!(points(&remembered), Vec::<u8>::new());
        assert!(!remembered.changed);
    }
}
