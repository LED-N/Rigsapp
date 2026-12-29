//! Local, read-only host measurements. No privileged service, driver install,
//! fan control, bus probing or model-derived temperature estimates.
#[cfg(windows)]
pub(crate) mod nvml;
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
    pub total_mib: u64,
    pub used_mib: u64,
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

#[cfg(windows)]
pub struct Monitor {
    cpu: String,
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
            total_mib,
            used_mib,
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
    fn provider_filters_are_strict_and_do_not_confuse_rpm_with_percent() {
        assert_eq!(sensor("Fan", "CPU Fan", 1200.).unwrap().kind, Kind::Fan);
        assert!(sensor("Control", "Fan", 70.).is_none());
        assert!(sensor("Temperature", "", 90.).is_none());
        assert!(sensor("Temperature", "CPU", f64::NAN).is_none());
        assert!(sensor("Fan", "Pump", -1.).is_none());
    }
}
