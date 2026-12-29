//! The “Battery” section of a wireless device's page: what is left, its level over the last
//! days, whether it wears out. The service remembers the levels and makes the estimates
//! (`rigsapp_devices::battery::history`); here they become a drawing. Asked for when the page
//! opens and when the level changes: nothing runs meanwhile.

use std::fmt::Write as _;
use std::time::{Duration, SystemTime};

use rigsapp_core::{local_time, log};
use rigsapp_ipc::{BatteryHistory, BatteryPoint, ReplyBody, RequestBody};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::view::gear::model_name;
use crate::{BatteryDay, BatteryEditor, BatteryMoment, BatteryStory, Controller, HEADSET_PAGE, MOUSE_PAGE};

const DAY: i64 = 24 * 60;
/// The days before now that show, at most and at least.
const PAST: i64 = 7 * DAY;
const SHORTEST_PAST: i64 = 2 * DAY;
/// Where the level goes from here shows this far, at most.
const AHEAD: i64 = 3 * DAY;
/// Under this level, in percent, a device is to be charged: the line ahead stops there.
const LOW: i64 = 15;

/// What the section shows.
#[derive(Debug, Default)]
pub struct BatteryView {
    /// The device it is about, as the service names it; empty: none.
    name: String,
    /// What the state said of it when it was last asked for.
    seen: Option<(Option<u8>, bool)>,
    history: BatteryHistory,
}

/// The drawing: its span of time, and the points in it.
#[derive(Debug, Clone, Default)]
struct Chart {
    from: i64,
    to: i64,
    now: i64,
    /// From `from` to now: the first and the last are made, at the edges.
    points: Vec<BatteryPoint>,
    /// When it reaches [`LOW`].
    low_at: Option<i64>,
}

impl Chart {
    fn new(history: &BatteryHistory) -> Self {
        let now = history.now;
        let (Some(first), Some(last)) = (history.points.first(), history.points.last()) else {
            return Self::default();
        };
        let from = (now - PAST).max(first.at.min(now - SHORTEST_PAST));
        let left = history.time_left.map(i64::from).filter(|_| !last.charging);
        // Straight down to nothing at the end of what is left; drawn until it is low.
        let level = i64::from(last.percent);
        let low_at = left
            .filter(|_| level > LOW)
            .map(|left| now + left * (level - LOW) / level.max(1));
        let ahead = low_at.map_or(0, |at| (at - now).clamp(DAY, AHEAD));
        let mut points: Vec<BatteryPoint> = Vec::new();
        for point in &history.points {
            if point.at < from {
                // The level it had as the drawing begins.
                points = vec![BatteryPoint { at: from, ..*point }];
            } else {
                points.push(*point);
            }
        }
        points.push(BatteryPoint {
            at: now,
            gap: false,
            ..*last
        });
        Self {
            from,
            to: now + ahead,
            now,
            points,
            low_at,
        }
    }

    fn x(&self, at: i64, wide: i64) -> i64 {
        (at - self.from) * wide / (self.to - self.from).max(1)
    }

    /// One of the lines, in whole units: `Path` cannot read a number with a comma.
    fn line(&self, kind: &str, wide: i64, high: i64) -> String {
        let mut commands = String::new();
        let Some(last) = self.points.last() else {
            return commands;
        };
        let at = |point: &BatteryPoint| (self.x(point.at, wide), (100 - i64::from(point.percent)) * high / 100);
        let mut segment = |from: (i64, i64), to: (i64, i64), pen: &mut Option<(i64, i64)>| {
            if *pen != Some(from) {
                let _ = write!(commands, "M {} {} ", from.0, from.1);
            }
            let _ = write!(commands, "L {} {} ", to.0, to.1);
            *pen = Some(to);
        };
        let mut pen = None;
        match kind {
            "ahead" => {
                let Some(low_at) = self.low_at else { return commands };
                let (from, end) = (at(last), (self.x(low_at, wide), (100 - LOW) * high / 100));
                // Dashes: `Path` has none.
                let steps = ((end.0 - from.0) / 5).max(1);
                let on = |step: i64| {
                    (
                        from.0 + (end.0 - from.0) * step / steps,
                        from.1 + (end.1 - from.1) * step / steps,
                    )
                };
                for step in (1..steps).step_by(2) {
                    if on(step).0 > wide {
                        break;
                    }
                    segment(on(step), on(step + 1), &mut pen);
                }
            }
            "area" => {
                let first = at(&self.points[0]);
                let _ = write!(commands, "M {} {high} L {} {} ", first.0, first.0, first.1);
                for point in &self.points[1..] {
                    let (x, y) = at(point);
                    let _ = write!(commands, "L {x} {y} ");
                }
                let _ = write!(commands, "L {} {high} Z", at(last).0);
            }
            _ => {
                for pair in self.points.windows(2) {
                    let is = if pair[1].gap {
                        "gap"
                    } else if pair[0].charging {
                        "charge"
                    } else {
                        "level"
                    };
                    if is == kind {
                        segment(at(&pair[0]), at(&pair[1]), &mut pen);
                    }
                }
            }
        }
        commands
    }

    /// The level at a place of the drawing, from 0 to 1, and its moment.
    fn moment(&self, place: f32) -> Option<(i64, u8)> {
        let at = self.from + ((self.to - self.from) as f64 * f64::from(place)) as i64;
        let pair = self
            .points
            .windows(2)
            .find(|pair| pair[0].at <= at && at <= pair[1].at)?;
        let span = (pair[1].at - pair[0].at).max(1);
        let (before, after) = (i64::from(pair[0].percent), i64::from(pair[1].percent));
        let percent = before + (after - before) * (at - pair[0].at) / span;
        Some((at, u8::try_from(percent).unwrap_or(0)))
    }

    /// The days under it, each named under its middle.
    fn days(&self) -> Vec<BatteryDay> {
        let span = (self.to - self.from).max(1);
        let today = local(self.now);
        // The midnight of today, then the others: a day of 23 or 25 hours moves a name by a hair.
        let midnight = self.now - i64::from(today.1) * 60 - i64::from(today.2);
        let first = (self.from - midnight).div_euclid(DAY);
        (first..)
            .map(|day| (day, midnight + day * DAY + DAY / 2))
            .take_while(|(_, noon)| *noon < self.to + DAY / 2)
            .map(|(day, noon)| (day, (noon - self.from) as f32 / span as f32))
            // Room for a name on both sides.
            .filter(|(_, place)| (0.03..=0.97).contains(place))
            .map(|(day, place)| BatteryDay {
                place,
                weekday: (i32::from(today.0) + day as i32).rem_euclid(7),
                today: day == 0,
            })
            .collect()
    }
}

/// The weekday (0: Sunday), the hour and the minute the user's clock said then.
fn local(minutes: i64) -> (u8, u8, u8) {
    let time = u64::try_from(minutes)
        .ok()
        .map(|minutes| SystemTime::UNIX_EPOCH + Duration::from_secs(minutes * 60));
    time.and_then(local_time::at).map_or_else(
        || {
            let part = |value: i64| u8::try_from(value).unwrap_or(0);
            (
                part((minutes.div_euclid(DAY) + 4).rem_euclid(7)),
                part(minutes.rem_euclid(DAY) / 60),
                part(minutes.rem_euclid(60)),
            )
        },
        |now| (now.weekday, now.hour, now.minute),
    )
}

impl BatteryView {
    fn story(&self) -> BatteryStory {
        let history = &self.history;
        let known = |value: Option<u32>| value.and_then(|value| i32::try_from(value).ok()).unwrap_or(-1);
        let (percent, charging) = self.seen.unwrap_or_default();
        let to_charge = Chart::new(history).low_at.or_else(|| {
            // Low already: until it is empty.
            history.time_left.map(|left| history.now + i64::from(left))
        });
        let day = |minutes: i64| {
            let (weekday, hour, minute) = local(minutes);
            (weekday, minutes - i64::from(hour) * 60 - i64::from(minute))
        };
        let (weekday, days_left) = to_charge.map_or((0, -1), |at| {
            let (weekday, midnight) = day(at);
            // By half a day: the clocks may have changed in between.
            let days = (midnight - day(history.now).1 + DAY / 2).div_euclid(DAY);
            (weekday, i32::try_from(days).unwrap_or(i32::MAX))
        });
        BatteryStory {
            device: self.name.as_str().into(),
            drawn: !history.points.is_empty(),
            percent: percent.map_or(-1, i32::from),
            charging,
            use_left: known(history.use_left),
            days_left,
            weekday: weekday.into(),
            full_use: known(history.full_use),
            full_use_before: known(history.full_use_before),
            wear_known: history.wear_known,
        }
    }
}

impl Controller {
    /// The battery of the device whose page shows, as the service names it.
    fn battery_on_page(&self) -> Option<String> {
        let page = self.levels_view.page;
        if ![MOUSE_PAGE, HEADSET_PAGE].contains(&page) && page < crate::logitech_page::FIRST_PAGE {
            return None;
        }
        let mouse = self.mouse_id();
        let gear = self.home.gear("");
        let shown = gear.iter().find(|gear| {
            gear.page == page && (page != MOUSE_PAGE || mouse.as_deref().is_none_or(|unit| gear.unit == unit))
        })?;
        let state = self.home.state()?;
        let name = model_name(&shown.device);
        let mut batteries = state.batteries.iter();
        batteries
            .find(|battery| battery.percent.is_some() && model_name(&battery.name).eq_ignore_ascii_case(name))
            .map(|battery| battery.name.clone())
    }

    /// The page, the device or the service's state changed: asks again for what the section
    /// shows, if it is no longer that.
    pub(crate) fn follow_battery(&mut self) {
        let name = self.battery_on_page().unwrap_or_default();
        let seen = self.home.battery_of(&name).map(|battery| {
            use rigsapp_ipc::Charge::{Charging, ChargingSlowly, Full};
            (
                battery.percent,
                matches!(battery.charging, Charging | ChargingSlowly | Full),
            )
        });
        if name == self.battery.name && seen == self.battery.seen {
            return;
        }
        if name != self.battery.name {
            self.battery.history = BatteryHistory::default();
        }
        self.battery.name.clone_from(&name);
        self.battery.seen = seen;
        self.show_battery();
        if !name.is_empty() {
            self.studio(RequestBody::BatteryHistory { name });
        }
    }

    pub(crate) fn battery_answered(&mut self, reply: ReplyBody) {
        match reply {
            // Not of a device whose page has closed.
            ReplyBody::BatteryHistory(history) if history.name == self.battery.name => {
                self.battery.history = history;
                self.show_battery();
            }
            ReplyBody::Error { message } => log::line(format_args!("The battery's last days not read: {message}")),
            _ => {}
        }
    }

    fn show_battery(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let editor = window.global::<BatteryEditor>();
        let chart = Chart::new(&self.battery.history);
        let span = (chart.to - chart.from).max(1) as f32;
        editor.set_now((chart.now - chart.from) as f32 / span);
        editor.set_day_width(DAY as f32 / span);
        editor.set_days(ModelRc::new(VecModel::from(if chart.points.is_empty() {
            Vec::new()
        } else {
            chart.days()
        })));
        let lines = chart.clone();
        editor.on_line(move |kind, _, wide, high| {
            SharedString::from(lines.line(&kind, i64::from(wide), i64::from(high)))
        });
        editor.on_moment(move |place, _| {
            chart
                .moment(place)
                .map_or_else(BatteryMoment::default, |(at, percent)| {
                    let (weekday, hour, minute) = local(at);
                    BatteryMoment {
                        known: true,
                        percent: percent.into(),
                        weekday: weekday.into(),
                        hour: hour.into(),
                        minute: minute.into(),
                    }
                })
        });
        editor.set_story(self.battery.story());
        editor.set_revision(editor.get_revision().wrapping_add(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Thursday 1 January 1970 plus 100 days, at noon.
    const NOW: i64 = 100 * DAY + 12 * 60;

    fn point(ago: i64, percent: u8) -> BatteryPoint {
        BatteryPoint {
            at: NOW - ago,
            percent,
            charging: false,
            gap: false,
        }
    }

    fn history(points: Vec<BatteryPoint>, time_left: Option<u32>) -> BatteryHistory {
        BatteryHistory {
            name: "m".to_owned(),
            now: NOW,
            points,
            time_left,
            ..BatteryHistory::default()
        }
    }

    #[test]
    fn nothing_seen_draws_nothing() {
        let chart = Chart::new(&history(Vec::new(), None));
        assert_eq!(chart.line("level", 100, 100), "");
        assert_eq!(chart.line("area", 100, 100), "");
        assert!(chart.moment(0.5).is_none());
        let view = BatteryView::default();
        assert_eq!((view.story().percent, view.story().drawn), (-1, false));
    }

    #[test]
    fn the_level_goes_from_edge_to_edge_and_is_read_back() {
        // Seen for 10 days: only 7 show, from the level it had then.
        let chart = Chart::new(&history(vec![point(10 * DAY, 100), point(DAY, 40)], None));
        assert_eq!(chart.line("level", 700, 100), "M 0 0 L 600 60 L 700 60 ");
        assert_eq!(chart.moment(1.0), Some((NOW, 40)));
        assert_eq!(chart.moment(0.0).unwrap().1, 100);
        assert_eq!(chart.line("ahead", 700, 100), "", "no estimate");
    }

    #[test]
    fn a_charge_and_a_time_not_seen_have_their_own_lines() {
        let charging = BatteryPoint {
            charging: true,
            ..point(DAY, 20)
        };
        let after = BatteryPoint {
            gap: true,
            ..point(DAY / 2, 80)
        };
        let chart = Chart::new(&history(vec![point(2 * DAY, 60), charging, after], None));
        assert_eq!(chart.line("level", 400, 100), "M 0 40 L 200 80 M 300 20 L 400 20 ");
        assert_eq!(chart.line("charge", 400, 100), "", "not seen going up: the PC was off");
        assert_eq!(chart.line("gap", 400, 100), "M 200 80 L 300 20 ");
    }

    #[test]
    fn what_is_left_goes_down_to_the_day_to_charge_it() {
        let two_days = u32::try_from(2 * DAY).unwrap();
        let view = BatteryView {
            name: "m".to_owned(),
            seen: Some((Some(60), false)),
            history: history(vec![point(2 * DAY, 80), point(DAY, 60)], Some(two_days)),
        };
        // 15 % after three quarters of it: a day and a half from now, at midnight.
        let chart = Chart::new(&view.history);
        assert_eq!(chart.low_at, Some(NOW + 3 * DAY / 2));
        assert_eq!(chart.to, NOW + 3 * DAY / 2);
        assert!(chart.line("ahead", 700, 100).starts_with("M "));
        let story = view.story();
        assert_eq!(story.days_left, 2);
        // The 101st day is a Saturday.
        assert_eq!((local(NOW).0, story.weekday), (6, 1));
        let days = chart.days();
        assert_eq!(days.iter().filter(|day| day.today).count(), 1);
        assert!(days.windows(2).all(|pair| pair[1].weekday == (pair[0].weekday + 1) % 7));
    }

    #[test]
    fn a_low_battery_is_to_be_charged_before_it_is_empty() {
        let view = BatteryView {
            name: "m".to_owned(),
            seen: Some((Some(10), false)),
            history: history(vec![point(DAY, 10)], Some(60)),
        };
        assert_eq!(view.story().days_left, 0);
        assert_eq!(Chart::new(&view.history).to, NOW);
    }
}
