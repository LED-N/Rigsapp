//! How long the batteries last: what the service remembers of their levels, and what it makes
//! of it. Pure logic: no I/O, no clock; the service tells it what it knows at the moments it
//! already wakes up for (a level heard, the slow reading), and keeps [`History`] in a file.
//!
//! A sample is kept when a level changes, with the minutes the device was in use since the one
//! before: linked to the PC and not charging. A mouse asleep is not in use.
//!
//! What was not seen is never guessed: a level that changed while the PC was off or asleep is a
//! *gap*. It shows, and counts for how the days go by, not for what an hour of use costs. No
//! estimate comes before enough was seen ([`ENOUGH_DROP`], [`ENOUGH_USE`]…).
//!
//! Devices are known by their name, as everywhere in the service: two of the same model at once
//! count as one, the first that is linked.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

const MINUTE: i64 = 60;
const DAY: i64 = 24 * 60;

/// The samples kept: enough for the days shown and for the estimates.
const KEPT: i64 = 15 * DAY;
const MOST_SAMPLES: usize = 3000;
/// The days told to who asks.
const SHOWN: i64 = 7 * DAY;
const MOST_SHOWN: usize = 400;
/// The devices kept: past this, the one not heard for the longest goes.
const MOST_DEVICES: usize = 32;

/// Longer than this between two looks at a linked device, in seconds: the PC slept. The slow
/// reading looks every 5 minutes.
const LONGEST_LOOK: i64 = 10 * MINUTE;
/// A level that goes up by this much without charging is the battery resting, or the device
/// rounding. More: it was charged out of sight.
const REST: u8 = 3;
/// A level guessed from a voltage moves by itself: smaller falls are not believed.
const GUESSED_STEP: u8 = 3;

/// What an estimate needs: percent lost, in so many times, over so much use (minutes).
const ENOUGH_DROP: u32 = 8;
const ENOUGH_FALLS: u32 = 3;
const ENOUGH_USE: i64 = 3 * 60;
/// … and over so many days, for how the days go by.
const ENOUGH_DAYS: i64 = 2 * DAY;

/// Wear: what this much of the battery gave, each time it was spent…
const STRETCH: u32 = 20;
/// … the first times and the last ones: two full charges each…
const STRETCHES: usize = 10;
/// … this far apart at least.
const WEAR_AFTER: i64 = 90 * DAY;
/// Worn once a full charge lasts less than this share of what it did.
const WORN: f64 = 0.75;

/// What the service knows of a device now.
#[derive(Debug, Clone, Copy)]
pub struct Look<'a> {
    pub name: &'a str,
    pub percent: u8,
    /// The level is guessed from a voltage.
    pub guessed: bool,
    pub charging: bool,
    /// It is linked: awake, and in use unless it charges.
    pub linked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Packed", into = "Packed")]
pub struct Sample {
    /// Minutes since 1970, UTC.
    pub at: i64,
    pub percent: u8,
    pub charging: bool,
    /// The level changed out of sight since the sample before.
    pub gap: bool,
    /// Minutes of use since the sample before.
    used: u32,
}

/// `[at, percent, used, 1: charging, 2: gap]`: there are hundreds of them in the file.
type Packed = (i64, u8, u32, u8);

impl From<Packed> for Sample {
    fn from((at, percent, used, flags): Packed) -> Self {
        Self {
            at,
            percent: percent.min(100),
            charging: flags & 1 != 0,
            gap: flags & 2 != 0,
            used,
        }
    }
}

impl From<Sample> for Packed {
    fn from(sample: Sample) -> Self {
        let flags = u8::from(sample.charging) | u8::from(sample.gap) << 1;
        (sample.at, sample.percent, sample.used, flags)
    }
}

/// Some of the battery, spent in sight.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Stretch {
    at: i64,
    drop: u32,
    used: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Device {
    name: String,
    samples: Vec<Sample>,
    /// Seconds of use since the last sample.
    #[serde(default)]
    used: i64,
    /// The first [`STRETCHES`], the last ones, and the one being spent.
    #[serde(default)]
    first: Vec<Stretch>,
    #[serde(default)]
    last: Vec<Stretch>,
    #[serde(default)]
    current: Stretch,
    /// When it was last seen linked, in seconds; `None`: not linked.
    #[serde(skip)]
    seen: Option<i64>,
    /// The level was followed since the last sample.
    #[serde(skip)]
    followed: bool,
}

/// What is told of a device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Story {
    /// The last days, oldest first; the first may be older: the level they began with.
    pub samples: Vec<Sample>,
    /// Minutes of use left.
    pub use_left: Option<u32>,
    /// Minutes until it is empty, used as these last days.
    pub time_left: Option<u32>,
    /// Minutes of use a full charge gives, and gave at first if it is worn.
    pub full_use: Option<u32>,
    pub full_use_before: Option<u32>,
    /// It has been followed for long enough to tell whether it wears out.
    pub wear_known: bool,
}

/// Every device's. The file is this, in JSON.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct History {
    #[serde(default)]
    devices: Vec<Device>,
}

impl History {
    /// Takes in what is known at `now` (seconds since 1970, UTC). `true`: a sample was added.
    pub fn look<'a>(&mut self, now: i64, looks: impl IntoIterator<Item = Look<'a>>) -> bool {
        let mut looks: Vec<Look> = looks.into_iter().filter(|look| look.percent <= 100).collect();
        looks.sort_by_key(|look| !look.linked);
        let mut told = BTreeSet::new();
        let mut added = false;
        for look in looks {
            if !told.insert(look.name) {
                continue;
            }
            let place = self.devices.iter().position(|device| device.name == look.name);
            let device = match place {
                Some(place) => &mut self.devices[place],
                None if look.linked => {
                    self.make_room();
                    self.devices.push(Device::new(look.name));
                    let place = self.devices.len() - 1;
                    &mut self.devices[place]
                }
                None => continue,
            };
            added |= device.look(now, &look);
        }
        // Unplugged with its receiver.
        for device in &mut self.devices {
            if !told.contains(device.name.as_str()) {
                device.seen = None;
            }
        }
        added
    }

    /// The PC slept: what changed meanwhile was not seen.
    pub fn interrupted(&mut self) {
        for device in &mut self.devices {
            (device.seen, device.followed) = (None, false);
        }
    }

    pub fn story(&self, name: &str, now: i64) -> Option<Story> {
        let device = self.devices.iter().find(|device| device.name == name)?;
        Some(device.story(now.div_euclid(MINUTE)))
    }

    fn make_room(&mut self) {
        while self.devices.len() >= MOST_DEVICES {
            let last_heard = |device: &Device| device.samples.last().map_or(0, |sample| sample.at);
            let oldest = (0..self.devices.len()).min_by_key(|&at| last_heard(&self.devices[at]));
            self.devices.remove(oldest.unwrap_or(0));
        }
    }
}

impl Device {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            samples: Vec::new(),
            used: 0,
            first: Vec::new(),
            last: Vec::new(),
            current: Stretch::default(),
            seen: None,
            followed: false,
        }
    }

    fn look(&mut self, now: i64, look: &Look) -> bool {
        if let Some(seen) = self.seen.take() {
            if (0..=LONGEST_LOOK).contains(&(now - seen)) {
                if self.samples.last().is_some_and(|sample| !sample.charging) {
                    self.used += now - seen;
                }
            } else {
                // The PC slept, or its clock was set.
                self.followed = false;
            }
        }
        if !look.linked {
            return false;
        }
        self.seen = Some(now);
        let at = now.div_euclid(MINUTE);
        let Some(&before) = self.samples.last() else {
            self.add(at, look, false);
            return true;
        };
        let idle = !before.charging && !look.charging;
        let rise = look.percent.saturating_sub(before.percent);
        let fall = before.percent.saturating_sub(look.percent);
        let same = look.charging == before.charging && look.percent == before.percent;
        if same || (idle && (1..=REST).contains(&rise)) {
            self.followed = true;
            return false;
        }
        if idle && look.guessed && fall > 0 && fall < GUESSED_STEP {
            return false;
        }
        let gap = !self.followed || (idle && rise > 0);
        self.add(at, look, gap);
        true
    }

    fn add(&mut self, at: i64, look: &Look, gap: bool) {
        let sample = Sample {
            at,
            percent: look.percent,
            charging: look.charging,
            gap,
            used: u32::try_from(self.used / MINUTE).unwrap_or(0),
        };
        if let Some(before) = self.samples.last() {
            if at < before.at {
                // The clock was set back: what is ahead of it would never go.
                self.samples.retain(|sample| sample.at <= at);
            } else if let Some((drop, used)) = spent(before, &sample) {
                self.current.drop += drop;
                self.current.used += used;
                if self.current.drop >= STRETCH {
                    let stretch = Stretch { at, ..self.current };
                    self.current = Stretch::default();
                    if self.first.len() < STRETCHES {
                        self.first.push(stretch);
                    }
                    self.last.push(stretch);
                    let extra = self.last.len().saturating_sub(STRETCHES);
                    self.last.drain(..extra);
                }
            }
        }
        self.samples.push(sample);
        self.used = 0;
        self.followed = true;
        // One older sample stays: the level the days kept began with.
        let old = self.samples.partition_point(|sample| sample.at < at - KEPT);
        let extra = self.samples.len().saturating_sub(MOST_SAMPLES);
        self.samples.drain(..old.saturating_sub(1).max(extra));
    }

    fn story(&self, now: i64) -> Story {
        let Some(last) = self.samples.last() else {
            return Story::default();
        };
        let mut story = Story {
            samples: shown(&self.samples, now),
            ..Story::default()
        };
        let level = f64::from(last.percent);
        let Some((cost, step)) = self.cost_of_use() else {
            return story;
        };
        // Used since the level last changed; never more than a usual fall, which would have shown.
        let since = (self.used as f64 / 60.0).min(step / cost);
        let use_left = (level / cost - since).max(0.0);
        story.use_left = Some(whole(use_left));
        story.full_use = Some(whole(100.0 / cost));
        if let Some(pace) = self.pace(now) {
            story.time_left = Some(whole((level / pace).max(use_left)));
        }
        let (Some(first), Some(recent)) = (self.first.last(), self.last.first()) else {
            return story;
        };
        story.wear_known = self.first.len() == STRETCHES && recent.at - first.at >= WEAR_AFTER;
        if let (true, Some(then), Some(lately)) = (story.wear_known, lasted(&self.first), lasted(&self.last)) {
            // These last days agree: it is not one bad week some time ago.
            if lately < WORN * then && 100.0 / cost < WORN * then {
                story.full_use_before = Some(whole(then));
            }
        }
        story
    }

    /// Percent lost for a minute of use, and at a time.
    fn cost_of_use(&self) -> Option<(f64, f64)> {
        let (mut drop, mut falls, mut used) = (0, 0, self.used / MINUTE);
        for pair in self.samples.windows(2) {
            if let Some((lost, minutes)) = spent(&pair[0], &pair[1]) {
                drop += lost;
                falls += u32::from(lost > 0);
                used += i64::from(minutes);
            }
        }
        (drop >= ENOUGH_DROP && falls >= ENOUGH_FALLS && used >= ENOUGH_USE)
            .then(|| (f64::from(drop) / used as f64, f64::from(drop) / f64::from(falls)))
    }

    /// Percent lost for a minute that goes by, used or not. Not the charges, seen or not.
    fn pace(&self, now: i64) -> Option<f64> {
        let last = self.samples.last()?;
        let (mut drop, mut minutes) = (0, 0);
        for pair in self.samples.windows(2) {
            if !pair[0].charging && pair[1].percent <= pair[0].percent {
                drop += u32::from(pair[0].percent - pair[1].percent);
                minutes += pair[1].at - pair[0].at;
            }
        }
        if !last.charging {
            minutes += (now - last.at).max(0);
        }
        (drop >= ENOUGH_DROP && minutes >= ENOUGH_DAYS).then(|| f64::from(drop) / minutes as f64)
    }
}

/// What was spent in sight between two samples: percent, minutes of use.
fn spent(before: &Sample, after: &Sample) -> Option<(u32, u32)> {
    let drop = before.percent.checked_sub(after.percent)?;
    (!before.charging && !after.gap).then_some((u32::from(drop), after.used))
}

/// Minutes of use a full charge gave over `stretches`.
fn lasted(stretches: &[Stretch]) -> Option<f64> {
    let drop: u32 = stretches.iter().map(|stretch| stretch.drop).sum();
    let used: u32 = stretches.iter().map(|stretch| stretch.used).sum();
    (drop > 0).then(|| f64::from(used) * 100.0 / f64::from(drop))
}

fn whole(minutes: f64) -> u32 {
    minutes.round() as u32
}

/// The samples of the days shown, and not more than a drawing needs.
fn shown(samples: &[Sample], now: i64) -> Vec<Sample> {
    let old = samples.partition_point(|sample| sample.at < now - SHOWN);
    let samples = &samples[old.saturating_sub(1)..];
    let mut step = 1;
    loop {
        let mut kept: Vec<Sample> = Vec::new();
        for (place, sample) in samples.iter().enumerate() {
            let turns = |other: &Sample| other.charging != sample.charging || other.gap;
            let matters = place + 1 == samples.len()
                || sample.gap
                || samples.get(place + 1).is_some_and(turns)
                || kept.last().is_none_or(|last| {
                    last.charging != sample.charging || last.percent.abs_diff(sample.percent) >= step
                });
            if matters {
                kept.push(*sample);
            }
        }
        if kept.len() <= MOST_SHOWN {
            return kept;
        }
        if step >= 10 {
            return kept.split_off(kept.len() - MOST_SHOWN);
        }
        step += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 60 * MINUTE;
    const START: i64 = 1_800_000_000;

    /// A device, and the time that goes by for it.
    struct Life {
        history: History,
        now: i64,
        level: f64,
        /// Percent for an hour of use.
        cost: f64,
        guessed: bool,
    }

    impl Life {
        fn new(level: f64, cost: f64) -> Self {
            Self {
                history: History::default(),
                now: START,
                level,
                cost,
                guessed: false,
            }
        }

        fn look(&mut self, linked: bool, charging: bool) -> bool {
            let look = Look {
                name: "Mouse",
                percent: self.level as u8,
                guessed: self.guessed,
                charging,
                linked,
            };
            self.history.look(self.now, [look])
        }

        /// In use, looked at every 5 minutes, as the service does; then asleep.
        fn used(&mut self, hours: i64) {
            self.look(true, false);
            for _ in 0..hours * 12 {
                self.now += 5 * MINUTE;
                self.level -= self.cost / 12.0;
                self.look(true, false);
            }
            self.look(false, false);
        }

        fn charged(&mut self) {
            self.look(true, true);
            while self.level < 100.0 {
                self.now += 5 * MINUTE;
                self.level = (self.level + 5.0).min(100.0);
                self.look(true, true);
            }
            self.look(true, false);
        }

        /// Evenings of 4 hours, charged under 20 %.
        fn days(&mut self, days: i64) {
            for _ in 0..days {
                self.used(4);
                self.now += 20 * HOUR;
                if self.level < 20.0 {
                    self.charged();
                }
            }
        }

        fn story(&self) -> Story {
            self.history.story("Mouse", self.now).unwrap()
        }
    }

    fn close(value: Option<u32>, hours: f64) -> bool {
        value.is_some_and(|minutes| (f64::from(minutes) / 60.0 / hours - 1.0).abs() < 0.1)
    }

    #[test]
    fn nothing_is_estimated_before_enough_is_seen() {
        let mut life = Life::new(90.0, 3.0);
        assert_eq!(life.history.story("Mouse", START), None);
        life.used(2);
        let story = life.story();
        assert_eq!((story.use_left, story.time_left, story.full_use), (None, None, None));
        assert!(story.samples.len() > 3, "but the level shows");
        life.used(2);
        assert!(close(life.story().use_left, 78.0 / 3.0), "{:?}", life.story());
        assert_eq!(life.story().time_left, None, "not two days yet");
    }

    #[test]
    fn use_and_days_have_their_own_pace() {
        let mut life = Life::new(100.0, 3.0);
        life.days(5);
        // 60 % left: 20 hours of use, at 4 hours a day.
        let story = life.story();
        assert!(close(story.use_left, life.level / 3.0), "{story:?}");
        assert!(close(story.full_use, 100.0 / 3.0), "{story:?}");
        assert!(close(story.time_left, life.level / 12.0 * 24.0), "{story:?}");
        assert!(!story.wear_known);
    }

    #[test]
    fn charging_counts_for_nothing_and_shows() {
        let mut life = Life::new(100.0, 5.0);
        life.days(12);
        let story = life.story();
        assert!(close(story.full_use, 20.0), "{story:?}");
        assert!(story.samples.iter().any(|sample| sample.charging));
        assert!(story.samples.iter().all(|sample| !sample.gap));
        assert!(story.samples[1].at >= life.now / MINUTE - SHOWN);
    }

    #[test]
    fn what_changed_while_the_pc_slept_costs_no_use() {
        let mut life = Life::new(100.0, 3.0);
        life.used(4);
        // Used elsewhere: 40 % out of sight. Told by Windows, or seen in the clock.
        life.history.interrupted();
        life.level -= 40.0;
        life.now += 30 * HOUR;
        life.used(4);
        let story = life.story();
        assert_eq!(story.samples.iter().filter(|sample| sample.gap).count(), 1);
        assert!(close(story.full_use, 100.0 / 3.0), "{story:?}");

        life.look(true, false);
        life.now += 8 * HOUR;
        life.level -= 10.0;
        life.look(true, false);
        assert!(life.story().samples.last().unwrap().gap);
        assert!(close(life.story().full_use, 100.0 / 3.0));
    }

    #[test]
    fn a_restart_keeps_everything_but_what_was_not_seen() {
        let mut life = Life::new(100.0, 3.0);
        life.days(3);
        let file = serde_json::to_string(&life.history).unwrap();
        assert!(file.len() < 2000, "{} bytes", file.len());
        let before = life.story();
        life.history = serde_json::from_str(&file).unwrap();
        assert_eq!(life.story(), before);
        life.level -= 6.0;
        life.look(true, false);
        assert!(life.story().samples.last().unwrap().gap);
        // The same level as before it: nothing was missed.
        life.history = serde_json::from_str(&serde_json::to_string(&life.history).unwrap()).unwrap();
        life.look(true, false);
        life.level -= 1.0;
        life.look(true, false);
        assert!(!life.story().samples.last().unwrap().gap);
    }

    #[test]
    fn a_battery_at_rest_is_not_a_charge() {
        let mut life = Life::new(60.0, 3.0);
        life.look(true, false);
        life.level = 62.0;
        assert!(!life.look(true, false));
        // Charged with nothing said of it.
        life.level = 90.0;
        assert!(life.look(true, false));
        assert!(life.story().samples.last().unwrap().gap);
        // Guessed from a voltage: small falls are not believed.
        life.guessed = true;
        life.level = 88.0;
        assert!(!life.look(true, false));
        life.level = 87.0;
        assert!(life.look(true, false));
        assert!(!life.story().samples.last().unwrap().gap);
    }

    #[test]
    fn wear_shows_after_months_and_only_if_it_is_real() {
        let mut life = Life::new(100.0, 3.0);
        life.days(150);
        let story = life.story();
        assert!(story.wear_known);
        assert_eq!(story.full_use_before, None);
        // It now lasts two thirds of what it did.
        life.cost = 4.5;
        life.days(40);
        let story = life.story();
        assert!(close(story.full_use, 100.0 / 4.5), "{story:?}");
        assert!(close(story.full_use_before, 100.0 / 3.0), "{story:?}");
        // Better again (its lights turned down): no longer said.
        life.cost = 3.0;
        life.days(20);
        assert_eq!(life.story().full_use_before, None);
    }

    #[test]
    fn the_file_and_the_answer_stay_small() {
        // A headset that lasts 5 hours, all day long, for a year.
        let mut life = Life::new(100.0, 20.0);
        for _ in 0..365 * 4 {
            life.used(4);
            life.charged();
        }
        let file = serde_json::to_string(&life.history).unwrap();
        assert!(file.len() < 64 * 1024, "{} bytes", file.len());
        assert!(life.story().samples.len() <= MOST_SHOWN);
    }

    #[test]
    fn two_of_a_model_are_the_one_that_is_linked_and_old_ones_go() {
        fn look(name: &str, percent: u8, linked: bool) -> Look<'_> {
            Look {
                name,
                percent,
                guessed: false,
                charging: false,
                linked,
            }
        }
        let mut history = History::default();
        assert!(history.look(START, [look("A", 20, false), look("A", 80, true)]));
        assert!(!history.look(START + 60, [look("A", 20, false), look("A", 80, true)]));
        assert_eq!(history.story("A", START + 60).unwrap().samples.len(), 1);
        for number in 0..40 {
            let name = format!("B{number}");
            history.look(START + number * HOUR, [look(&name, 50, true)]);
        }
        assert_eq!(history.devices.len(), MOST_DEVICES);
        assert_eq!(history.story("A", START), None);
    }

    #[test]
    fn a_clock_set_back_loses_only_what_is_ahead_of_it() {
        let mut life = Life::new(100.0, 3.0);
        life.days(4);
        life.now -= 3 * 24 * HOUR;
        life.level = 50.0;
        life.used(1);
        let story = life.story();
        assert!(story.samples.windows(2).all(|pair| pair[0].at <= pair[1].at));
        assert!(story.samples.last().unwrap().at <= life.now / MINUTE);
    }
}
