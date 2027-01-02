//! Local, read-only host measurements. No privileged service, driver install,
//! fan control, bus probing or model-derived temperature estimates.
#[cfg(windows)]
pub(crate) mod nvml;
#[cfg(any(windows, test))]
mod parts;
#[cfg(windows)]
mod win32;
#[cfg(windows)]
mod wmi;

#[derive(Clone, Debug, Default)]
pub struct Graphics {
    pub name: String,
    pub dedicated_mib: u64,
    pub load: Option<u32>,
    pub temperature: Option<i32>,
    pub fan_target: Option<u32>,
    pub watts: Option<f64>,
    /// How fast it works now.
    pub mhz: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sensor {
    pub name: String,
    pub kind: Kind,
    pub value: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Temperature,
    Fan,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub cpu: String,
    pub cpu_load: Option<u32>,
    /// How fast it works now.
    pub cpu_mhz: Option<u32>,
    /// The motherboard's name; empty: not known.
    pub board: String,
    /// The speed the memory runs at, as its makers write it (MT/s).
    pub memory_speed: Option<u32>,
    pub total_mib: u64,
    pub used_mib: u64,
    /// The drive Windows is on, in GiB: all of it, and what is free; 0: not known.
    pub disk_gib: (u64, u64),
    /// That drive's temperature, if it says it.
    pub disk_c: Option<i32>,
    pub graphics: Vec<Graphics>,
    pub extra: Vec<Sensor>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Times {
    idle: u64,
    kernel: u64,
    user: u64,
}
impl Times {
    fn usage_since(self, old: Self) -> Option<u32> {
        // GetSystemTimes includes idle time in kernel time.
        let total = self
            .kernel
            .checked_sub(old.kernel)?
            .checked_add(self.user.checked_sub(old.user)?)?;
        let active = total.checked_sub(self.idle.checked_sub(old.idle)?)?;
        if total == 0 {
            return None;
        }
        Some((active as f64 / total as f64 * 100.).round() as u32)
    }
}

fn sensor(kind: &str, name: &str, value: f64) -> Option<Sensor> {
    if name.trim().is_empty() || name.len() > 96 || name.chars().any(char::is_control) {
        return None;
    }
    let kind = match kind {
        "Temperature" if (-40.0..=170.).contains(&value) => Kind::Temperature,
        "Fan" if (0.0..=35000.).contains(&value) => Kind::Fan,
        _ => return None,
    };
    Some(Sensor {
        name: name.to_string(),
        kind,
        value,
    })
}

/// The speed of the memory in the firmware's description of the PC (SMBIOS): the slowest
/// module's. `tables`: its structures, one after the other.
#[cfg(any(windows, test))]
fn memory_speed(mut tables: &[u8]) -> Option<u32> {
    const MODULE: u8 = 17;
    let mut slowest: Option<u32> = None;
    while let [kind, length, ..] = *tables {
        let length = usize::from(length);
        let fixed = tables.get(..length).filter(|_| length >= 4)?;
        let number = |at: usize| Some(u16::from_le_bytes([*fixed.get(at)?, *fixed.get(at + 1)?]));
        if kind == MODULE && number(0x0C).is_some_and(|size| size != 0) {
            // What it is set to, else what it can do.
            let speed = [0x20, 0x15].into_iter().filter_map(number);
            if let Some(speed) = speed.map(u32::from).find(|speed| (200..0xFFFF).contains(speed)) {
                slowest = Some(slowest.map_or(speed, |known| known.min(speed)));
            }
        }
        // Its texts come after it, and two zeros after them.
        let texts = &tables[length..];
        let end = texts.windows(2).position(|pair| pair == [0, 0])?;
        tables = &texts[end + 2..];
    }
    slowest
}

/// The parts of this PC, for [`rigsapp_core::tuning`]. Only reads; nothing measured in a game.
#[cfg(windows)]
pub fn parts() -> rigsapp_core::tuning::Pc {
    use rigsapp_core::tuning::{Card, Pc};
    let tables = win32::firmware().unwrap_or_default();
    let mut limits = nvml::Reader::open().map(|reader| reader.limits()).unwrap_or_default();
    let cards = win32::graphics().into_iter().map(|Graphics { name, .. }| {
        let own = limits.iter().position(|card| card.name.eq_ignore_ascii_case(&name));
        own.map(|at| limits.swap_remove(at)).unwrap_or(Card {
            name,
            ..Card::default()
        })
    });
    Pc {
        processor: win32::cpu_name(),
        board: win32::board_name(),
        laptop: parts::is_laptop(&tables),
        cards: cards.collect(),
        memory: parts::modules(&tables),
        ..Pc::default()
    }
}

#[cfg(windows)]
pub struct Monitor {
    cpu: String,
    board: String,
    memory_speed: Option<u32>,
    pace: Option<win32::Pace>,
    drive: Option<win32::Drive>,
    last: Option<Times>,
    generic: Vec<Graphics>,
    nvidia: Option<nvml::Reader>,
    optional: Option<wmi::Provider>,
}
#[cfg(windows)]
impl Default for Monitor {
    fn default() -> Self {
        let generic = win32::graphics();
        let nvidia = nvml::Reader::open();
        Self {
            cpu: win32::cpu_name(),
            board: win32::board_name(),
            memory_speed: win32::firmware().and_then(|tables| memory_speed(&tables)),
            pace: win32::Pace::open(),
            drive: win32::Drive::open(),
            last: win32::times(),
            generic,
            nvidia,
            optional: wmi::Provider::open(),
        }
    }
}
#[cfg(windows)]
impl Monitor {
    pub fn sample(&mut self) -> Snapshot {
        let now = win32::times();
        let cpu_load = now.zip(self.last).and_then(|(next, prev)| next.usage_since(prev));
        self.last = now;
        let (total_mib, used_mib) = win32::memory().unwrap_or_default();
        let mut graphics = self.generic.clone();
        if let Some(reader) = &self.nvidia {
            for mut card in reader.sample() {
                if let Some(existing) = graphics
                    .iter_mut()
                    .find(|g| g.name.eq_ignore_ascii_case(&card.name) && g.temperature.is_none() && g.load.is_none())
                {
                    card.dedicated_mib = existing.dedicated_mib;
                    *existing = card;
                } else {
                    graphics.push(card)
                }
            }
        }
        let extra = self.optional.as_ref().map(wmi::Provider::read).unwrap_or_default();
        Snapshot {
            cpu: self.cpu.clone(),
            cpu_load,
            cpu_mhz: self.pace.as_ref().and_then(win32::Pace::now),
            board: self.board.clone(),
            memory_speed: self.memory_speed,
            disk_c: self.drive.as_ref().and_then(win32::Drive::temperature),
            total_mib,
            used_mib,
            disk_gib: win32::disk().unwrap_or_default(),
            graphics,
            extra,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_is_already_in_kernel_and_impossible_samples_are_absent() {
        let start = Times {
            user: 100,
            kernel: 60,
            idle: 30,
        };
        assert_eq!(
            Times {
                user: 110,
                kernel: 90,
                idle: 40
            }
            .usage_since(start),
            Some(75)
        );
        assert_eq!(start.usage_since(start), None);
        assert_eq!(Times::default().usage_since(start), None);
        assert_eq!(
            Times {
                user: 101,
                kernel: 60,
                idle: 50
            }
            .usage_since(start),
            None
        );
    }
    #[test]
    fn the_memory_runs_at_the_speed_of_its_slowest_module() {
        let module = |size: u16, can: u16, set: u16| {
            let mut fixed = vec![0; 0x28];
            fixed[0] = 17;
            fixed[1] = 0x28;
            fixed[0x0C..0x0E].copy_from_slice(&size.to_le_bytes());
            fixed[0x15..0x17].copy_from_slice(&can.to_le_bytes());
            fixed[0x20..0x22].copy_from_slice(&set.to_le_bytes());
            fixed.extend(b"DIMM A1\0Maker\0\0");
            fixed
        };
        // The PC itself first, without a text; then an empty place.
        let mut tables = vec![1, 6, 0, 0, 1, 2, 0, 0];
        tables.extend(module(0, 0, 0));
        tables.extend(module(8192, 3600, 3200));
        tables.extend(module(8192, 3600, 0));
        tables.extend([127, 4, 0, 0, 0, 0]);
        assert_eq!(memory_speed(&tables), Some(3200));
        assert_eq!(memory_speed(&tables[..40]), None);
        assert_eq!(memory_speed(&[17, 0, 1]), None);
    }

    #[test]
    fn provider_filters_are_strict_and_do_not_confuse_rpm_with_percent() {
        assert_eq!(sensor("Fan", "CPU Fan", 1200.).unwrap().kind, Kind::Fan);
        assert!(sensor("Control", "Fan", 70.).is_none());
        assert!(sensor("Temperature", "", 90.).is_none());
        assert!(sensor("Temperature", "CPU", f64::NAN).is_none());
        assert!(sensor("Fan", "Pump", -1.).is_none());
    }
}
