//! Made-up last days of the demo's batteries: used in the evening, charged now and then.

use std::time::SystemTime;

use rigsapp_ipc::{BatteryHistory, BatteryPoint};

const HOUR: i64 = 60;
const DAY: i64 = 24 * HOUR;

/// How a made-up device lives.
struct Life {
    percent: u8,
    /// Days seen, percent lost an hour of use, hours of use a day.
    days: i64,
    drain: f64,
    hours: i64,
    /// It charges now, for this many hours.
    charging: Option<i64>,
    full_use_before: Option<u32>,
}

pub fn history(name: &str) -> BatteryHistory {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_secs() / 60).unwrap_or(0));
    let usual = Life {
        percent: 87,
        days: 7,
        drain: 2.8,
        hours: 6,
        charging: None,
        full_use_before: None,
    };
    let life = match name {
        "G502 X LIGHTSPEED" => usual,
        "HyperX Cloud Alpha Wireless" => Life {
            percent: 64,
            drain: 1.6,
            hours: 5,
            charging: Some(1),
            ..usual
        },
        "G305" | "Basilisk V3 Pro" => Life { percent: 12, ..usual },
        "G733 Gaming Headset" => Life {
            percent: 48,
            drain: 5.0,
            hours: 4,
            full_use_before: Some(29 * 60),
            ..usual
        },
        "MX Master 4" => Life {
            percent: 70,
            days: 1,
            ..usual
        },
        _ => return BatteryHistory::default(),
    };
    let points = lived(&life, now);
    let known = life.days > 1;
    let minutes = |hours: f64| known.then_some((hours * 60.0) as u32);
    let left = f64::from(life.percent) / life.drain;
    BatteryHistory {
        name: name.to_owned(),
        now,
        points,
        use_left: minutes(left),
        time_left: minutes(left * 24.0 / life.hours as f64),
        full_use: minutes(100.0 / life.drain),
        full_use_before: life.full_use_before,
        wear_known: known,
    }
}

/// Backwards from now: the level goes up while it was used, and falls where a charge ended.
fn lived(life: &Life, now: i64) -> Vec<BatteryPoint> {
    let mut points = Vec::new();
    let mut level = f64::from(life.percent);
    let mut add = |at: i64, level: f64, charging: bool| {
        points.push(BatteryPoint {
            at,
            percent: level.clamp(0.0, 100.0) as u8,
            charging,
            gap: false,
        });
    };
    let mut at = now;
    if let Some(hours) = life.charging {
        add(now, level, true);
        for quarter in 1..=hours * 4 {
            level -= 6.0;
            add(now - quarter * 15, level, true);
        }
        at -= hours * HOUR;
    }
    while at > now - life.days * DAY {
        at -= 30;
        let hour = at.rem_euclid(DAY) / HOUR;
        let used = (22 - life.hours..22).contains(&hour);
        level += if used { life.drain / 2.0 } else { 0.04 };
        if level >= 99.0 {
            // It had just been charged.
            add(at, 100.0, false);
            for step in 1..=6 {
                add(at - step * 20, 100.0 - f64::from(step as i32) * 13.0, true);
            }
            at -= 2 * HOUR;
            level = 22.0;
        }
        add(at, level, false);
    }
    points.reverse();
    points.dedup_by_key(|point| (point.percent, point.charging));
    points
}
