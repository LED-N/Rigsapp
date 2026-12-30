//! What a keyboard does by itself: its onboard profiles, read, written and put back. Only the
//! Fnatic STREAK has some for now; [`Onboard`] is what the programs ask, whatever its family.
//!
//! Every write goes through [`Safeguards`]: refused while the maker's app runs, one Rigsapp
//! program at a time, after a new backup of every profile. Only what changes is written, and
//! read back ([`StreakDevice::write_profile`]); what Rigsapp does not understand in a profile
//! is said unknown and left as it is.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_core::light_show::{self, Colour};
use rigsapp_core::macros::Step;
use rigsapp_core::onboard_profile::{
    Competition, OnboardAction, OnboardContent, OnboardDirection, OnboardEffect, OnboardLight, OnboardStyle, Strokes,
};
use rigsapp_hid::Transport;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::fnatic_streak::keys::{self, FN_LAYER, KeyAction, Stroke};
use rigsapp_hid::fnatic_streak::{
    self as streak, Direction, Effect, FadeStyle, Format, MemoryBackup, ProfileImage, Shape, Stop, StreakDevice, Style,
};
use rigsapp_hid::key_colours::KeyColours;

use crate::safeguards::Safeguards;
use crate::{Error, backups};

/// One profile of a keyboard, as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardRead {
    /// From 1.
    pub profile: u8,
    pub content: OnboardContent,
    /// How many profiles there are.
    pub profiles: u8,
    /// The one in use, from 1.
    pub active: u8,
    /// The keys that can do something else: their ids, and the HID usage each one types.
    pub can_change: BTreeMap<String, u8>,
}

/// The keyboard asked for, in the device base and among those plugged in.
#[derive(Clone, Copy)]
pub struct Unit<'a> {
    pub spec: &'a DeviceSpec,
    /// Its USB serial number, as Windows knows it.
    pub id: Option<&'a str>,
}

/// The onboard profiles of an open keyboard. They are numbered from 1.
pub trait Onboard {
    /// Only reads. `profile`: `None`, the one in use.
    fn read(&mut self, spec: &DeviceSpec, profile: Option<u8>) -> Result<OnboardRead, Error>;

    /// **Writes** `content` in profile `profile`; the one in use stays the same. Returns the
    /// backup taken before; `None`: the profile already was so.
    fn store(
        &mut self,
        unit: Unit,
        profile: u8,
        content: &OnboardContent,
        guards: &Safeguards,
    ) -> Result<Option<PathBuf>, Error>;

    /// **Writes** profile `profile` as it was before Rigsapp first wrote in this keyboard.
    /// Returns the backup taken before; `None`: it already was so.
    fn restore(&mut self, unit: Unit, profile: u8, guards: &Safeguards) -> Result<Option<PathBuf>, Error>;

    /// Saves every profile, changing nothing.
    fn backup(&mut self, unit: Unit, guards: &Safeguards) -> Result<PathBuf, Error>;

    /// Profile `profile` becomes the one in use, as with the keyboard's own keys.
    fn choose(&mut self, profile: u8) -> Result<(), Error>;
}

/// The backup from before Rigsapp first wrote in this keyboard.
pub fn original(unit: Unit, guards: &Safeguards) -> Option<PathBuf> {
    backups::original(guards.backup_dir(), &unit.spec.name, unit.id)
}

impl<T: Transport> Onboard for StreakDevice<T> {
    fn read(&mut self, spec: &DeviceSpec, profile: Option<u8>) -> Result<OnboardRead, Error> {
        let format = self.format()?;
        let table = Table::read(self, spec)?;
        let active = self.active_profile()?;
        let profile = profile.unwrap_or(active);
        check_number(profile)?;
        let image = self.read_profile(profile, &table.numbers())?;
        Ok(OnboardRead {
            profile,
            content: table.profile_of(&image, format),
            profiles: streak::PROFILES,
            active,
            can_change: table
                .numbers
                .iter()
                .filter_map(|(id, &number)| Some((id.clone(), keys::usage_of_key(number)?)))
                .collect(),
        })
    }

    fn store(
        &mut self,
        unit: Unit,
        profile: u8,
        content: &OnboardContent,
        guards: &Safeguards,
    ) -> Result<Option<PathBuf>, Error> {
        check_number(profile)?;
        guards.refuse_if_vendor_app_runs(unit.spec.vendor_id)?;
        let _alone = guards.lock()?;
        let format = self.format()?;
        let table = Table::read(self, unit.spec)?;
        content.check(|key| table.numbers.contains_key(key))?;
        let before = self.read_profile(profile, &table.numbers())?;
        let mut image = before.clone();
        table.fill(&mut image, content, format)?;
        if image == before {
            return Ok(None);
        }
        let (path, backup) =
            backups::take_streak_backup(self, unit.spec, unit.id, &table.numbers(), guards.backup_dir())?;
        self.write_profile(profile, &image, &before, &backup)?;
        Ok(Some(path))
    }

    fn restore(&mut self, unit: Unit, profile: u8, guards: &Safeguards) -> Result<Option<PathBuf>, Error> {
        check_number(profile)?;
        guards.refuse_if_vendor_app_runs(unit.spec.vendor_id)?;
        let _alone = guards.lock()?;
        let original = original(unit, guards).ok_or("no backup of this keyboard from before Rigsapp wrote in it")?;
        let original = MemoryBackup::from_text(&std::fs::read_to_string(original)?)?;
        let major = self.firmware()?.major.to_string();
        let saved = original
            .identity
            .firmware
            .as_deref()
            .and_then(|firmware| firmware.split('.').next());
        if saved != Some(major.as_str()) {
            return Err("this backup is from another kind of firmware: its settings would mean something else".into());
        }
        let table = Table::read(self, unit.spec)?;
        let before = self.read_profile(profile, &table.numbers())?;
        if original.memory.profile(profile) == Some(&before) {
            return Ok(None);
        }
        let (path, backup) =
            backups::take_streak_backup(self, unit.spec, unit.id, &table.numbers(), guards.backup_dir())?;
        self.restore_profile(profile, &original, &before, &backup)?;
        Ok(Some(path))
    }

    fn backup(&mut self, unit: Unit, guards: &Safeguards) -> Result<PathBuf, Error> {
        let table = Table::read(self, unit.spec)?;
        let numbers = table.numbers();
        Ok(backups::take_streak_backup(self, unit.spec, unit.id, &numbers, guards.backup_dir())?.0)
    }

    fn choose(&mut self, profile: u8) -> Result<(), Error> {
        check_number(profile)?;
        Ok(self.use_profile(profile)?)
    }
}

fn check_number(profile: u8) -> Result<(), Error> {
    if (1..=streak::PROFILES).contains(&profile) {
        Ok(())
    } else {
        Err(format!("profile {profile}: 1 to {}", streak::PROFILES).into())
    }
}

/// The keys of a STREAK that a profile can change.
struct Table<'a> {
    spec: &'a DeviceSpec,
    /// Their numbers, by id.
    numbers: BTreeMap<String, u8>,
}

impl<'a> Table<'a> {
    fn read<T: Transport>(streak: &mut StreakDevice<T>, spec: &'a DeviceSpec) -> Result<Self, Error> {
        // The device's file describes the ISO board.
        let shape = streak.shape()?.unwrap_or(Shape::Iso);
        let numbers = spec
            .keys
            .iter()
            .filter_map(|key| Some((key.id.clone(), keys::key_of(key.led, shape)?)))
            .collect();
        Ok(Self { spec, numbers })
    }

    fn numbers(&self) -> Vec<u8> {
        self.numbers.values().copied().collect()
    }

    fn id_of(&self, number: u8) -> Option<&String> {
        self.numbers
            .iter()
            .find(|&(_, &known)| known == number)
            .map(|(id, _)| id)
    }

    fn profile_of(&self, image: &ProfileImage, format: Format) -> OnboardContent {
        let mut profile = OnboardContent::default();
        if let Some(effect) = Effect::parse(&image.lighting, format) {
            let light = light_of(&effect);
            profile.light = light.check().is_ok().then_some(light);
            if let Effect::Still(colours) = effect {
                let lit = self.spec.keys.iter().filter_map(|key| {
                    let colour = colours.get(key.led).filter(|&colour| colour != Rgb::BLACK)?;
                    Some((key.id.clone(), Colour(colour.to_bytes())))
                });
                profile.colours = lit.collect();
            }
        }
        for with_fn in [false, true] {
            for (id, number) in &self.numbers {
                let number = number + if with_fn { FN_LAYER } else { 0 };
                let action = image.keys.get(&number).map(|bytes| self.action_of(bytes));
                if let Some(Some(action)) = action {
                    profile.layer_mut(with_fn).insert(id.clone(), action);
                }
            }
        }
        profile.competition = streak::Competition::parse(&image.competition).map(|competition| Competition {
            off: competition
                .off
                .iter()
                .filter_map(|&key| self.id_of(key).cloned())
                .collect(),
            colour: Colour(competition.colour.to_bytes()),
            random: competition.random,
            brightness: competition.brightness.map(shown_level),
        });
        profile
    }

    /// `None`: the key does its own thing.
    fn action_of(&self, bytes: &[u8]) -> Option<OnboardAction> {
        let known = match KeyAction::parse(bytes) {
            Some(KeyAction::Own) => return None,
            Some(KeyAction::Key(key)) => self.id_of(key).map(|key| OnboardAction::Key { key: key.clone() }),
            Some(KeyAction::Macro(strokes)) => strokes_of(&strokes).map(|strokes| OnboardAction::Macro { strokes }),
            None => None,
        };
        Some(known.unwrap_or(OnboardAction::Unknown))
    }

    /// Puts `wanted`, checked, in `image`. What already means the same keeps its bytes.
    fn fill(&self, image: &mut ProfileImage, wanted: &OnboardContent, format: Format) -> Result<(), String> {
        let before = Effect::parse(&image.lighting, format);
        if let Some(light) = &wanted.light {
            let mut still = match &before {
                Some(Effect::Still(colours)) => KeyColours::clone(colours),
                _ => KeyColours::default(),
            };
            for key in &self.spec.keys {
                let Colour([red, green, blue]) = wanted.colours.get(&key.id).copied().unwrap_or_default();
                still.set(key.led, Rgb::new(red, green, blue));
            }
            let effect = effect_of(light, still);
            if !effect.is_valid() {
                return Err("this keyboard does not take this lighting".to_owned());
            }
            if before.as_ref() != Some(&effect) {
                image.lighting = effect.to_bytes(format);
            }
        }
        for with_fn in [false, true] {
            let layer = wanted.layer(with_fn);
            for (id, number) in &self.numbers {
                let action = match layer.get(id) {
                    None => KeyAction::Own,
                    Some(OnboardAction::Unknown) => continue,
                    Some(OnboardAction::Key { key }) => {
                        KeyAction::Key(*self.numbers.get(key).ok_or_else(|| format!("no key \"{key}\""))?)
                    }
                    Some(OnboardAction::Macro { strokes }) => {
                        KeyAction::Macro(key_strokes(strokes).map_err(|error| format!("key \"{id}\": {error}"))?)
                    }
                };
                if !action.is_valid() {
                    return Err(format!("key \"{id}\": this keyboard does not take this action"));
                }
                let number = number + if with_fn { FN_LAYER } else { 0 };
                let Some(bytes) = image.keys.get_mut(&number) else {
                    if action == KeyAction::Own {
                        continue;
                    }
                    return Err(format!("key \"{id}\": the keyboard does not say what it does now"));
                };
                if KeyAction::parse(bytes).as_ref() != Some(&action) {
                    *bytes = action.to_bytes();
                }
            }
        }
        let before = streak::Competition::parse(&image.competition);
        if let (Some(wanted), Some(before)) = (&wanted.competition, before) {
            let Colour([red, green, blue]) = wanted.colour;
            // The keys this keyboard does not have stay as they are.
            let others = before.off.iter().copied().filter(|&key| self.id_of(key).is_none());
            let next = streak::Competition {
                off: others
                    .chain(wanted.off.iter().filter_map(|id| self.numbers.get(id).copied()))
                    .collect(),
                colour: Rgb::new(red, green, blue),
                random: wanted.random,
                // As this firmware has it: with or without.
                brightness: before.brightness.map(|level| match wanted.brightness {
                    Some(wanted) if wanted != shown_level(level) => wanted,
                    _ => level,
                }),
            };
            if next != before {
                image.competition = next.to_bytes();
            }
        }
        Ok(())
    }
}

/// The brightness of the competition mode as the page has it, whatever the keyboard kept.
fn shown_level(level: u8) -> u8 {
    level.clamp(1, streak::MAX_COMPETITION_BRIGHTNESS)
}

/// `None`: something a macro of Rigsapp never does.
fn strokes_of(strokes: &[Stroke]) -> Option<Strokes> {
    let mut steps = Vec::new();
    for stroke in strokes {
        if stroke.after_ms > 0 {
            steps.push(Step::Wait { ms: stroke.after_ms });
        }
        steps.push(Step::Key {
            usage: keys::usage_of_key(stroke.key)?,
            down: stroke.down,
        });
    }
    let strokes = Strokes(steps);
    strokes.check().is_ok().then_some(strokes)
}

fn key_strokes(strokes: &Strokes) -> Result<Vec<Stroke>, String> {
    let mut after_ms = 0;
    let mut out = Vec::new();
    for step in strokes.clone().tidy().0 {
        match step {
            Step::Wait { ms } => after_ms = ms,
            Step::Key { usage, down } => out.push(Stroke {
                key: keys::key_with_usage(usage).ok_or("its macro presses a key this keyboard cannot send")?,
                down,
                after_ms: std::mem::take(&mut after_ms),
            }),
            _ => return Err("a macro of this keyboard only presses keys".to_owned()),
        }
    }
    Ok(out)
}

pub(crate) fn effect_of(light: &OnboardLight, still: KeyColours) -> Effect {
    let rgb = |Colour([red, green, blue]): Colour| Rgb::new(red, green, blue);
    let (speed, on_release) = (light.speed, light.on_release);
    let style = match light.style() {
        OnboardStyle::Chosen => Style::One(light.stops.first().map_or(Rgb::BLACK, |stop| rgb(stop.colour))),
        OnboardStyle::Rainbow => Style::Rainbow,
        OnboardStyle::Random => Style::Random,
    };
    let direction = match light.direction {
        OnboardDirection::Right => Direction::Right,
        OnboardDirection::Left => Direction::Left,
        OnboardDirection::Down => Direction::Down,
        OnboardDirection::Up => Direction::Up,
    };
    let stops = || {
        let stops = light.stops.iter();
        stops
            .map(|stop| Stop {
                colour: rgb(stop.colour),
                at: stop.at,
            })
            .collect()
    };
    match light.effect {
        OnboardEffect::Still => Effect::Still(Box::new(still)),
        OnboardEffect::Gradient => Effect::Gradient(stops()),
        OnboardEffect::Pulse => Effect::Pulse { style, speed },
        OnboardEffect::Fade => Effect::Fade {
            style: match style {
                Style::One(_) => FadeStyle::Listed(stops()),
                Style::Rainbow => FadeStyle::Rainbow,
                Style::Random => FadeStyle::Random,
            },
            speed,
        },
        OnboardEffect::Wave => Effect::Wave {
            style,
            speed,
            direction,
        },
        OnboardEffect::Rain => Effect::Rain {
            style,
            speed,
            direction,
        },
        OnboardEffect::Reactive => Effect::Reactive {
            style,
            speed,
            on_release,
        },
        OnboardEffect::Ripple => Effect::Ripple {
            style,
            speed,
            on_release,
        },
    }
}

fn light_of(effect: &Effect) -> OnboardLight {
    // What the effect does not have keeps the usual value.
    let mut light = OnboardLight::default();
    let to_stops = |stops: &[Stop]| -> Vec<light_show::Stop> {
        let stops = stops.iter().map(|stop| light_show::Stop {
            at: stop.at,
            colour: Colour(stop.colour.to_bytes()),
        });
        stops.collect()
    };
    let set_style = |light: &mut OnboardLight, style: &Style| match style {
        Style::One(colour) => {
            light.style = OnboardStyle::Chosen;
            light.stops[0].colour = Colour(colour.to_bytes());
        }
        Style::Rainbow => light.style = OnboardStyle::Rainbow,
        Style::Random => light.style = OnboardStyle::Random,
    };
    let to_direction = |direction: &Direction| match direction {
        Direction::Right => OnboardDirection::Right,
        Direction::Left => OnboardDirection::Left,
        Direction::Down => OnboardDirection::Down,
        Direction::Up => OnboardDirection::Up,
    };
    match effect {
        Effect::Still(_) => {}
        Effect::Gradient(stops) => (light.effect, light.stops) = (OnboardEffect::Gradient, to_stops(stops)),
        Effect::Pulse { style, speed } => {
            (light.effect, light.speed) = (OnboardEffect::Pulse, *speed);
            set_style(&mut light, style);
        }
        Effect::Fade { style, speed } => {
            (light.effect, light.speed) = (OnboardEffect::Fade, *speed);
            match style {
                FadeStyle::Listed(stops) => light.stops = to_stops(stops),
                FadeStyle::Rainbow => light.style = OnboardStyle::Rainbow,
                FadeStyle::Random => light.style = OnboardStyle::Random,
            }
        }
        Effect::Wave {
            style,
            speed,
            direction,
        }
        | Effect::Rain {
            style,
            speed,
            direction,
        } => {
            light.effect = if matches!(effect, Effect::Wave { .. }) {
                OnboardEffect::Wave
            } else {
                OnboardEffect::Rain
            };
            (light.speed, light.direction) = (*speed, to_direction(direction));
            set_style(&mut light, style);
        }
        Effect::Reactive {
            style,
            speed,
            on_release,
        }
        | Effect::Ripple {
            style,
            speed,
            on_release,
        } => {
            light.effect = if matches!(effect, Effect::Reactive { .. }) {
                OnboardEffect::Reactive
            } else {
                OnboardEffect::Ripple
            };
            (light.speed, light.on_release) = (*speed, *on_release);
            set_style(&mut light, style);
        }
    }
    light
}

#[cfg(test)]
mod tests {
    use rigsapp_core::device_db::DeviceDb;
    use rigsapp_core::light_show::Stop as Place;
    use rigsapp_hid::fake::SimulatedStreak;

    use super::*;
    use crate::test_support::{TempDir, lock_name, safeguards};

    fn spec() -> DeviceSpec {
        DeviceDb::builtin().unwrap().find_id("ministreak").unwrap().clone()
    }

    fn key(key: &str) -> OnboardAction {
        OnboardAction::Key { key: key.to_owned() }
    }

    fn whole(content: &mut OnboardContent) {
        content.light = Some(OnboardLight::default());
        content.colours = BTreeMap::from([
            ("a".to_owned(), Colour([1, 2, 3])),
            ("space".to_owned(), Colour([9; 3])),
        ]);
        content.normal.insert("capslock".to_owned(), key("esc"));
        let strokes = "+E0 +06 ~20 -06 -E0".parse().unwrap();
        content
            .function
            .insert("a".to_owned(), OnboardAction::Macro { strokes });
        let competition = content.competition.as_mut().unwrap();
        competition.off.insert("leftwin".to_owned());
        competition.colour = Colour([0xFF, 0, 0]);
    }

    #[test]
    fn a_profile_is_written_after_a_backup_and_put_back() {
        for simulated in [SimulatedStreak::mini(), SimulatedStreak::second()] {
            let (spec, folder) = (spec(), TempDir::new("onboard"));
            let guards = safeguards(&folder.0, "onboard");
            let unit = Unit { spec: &spec, id: None };
            let before = simulated.profiles.clone();
            let mut streak = StreakDevice::new(simulated);
            assert!(streak.restore(unit, 2, &guards).is_err(), "never written: no backup");

            let read = streak.read(&spec, None).unwrap();
            assert_eq!((read.profile, read.active, read.profiles), (1, 1, 4));
            assert!(read.content.normal.is_empty() && read.content.function.is_empty());
            assert_eq!(read.content.light.as_ref().unwrap().effect, OnboardEffect::Wave);
            assert!(!read.can_change.contains_key("fnlock") && !read.can_change.contains_key("plate"));
            assert_eq!(
                streak.store(unit, 2, &read.content, &guards).unwrap(),
                None,
                "nothing to change"
            );
            assert_eq!(streak.transport().stored, 0);

            let mut content = read.content;
            whole(&mut content);
            let backup = streak.store(unit, 2, &content, &guards).unwrap().unwrap();
            assert!(backup.to_string_lossy().ends_with("_original.toml"), "{backup:?}");
            assert_eq!(streak.transport().stored, 4, "lighting, competition and two keys");
            let again = streak.read(&spec, Some(2)).unwrap();
            assert_eq!((again.active, &again.content), (1, &content));
            assert_eq!(streak.store(unit, 2, &content, &guards).unwrap(), None);
            for other in [0, 2, 3] {
                assert_eq!(streak.transport().profiles[other], before[other]);
            }

            assert!(streak.restore(unit, 2, &guards).unwrap().is_some());
            assert_eq!(streak.transport().profiles, before);
            assert_eq!(streak.restore(unit, 2, &guards).unwrap(), None);
            assert_eq!(folder.files().len(), 2);
            assert!(streak.transport().unknown.is_empty());

            streak.choose(3).unwrap();
            assert_eq!(streak.read(&spec, None).unwrap().profile, 3);
            assert!(streak.choose(5).is_err() && streak.read(&spec, Some(0)).is_err());
        }
    }

    #[test]
    fn every_effect_of_the_page_is_kept() {
        let (spec, folder) = (spec(), TempDir::new("onboard-effects"));
        let guards = safeguards(&folder.0, "onboard-effects");
        let unit = Unit { spec: &spec, id: None };
        let mut streak = StreakDevice::new(SimulatedStreak::mini());
        let mut content = streak.read(&spec, Some(1)).unwrap().content;
        for effect in OnboardEffect::ALL {
            for &style in effect
                .styles()
                .iter()
                .chain(effect.styles().is_empty().then_some(&OnboardStyle::Chosen))
            {
                let place = |at, red| Place {
                    at,
                    colour: Colour([red, 0, 7]),
                };
                let light = OnboardLight {
                    effect,
                    style,
                    stops: vec![place(0, 1), place(40, 2), place(100, 3)],
                    speed: 30,
                    direction: OnboardDirection::Up,
                    on_release: true,
                };
                content.light = Some(light.clone());
                streak.store(unit, 1, &content, &guards).unwrap();
                let kept = streak.read(&spec, Some(1)).unwrap().content.light.unwrap();
                assert_eq!((kept.effect, kept.style()), (effect, style));
                if effect.has_speed() {
                    assert_eq!(kept.speed, 30);
                }
                if effect.has_direction() {
                    assert_eq!(kept.direction, OnboardDirection::Up);
                }
                assert_eq!(kept.on_release, effect.reacts());
                let used = light.colours_used();
                assert_eq!(kept.stops[..used], light.stops[..used], "{effect:?} {style:?}");
            }
        }
    }

    #[test]
    fn what_is_not_understood_is_left_alone() {
        let (spec, folder) = (spec(), TempDir::new("onboard-unknown"));
        let guards = safeguards(&folder.0, "onboard-unknown");
        let unit = Unit { spec: &spec, id: None };
        let mut simulated = SimulatedStreak::mini();
        // The A key (US Q, number 31): a type Rigsapp does not know; a lighting of another kind.
        let property = 0x0A + keys::key_with_usage(0x14).unwrap();
        simulated.profiles[0].insert(property, vec![9, 1, 2, 3]);
        simulated.profiles[0].insert(0x02, vec![0x77, 1]);
        let mut streak = StreakDevice::new(simulated);
        let mut content = streak.read(&spec, Some(1)).unwrap().content;
        assert_eq!(content.light, None);
        assert_eq!(
            content.normal,
            BTreeMap::from([("a".to_owned(), OnboardAction::Unknown)])
        );
        content.normal.insert("z".to_owned(), key("e"));
        assert!(streak.store(unit, 1, &content, &guards).unwrap().is_some());
        assert_eq!(streak.transport().stored, 1);
        assert_eq!(streak.transport().profiles[0][&property], [9, 1, 2, 3]);

        content.normal.insert("fnlock".to_owned(), key("e"));
        assert!(streak.store(unit, 1, &content, &guards).is_err());
        assert_eq!(streak.transport().stored, 1);
    }

    #[test]
    fn nothing_is_written_while_the_maker_s_app_runs_nor_from_another_firmware() {
        let (spec, folder) = (spec(), TempDir::new("onboard-refused"));
        let unit = Unit { spec: &spec, id: None };
        let refusing = Safeguards::new(
            folder.0.clone(),
            |_| Ok(Some("Fnatic OP")),
            lock_name("onboard-refused"),
        );
        let mut streak = StreakDevice::new(SimulatedStreak::mini());
        let mut content = streak.read(&spec, None).unwrap().content;
        whole(&mut content);
        let refused = streak.store(unit, 1, &content, &refusing).unwrap_err();
        assert!(refused.to_string().contains("Fnatic OP"));
        assert_eq!((streak.transport().stored, folder.files().len()), (0, 0));

        let guards = safeguards(&folder.0, "onboard-refused");
        streak.store(unit, 1, &content, &guards).unwrap();
        let mut updated = StreakDevice::new(SimulatedStreak::second());
        assert!(updated.restore(unit, 1, &guards).is_err());
        assert_eq!(updated.transport().stored, 0);
    }
}
