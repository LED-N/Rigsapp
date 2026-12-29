//! The profiles a keyboard keeps in its own memory, as the keyboard page shows and changes them.
//! The changes wait here, profile by profile, until the user has them written. No I/O, no
//! window: tested on its own.

use std::collections::BTreeMap;

use rigsapp_core::actions::Trigger;
use rigsapp_core::light_show::{Colour, Stop};
use rigsapp_core::macros::{Macro, Step};
use rigsapp_core::onboard_profile::{
    MAX_COLOURS, OnboardAction, OnboardContent, OnboardDirection, OnboardEffect, OnboardLight, OnboardStyle, Strokes,
};
use rigsapp_ipc::{OnboardDetails, ReplyBody, RequestBody};
use slint::{Color, SharedString};

use super::keyboard::{Chosen, is_light};
use super::setup::{Names, action};
use crate::keys::modifier_bit;
use crate::{KeyCap, KeyShortcut, LightStop, MouseAction, OnboardCard, OnboardStrip};

/// The longest macro written key by key in the list of changed keys.
const LISTED_KEYS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Part {
    #[default]
    Lighting,
    Keys,
    Competition,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Busy {
    #[default]
    No,
    Reading,
    Writing,
}

/// A macro of the user's asked for, to be given to these keys once it is here.
#[derive(Debug)]
struct Awaited {
    name: String,
    keys: Vec<String>,
    profile: u8,
    with_fn: bool,
}

#[derive(Debug, Default)]
pub struct OnboardView {
    details: Option<OnboardDetails>,
    /// The profiles changed and not written yet, by number.
    drafts: BTreeMap<u8, OnboardContent>,
    busy: Busy,
    error: String,
    failed: String,
    done: &'static str,
    part: Part,
    with_fn: bool,
    /// The colour chosen on the effect's scale.
    stop: usize,
    picking: bool,
    awaited: Option<Awaited>,
    /// The macros given here, by what they do: the keyboard does not keep their names.
    macros: BTreeMap<String, String>,
}

impl OnboardView {
    /// Nothing asked yet: the first look at the tab reads the profile in use.
    pub fn wants_a_read(&self) -> bool {
        self.details.is_none() && self.busy == Busy::No && self.error.is_empty()
    }

    pub fn read(&mut self, device: &str, profile: Option<u8>) -> RequestBody {
        self.busy = Busy::Reading;
        self.error.clear();
        RequestBody::Onboard {
            device: device.to_owned(),
            profile,
        }
    }

    /// Reads the profile shown again, unless the user is changing it.
    pub fn refresh(&mut self) -> Option<RequestBody> {
        let details = self.details.as_ref()?;
        let (device, profile) = (details.device.clone(), details.profile);
        (self.busy == Busy::No && !self.drafts.contains_key(&profile)).then(|| self.read(&device, Some(profile)))
    }

    /// Another profile to show; the changes of this one stay.
    pub fn show_profile(&mut self, profile: u8) -> Option<RequestBody> {
        let details = self.details.as_ref()?;
        if self.busy != Busy::No || details.profile == profile {
            return None;
        }
        let device = details.device.clone();
        (self.stop, self.picking, self.done) = (0, false, "");
        self.failed.clear();
        Some(self.read(&device, Some(profile)))
    }

    pub fn store(&mut self) -> Option<RequestBody> {
        let details = self.details.as_ref()?;
        let content = Box::new(self.drafts.get(&details.profile)?.clone());
        let (device, profile) = (details.device.clone(), details.profile);
        self.write(RequestBody::StoreOnboard {
            device,
            profile,
            content,
        })
    }

    pub fn restore(&mut self) -> Option<RequestBody> {
        let details = self.details.as_ref().filter(|details| details.restorable)?;
        let (device, profile) = (details.device.clone(), details.profile);
        self.write(RequestBody::RestoreOnboard { device, profile })
    }

    /// The keyboard uses the profile shown.
    pub fn choose(&mut self) -> Option<RequestBody> {
        let details = self.details.as_ref()?;
        let (device, profile) = (details.device.clone(), details.profile);
        self.write(RequestBody::ChooseOnboard { device, profile })
    }

    fn write(&mut self, request: RequestBody) -> Option<RequestBody> {
        if self.busy != Busy::No {
            return None;
        }
        (self.busy, self.picking, self.done) = (Busy::Writing, false, "");
        self.failed.clear();
        Some(request)
    }

    pub fn receive(&mut self, request: &RequestBody, reply: ReplyBody) {
        self.busy = Busy::No;
        let read = matches!(request, RequestBody::Onboard { .. });
        let details = match reply {
            ReplyBody::Onboard(details) => details,
            ReplyBody::Error { message } if read => {
                self.error = message;
                return;
            }
            ReplyBody::Error { message } => {
                self.failed = message;
                return;
            }
            other => {
                self.failed = format!("unexpected reply: {other:?}");
                return;
            }
        };
        self.error.clear();
        let shown = details.profile;
        match request {
            RequestBody::StoreOnboard { content, .. } => {
                self.done = "stored";
                // What the user changed meanwhile waits for the next write.
                if self.drafts.get(&shown) == Some(&**content) {
                    self.drafts.remove(&shown);
                }
            }
            RequestBody::RestoreOnboard { .. } => {
                self.done = "restored";
                self.drafts.remove(&shown);
            }
            _ => {}
        }
        if self.drafts.get(&shown) == Some(&details.content) {
            self.drafts.remove(&shown);
        }
        self.details = Some(*details);
    }

    pub fn undo(&mut self) {
        if let Some(details) = &self.details {
            self.drafts.remove(&details.profile);
        }
        (self.stop, self.picking) = (0, false);
    }

    /// The profile as the user wants it.
    fn content(&self) -> Option<&OnboardContent> {
        let details = self.details.as_ref()?;
        Some(self.drafts.get(&details.profile).unwrap_or(&details.content))
    }

    fn change(&mut self, change: impl FnOnce(&mut OnboardContent)) {
        let Some(details) = &self.details else { return };
        let mut content = self.drafts.remove(&details.profile);
        let mut wanted = content.take().unwrap_or_else(|| details.content.clone());
        change(&mut wanted);
        if wanted != details.content {
            self.drafts.insert(details.profile, wanted);
        }
        self.done = "";
    }

    fn change_light(&mut self, change: impl FnOnce(&mut OnboardLight)) {
        self.change(|content| change(content.light.get_or_insert_default()));
    }

    pub fn show_part(&mut self, part: i32) {
        self.part = match part {
            1 => Part::Keys,
            2 => Part::Competition,
            _ => Part::Lighting,
        };
        self.picking = false;
    }

    pub fn show_layer(&mut self, with_fn: bool) {
        (self.with_fn, self.picking) = (with_fn, false);
    }

    pub fn set_effect(&mut self, effect: &str) {
        let Some(&effect) = OnboardEffect::ALL.iter().find(|&&known| effect_name(known) == effect) else {
            return;
        };
        self.stop = 0;
        self.change_light(|light| {
            light.effect = effect;
            // Read from a keyboard whose effect had no colour.
            if light.stops.is_empty() {
                light.stops = OnboardLight::default().stops;
            }
        });
    }

    pub fn set_style(&mut self, style: &str) {
        self.change_light(|light| {
            light.style = match style {
                "rainbow" => OnboardStyle::Rainbow,
                "random" => OnboardStyle::Random,
                _ => OnboardStyle::Chosen,
            };
        });
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.change_light(|light| light.speed = percent(speed));
    }

    pub fn set_direction(&mut self, direction: &str) {
        self.change_light(|light| {
            light.direction = match direction {
                "left" => OnboardDirection::Left,
                "down" => OnboardDirection::Down,
                "up" => OnboardDirection::Up,
                _ => OnboardDirection::Right,
            };
        });
    }

    pub fn set_on_release(&mut self, on_release: bool) {
        self.change_light(|light| light.on_release = on_release);
    }

    pub fn select_stop(&mut self, stop: usize) {
        self.stop = stop;
    }

    /// Never past its neighbours.
    pub fn move_stop(&mut self, index: usize, at: f32) {
        self.stop = index;
        self.change_light(|light| {
            let low = index
                .checked_sub(1)
                .and_then(|before| light.stops.get(before))
                .map_or(0, |stop| stop.at);
            let high = light.stops.get(index + 1).map_or(100, |stop| stop.at);
            if let Some(stop) = light.stops.get_mut(index) {
                stop.at = percent(at).clamp(low, high);
            }
        });
    }

    pub fn add_stop(&mut self, at: f32) {
        let at = percent(at);
        let Some(stops) = self
            .content()
            .and_then(|content| content.light.as_ref())
            .map(|light| &light.stops)
        else {
            return;
        };
        if stops.len() >= MAX_COLOURS {
            return;
        }
        let (index, colour) = (stops.partition_point(|stop| stop.at <= at), sample(stops, at.into()));
        self.stop = index;
        self.change_light(|light| light.stops.insert(index, Stop { at, colour }));
    }

    pub fn remove_stop(&mut self) {
        let stop = self.stop;
        self.change_light(|light| {
            if light.stops.len() > 1 && stop < light.stops.len() {
                light.stops.remove(stop);
            }
        });
        self.stop = stop.saturating_sub(1);
    }

    /// The colour chosen, in the part shown: of the competition mode, of the effect, or of the
    /// keys chosen (every key when none is).
    pub fn set_colour(&mut self, colour: Colour, chosen: &Chosen, every: &[String]) {
        if self.part == Part::Competition {
            self.change(|content| {
                if let Some(mode) = &mut content.competition {
                    mode.colour = colour;
                }
            });
            return;
        }
        let stop = self.stop;
        self.change(|content| {
            let light = content.light.get_or_insert_default();
            if light.effect != OnboardEffect::Still {
                let stop = if light.effect.colours() > 1 { stop } else { 0 };
                if let Some(stop) = light.stops.get_mut(stop) {
                    stop.colour = colour;
                }
                return;
            }
            for key in every.iter().filter(|key| chosen.is_empty() || chosen.contains(*key)) {
                if colour == Colour::BLACK {
                    content.colours.remove(key);
                } else {
                    content.colours.insert(key.clone(), colour);
                }
            }
        });
    }

    fn can_change(&self, key: &str) -> bool {
        self.details
            .as_ref()
            .is_some_and(|details| details.can_change.contains_key(key))
    }

    fn changeable(&self, chosen: &Chosen) -> Vec<String> {
        chosen.iter().filter(|key| self.can_change(key)).cloned().collect()
    }

    /// `None`: what the key always did.
    pub fn set_action(&mut self, keys: &[String], action: Option<&OnboardAction>) {
        let with_fn = self.with_fn;
        self.picking = false;
        let keys: Vec<&String> = keys.iter().filter(|key| self.can_change(key)).collect();
        let keys: Vec<String> = keys.into_iter().cloned().collect();
        self.change(|content| {
            let layer = content.layer_mut(with_fn);
            for key in keys {
                match action {
                    // Its own key, except with Fn, where the key alone is something else.
                    Some(OnboardAction::Key { key: other }) if *other == key && !with_fn => layer.remove(&key),
                    Some(action) => layer.insert(key, action.clone()),
                    None => layer.remove(&key),
                };
            }
        });
    }

    pub fn give(&mut self, chosen: &Chosen, action: Option<&OnboardAction>) {
        self.set_action(&self.changeable(chosen), action);
    }

    /// A key typed in the window: the key of this keyboard that types the same, or, with
    /// modifiers held, the combination as a macro.
    pub fn typed(&self, usage: u8, modifiers: u8) -> OnboardAction {
        let held = modifiers & !modifier_bit(usage).unwrap_or(0);
        let own = self.details.iter().flat_map(|details| &details.can_change);
        match own.filter(|_| held == 0).find(|&(_, &typed)| typed == usage) {
            Some((key, _)) => OnboardAction::Key { key: key.clone() },
            None => OnboardAction::Macro {
                strokes: Strokes::combination(Trigger { usage, modifiers: held }),
            },
        }
    }

    pub fn pick(&mut self, on: bool, chosen: &Chosen) {
        self.picking = on && !self.changeable(chosen).is_empty();
    }

    pub fn is_picking(&self) -> bool {
        self.picking
    }

    /// The key clicked on the drawing is the one the chosen keys do.
    pub fn picked(&mut self, key: Option<String>, chosen: &Chosen) {
        self.picking = false;
        if let Some(key) = key.filter(|key| self.can_change(key)) {
            self.give(chosen, Some(&OnboardAction::Key { key }));
        }
    }

    /// A macro of the user's, by name: asked for, then given to these keys.
    pub fn ask_macro(&mut self, name: &str, chosen: &Chosen) -> Option<RequestBody> {
        let keys = self.changeable(chosen);
        if keys.is_empty() {
            return None;
        }
        self.awaited = Some(Awaited {
            name: name.to_owned(),
            keys,
            profile: self.details.as_ref()?.profile,
            with_fn: self.with_fn,
        });
        Some(RequestBody::Macro { name: name.to_owned() })
    }

    pub fn awaits_macro(&self, name: &str) -> bool {
        self.awaited.as_ref().is_some_and(|awaited| awaited.name == name)
    }

    /// `Err`: this keyboard cannot play it.
    pub fn macro_read(&mut self, one: &Macro) -> Result<(), String> {
        let Some(awaited) = self.awaited.take() else {
            return Ok(());
        };
        let strokes = Strokes::of_macro(one)?;
        strokes.check()?;
        // Another profile or layer shows since: the macro was for that one.
        let shown = self.details.as_ref().map(|details| details.profile);
        if shown == Some(awaited.profile) && self.with_fn == awaited.with_fn {
            self.macros.insert(strokes.to_string(), one.name.clone());
            self.set_action(&awaited.keys, Some(&OnboardAction::Macro { strokes }));
        }
        Ok(())
    }

    /// In competition mode, the keys chosen do nothing.
    pub fn set_off(&mut self, chosen: &Chosen, off: bool) {
        let keys = self.changeable(chosen);
        self.change_competition(|mode| {
            for key in keys {
                if off {
                    mode.off.insert(key);
                } else {
                    mode.off.remove(&key);
                }
            }
        });
    }

    pub fn set_random(&mut self, random: bool) {
        self.change_competition(|mode| mode.random = random);
    }

    pub fn set_brightness(&mut self, brightness: f32) {
        self.change_competition(|mode| {
            mode.brightness = mode.brightness.map(|_| percent(brightness).max(1));
        });
    }

    fn change_competition(&mut self, change: impl FnOnce(&mut rigsapp_core::onboard_profile::Competition)) {
        self.change(|content| {
            if let Some(mode) = &mut content.competition {
                change(mode);
            }
        });
    }

    /// `profiles`: how many the keyboard has.
    pub fn card(&self, profiles: u8, chosen: &Chosen, names: &Names) -> OnboardCard {
        let mut card = OnboardCard {
            profiles: profiles.into(),
            error: self.error.as_str().into(),
            busy: match self.busy {
                Busy::No => "",
                Busy::Reading => "reading",
                Busy::Writing => "writing",
            }
            .into(),
            ..OnboardCard::default()
        };
        let (Some(details), Some(content)) = (&self.details, self.content()) else {
            return card;
        };
        card.read = true;
        card.profile = details.profile.into();
        card.active = details.active.into();
        card.failed = self.failed.as_str().into();
        card.vendor_app = details.vendor_app.as_deref().unwrap_or_default().into();
        card.changed = self.drafts.contains_key(&details.profile);
        card.done = self.done.into();
        card.restorable = details.restorable;
        card.part = self.part as i32;
        if let Some(light) = &content.light {
            let styles = light.effect.styles();
            card.effect = effect_name(light.effect).into();
            card.style = match light.style() {
                OnboardStyle::Chosen => "chosen",
                OnboardStyle::Rainbow => "rainbow",
                OnboardStyle::Random => "random",
            }
            .into();
            card.can_rainbow = styles.contains(&OnboardStyle::Rainbow);
            card.can_random = styles.contains(&OnboardStyle::Random);
            card.has_speed = light.effect.has_speed();
            card.has_direction = light.effect.has_direction();
            card.reacts = light.effect.reacts();
            card.speed = light.speed.into();
            card.direction = match light.direction {
                OnboardDirection::Right => "right",
                OnboardDirection::Left => "left",
                OnboardDirection::Down => "down",
                OnboardDirection::Up => "up",
            }
            .into();
            card.on_release = light.on_release;
            card.has_colour = light.style() == OnboardStyle::Chosen;
            card.scale = light.effect.colours() > 1 && card.has_colour;
            card.can_add = light.stops.len() < MAX_COLOURS;
            card.stop = i32::try_from(self.stop).unwrap_or(0);
            let of_keys = || match chosen.first() {
                Some(key) => content.colours.get(key).copied(),
                None => content.colours.values().next().copied(),
            };
            let colour = match light.effect {
                OnboardEffect::Still => of_keys(),
                _ => light
                    .stops
                    .get(if card.scale { self.stop } else { 0 })
                    .map(|stop| stop.colour),
            };
            card.colour = shown(colour.unwrap_or_default());
        }

        let layer = content.layer(self.with_fn);
        let keys = self.changeable(chosen);
        card.with_fn = self.with_fn;
        card.actionable = i32::try_from(keys.len()).unwrap_or(i32::MAX);
        card.picking = self.picking;
        if let [only] = keys.as_slice() {
            card.key_name = names.key(only).into();
        }
        let mut actions = keys.iter().map(|key| layer.get(key));
        if let Some(first) = actions.next() {
            card.action = if actions.all(|other| other == first) {
                self.action_row(first, names)
            } else {
                action("several", 0, 0, "", "")
            };
        }

        if let Some(mode) = &content.competition {
            card.competition = true;
            card.chosen_off = !keys.is_empty() && keys.iter().all(|key| mode.off.contains(key));
            let off: Vec<String> = mode.off.iter().map(|key| names.key(key)).collect();
            card.off = off.join(", ").into();
            card.random = mode.random;
            card.competition_colour = shown(mode.colour);
            card.brightness = mode.brightness.map_or(-1, i32::from);
        }
        card
    }

    /// The colours of the effect, on its scale.
    pub fn stops(&self) -> Vec<LightStop> {
        self.stops_shown()
            .iter()
            .map(|stop| LightStop {
                at: stop.at.into(),
                colour: shown(stop.colour),
            })
            .collect()
    }

    pub fn strip(&self) -> OnboardStrip {
        let stops = self.stops_shown();
        let of = |index: usize| match stops.get(index).or(stops.last()) {
            Some(stop) if index < stops.len() => (shown(stop.colour), f32::from(stop.at)),
            Some(stop) => (shown(stop.colour), 100.0),
            None => (Color::default(), 100.0),
        };
        let [a, b, c, d, e, f, g, h, i, j] = std::array::from_fn(of);
        OnboardStrip {
            c0: a.0,
            p0: a.1,
            c1: b.0,
            p1: b.1,
            c2: c.0,
            p2: c.1,
            c3: d.0,
            p3: d.1,
            c4: e.0,
            p4: e.1,
            c5: f.0,
            p5: f.1,
            c6: g.0,
            p6: g.1,
            c7: h.0,
            p7: h.1,
            c8: i.0,
            p8: i.1,
            c9: j.0,
            p9: j.1,
        }
    }

    fn stops_shown(&self) -> &[Stop] {
        let light = self.content().and_then(|content| content.light.as_ref());
        light.map_or(&[], |light| &light.stops)
    }

    /// The keys that do something else on the layer shown.
    pub fn rows(&self, names: &Names) -> Vec<KeyShortcut> {
        let layer = self.content().map(|content| content.layer(self.with_fn));
        layer
            .into_iter()
            .flatten()
            .map(|(key, action)| KeyShortcut {
                key: key.as_str().into(),
                name: names.key(key).into(),
                action: self.action_row(Some(action), names),
            })
            .collect()
    }

    fn action_row(&self, of: Option<&OnboardAction>, names: &Names) -> MouseAction {
        match of {
            None => action("own", 0, 0, "", ""),
            Some(OnboardAction::Unknown) => action("unknown", 0, 0, "", ""),
            Some(OnboardAction::Key { key }) => action("key", 0, 0, key, &names.key(key)),
            Some(OnboardAction::Macro { strokes }) => {
                if let Some(name) = names.library.action_of_strokes(strokes) {
                    return action("pc", 0, 0, name, name);
                }
                if let Some(name) = self.macros.get(&strokes.to_string()) {
                    return action("macro", 0, 0, name, name);
                }
                match written(strokes, names) {
                    Some(text) => action("key", 0, 0, "", &text),
                    None => action("macro", 0, 0, "", ""),
                }
            }
        }
    }

    /// The keys as the part shown marks them.
    pub fn mark_keys(&self, caps: &mut [KeyCap], width: f32, names: &Names) {
        let Some(content) = self.content() else { return };
        let light = content.light.as_ref();
        for (index, cap) in caps.iter_mut().enumerate() {
            let key = cap.key.as_str();
            let (mut colour, mut note) = (Colour::BLACK, SharedString::default());
            match self.part {
                Part::Lighting => {
                    let place = (cap.x + cap.w / 2.0) / width.max(1.0) * 100.0;
                    colour = match light {
                        Some(light) if light.effect == OnboardEffect::Still => {
                            content.colours.get(key).copied().unwrap_or_default()
                        }
                        Some(light) => still_picture(light, index, place),
                        None => Colour::BLACK,
                    };
                }
                Part::Keys => {
                    if let Some(action) = content.layer(self.with_fn).get(key) {
                        colour = Colour([0x73, 0x53, 0xF0]);
                        let row = self.action_row(Some(action), names);
                        let short = !row.text.is_empty() && row.text.chars().count() <= 7;
                        note = if short { row.text } else { "•".into() };
                    }
                }
                Part::Competition => {
                    if let Some(mode) = &content.competition {
                        if mode.off.contains(key) {
                            note = "✕".into();
                        } else if mode.random {
                            colour = rainbow(assorted(index));
                        } else {
                            colour = mode.colour;
                        }
                    }
                }
            }
            cap.colour = shown(colour);
            cap.lit = colour != Colour::BLACK;
            cap.dark_text = cap.lit && is_light(cap.colour);
            cap.note = note;
        }
    }
}

/// A macro short enough to be read: "Ctrl+C", or the keys one after the other.
fn written(strokes: &Strokes, names: &Names) -> Option<String> {
    let steps = strokes.0.iter().filter(|step| !matches!(step, Step::Wait { .. }));
    let presses: Vec<(u8, bool)> = steps
        .filter_map(|step| match *step {
            Step::Key { usage, down } => Some((usage, down)),
            _ => None,
        })
        .collect();
    let down: Vec<u8> = presses
        .iter()
        .filter(|(_, down)| *down)
        .map(|(usage, _)| *usage)
        .collect();
    if down.len() > LISTED_KEYS {
        return None;
    }
    // Every key goes down before the first comes up: pressed together.
    let together = presses.iter().take(down.len()).all(|(_, down)| *down);
    let texts: Vec<String> = down.iter().map(|&usage| names.usages.name(usage)).collect();
    Some(texts.join(if together { "+" } else { ", " }))
}

fn effect_name(effect: OnboardEffect) -> &'static str {
    match effect {
        OnboardEffect::Still => "still",
        OnboardEffect::Gradient => "gradient",
        OnboardEffect::Pulse => "pulse",
        OnboardEffect::Fade => "fade",
        OnboardEffect::Wave => "wave",
        OnboardEffect::Rain => "rain",
        OnboardEffect::Reactive => "reactive",
        OnboardEffect::Ripple => "ripple",
    }
}

fn percent(value: f32) -> u8 {
    value.round().clamp(0.0, 100.0) as u8
}

fn shown(Colour([red, green, blue]): Colour) -> Color {
    Color::from_rgb_u8(red, green, blue)
}

/// The colour at place `at` (0 to 100) of a scale.
fn sample(stops: &[Stop], at: f32) -> Colour {
    let after = stops.partition_point(|stop| f32::from(stop.at) <= at);
    match (
        after.checked_sub(1).and_then(|before| stops.get(before)),
        stops.get(after),
    ) {
        (Some(before), Some(after)) => {
            let part = (at - f32::from(before.at)) / f32::from(after.at - before.at);
            Colour(std::array::from_fn(|channel| {
                let (from, to) = (f32::from(before.colour.0[channel]), f32::from(after.colour.0[channel]));
                (from + (to - from) * part).round() as u8
            }))
        }
        (Some(only), None) | (None, Some(only)) => only.colour,
        (None, None) => Colour::BLACK,
    }
}

fn rainbow(place: f32) -> Colour {
    let colour = Color::from_hsva(place.rem_euclid(100.0) * 3.6, 1.0, 1.0, 1.0);
    Colour([colour.red(), colour.green(), colour.blue()])
}

/// A place on the scale that looks picked at random, always the same for a key.
fn assorted(index: usize) -> f32 {
    (index * 37 % 100) as f32
}

/// What an effect looks like at one moment, `place` being where the key is from left (0) to
/// right (100): an idea of it, not what the keyboard shows.
fn still_picture(light: &OnboardLight, index: usize, place: f32) -> Colour {
    let colour = match light.style() {
        OnboardStyle::Rainbow => rainbow(place),
        OnboardStyle::Random => rainbow(assorted(index)),
        OnboardStyle::Chosen if light.effect == OnboardEffect::Gradient => sample(&light.stops, place),
        OnboardStyle::Chosen => light.stops.first().map_or(Colour::BLACK, |stop| stop.colour),
    };
    let lit = match light.effect {
        OnboardEffect::Rain => index.is_multiple_of(4),
        OnboardEffect::Reactive | OnboardEffect::Ripple => index % 13 == 5,
        _ => true,
    };
    // A wave of one colour comes and goes.
    let strength = if light.effect == OnboardEffect::Wave && light.style() == OnboardStyle::Chosen {
        0.2 + 0.8 * (0.5 + 0.5 * (place / 100.0 * std::f32::consts::TAU).cos())
    } else {
        1.0
    };
    if lit {
        Colour(colour.0.map(|channel| (f32::from(channel) * strength).round() as u8))
    } else {
        Colour::BLACK
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};

    use rigsapp_core::macros::Play;
    use rigsapp_core::onboard_profile::Competition;

    use super::*;
    use crate::keys::KeyNames;
    use crate::view::library::LibraryView;

    fn details(profile: u8) -> OnboardDetails {
        OnboardDetails {
            device: "ministreak".to_owned(),
            profile,
            profiles: 4,
            active: 1,
            content: OnboardContent {
                light: Some(OnboardLight::default()),
                competition: Some(Competition {
                    off: BTreeSet::from(["leftwin".to_owned()]),
                    colour: Colour([255, 0, 0]),
                    random: false,
                    brightness: Some(80),
                }),
                ..OnboardContent::default()
            },
            can_change: BTreeMap::from([
                ("a".to_owned(), 0x14),
                ("c".to_owned(), 0x06),
                ("leftwin".to_owned(), 0xE3),
            ]),
            restorable: false,
            vendor_app: None,
        }
    }

    fn opened() -> OnboardView {
        let mut view = OnboardView::default();
        assert!(view.wants_a_read());
        let request = view.read("ministreak", None);
        assert!(!view.wants_a_read(), "asked once");
        view.receive(&request, ReplyBody::Onboard(Box::new(details(1))));
        view
    }

    fn chosen(keys: &[&str]) -> Chosen {
        keys.iter().map(|key| (*key).to_owned()).collect()
    }

    fn card(view: &OnboardView, keys: &[&str]) -> OnboardCard {
        with_names(|names| view.card(4, &chosen(keys), names))
    }

    fn with_names<R>(with: impl FnOnce(&Names) -> R) -> R {
        with(&Names {
            keys: &HashMap::from([("leftwin".to_owned(), "Windows".to_owned())]),
            usages: &KeyNames::english(),
            library: &LibraryView::default(),
            french: false,
        })
    }

    #[test]
    fn changes_wait_for_their_write_in_each_profile() {
        let mut view = opened();
        assert_eq!(view.store(), None, "nothing to write");
        view.set_effect("wave");
        view.set_speed(80.4);
        view.set_direction("up");
        let shown = card(&view, &[]);
        assert_eq!(
            (shown.effect.as_str(), shown.speed, shown.direction.as_str()),
            ("wave", 80, "up")
        );
        assert!(shown.changed && shown.has_colour && !shown.scale && shown.can_random);

        // Another profile, then back: the changes are still there.
        let request = view.show_profile(2).unwrap();
        view.receive(&request, ReplyBody::Onboard(Box::new(details(2))));
        assert!(!card(&view, &[]).changed);
        let request = view.show_profile(1).unwrap();
        view.receive(&request, ReplyBody::Onboard(Box::new(details(1))));
        assert!(card(&view, &[]).changed);

        // Refused: nothing is lost.
        let request = view.store().unwrap();
        assert_eq!(view.store(), None, "one write at a time");
        view.receive(
            &request,
            ReplyBody::Error {
                message: "no".to_owned(),
            },
        );
        assert_eq!(
            (card(&view, &[]).failed.as_str(), card(&view, &[]).changed),
            ("no", true)
        );

        let request = view.store().unwrap();
        let RequestBody::StoreOnboard { content, .. } = &request else {
            panic!("a write")
        };
        let written = OnboardDetails {
            content: (**content).clone(),
            restorable: true,
            ..details(1)
        };
        view.receive(&request, ReplyBody::Onboard(Box::new(written)));
        let shown = card(&view, &[]);
        assert_eq!(
            (shown.changed, shown.done.as_str(), shown.effect.as_str()),
            (false, "stored", "wave")
        );
        assert!(view.restore().is_some());
    }

    #[test]
    fn a_change_made_while_writing_waits_for_the_next_write() {
        let mut view = opened();
        view.set_effect("rain");
        let request = view.store().unwrap();
        view.set_effect("fade");
        let RequestBody::StoreOnboard { content, .. } = &request else {
            panic!("a write")
        };
        let written = OnboardDetails {
            content: (**content).clone(),
            ..details(1)
        };
        view.receive(&request, ReplyBody::Onboard(Box::new(written)));
        let shown = card(&view, &[]);
        assert_eq!((shown.effect.as_str(), shown.changed), ("fade", true));
        view.undo();
        assert_eq!(card(&view, &[]).effect, "rain");
    }

    #[test]
    fn colours_go_to_the_keys_or_to_the_scale() {
        let mut view = opened();
        let every = ["a".to_owned(), "c".to_owned()];
        view.set_colour(Colour([1, 2, 3]), &chosen(&["a"]), &every);
        assert_eq!(card(&view, &["a"]).colour, Color::from_rgb_u8(1, 2, 3));
        view.set_colour(Colour::BLACK, &chosen(&[]), &every);
        assert!(!card(&view, &[]).changed, "all off, as it was");

        view.set_effect("gradient");
        view.add_stop(50.0);
        assert_eq!((view.stops().len(), card(&view, &[]).stop), (3, 1));
        view.move_stop(1, 130.0);
        assert_eq!(view.stops()[1].at, 100.0);
        view.set_colour(Colour([9; 3]), &chosen(&[]), &every);
        assert_eq!(view.stops()[1].colour, Color::from_rgb_u8(9, 9, 9));
        for _ in 0..12 {
            view.add_stop(20.0);
        }
        assert_eq!((view.stops().len(), card(&view, &[]).can_add), (MAX_COLOURS, false));
        for _ in 0..12 {
            view.remove_stop();
        }
        assert_eq!(view.stops().len(), 1);
        assert_eq!(sample(&[], 5.0), Colour::BLACK);
    }

    #[test]
    fn keys_do_something_else() {
        let mut view = opened();
        view.show_part(1);
        assert_eq!(view.typed(0x06, 0), OnboardAction::Key { key: "c".to_owned() });
        view.give(&chosen(&["a", "fn"]), Some(&view.typed(0x06, 1)));
        let shown = card(&view, &["a", "fn"]);
        assert_eq!(
            (shown.actionable, shown.action.text.as_str()),
            (1, "Ctrl+C"),
            "Fn stays Fn"
        );
        view.pick(true, &chosen(&["a"]));
        assert!(view.is_picking());
        view.picked(Some("leftwin".to_owned()), &chosen(&["a"]));
        assert_eq!(card(&view, &["a"]).action.text, "Windows");
        assert_eq!(card(&view, &["a", "c"]).action.kind, "several");
        view.picked(Some("a".to_owned()), &chosen(&["a"]));
        assert!(!card(&view, &["a"]).changed, "its own key again");
        view.pick(true, &chosen(&["fn"]));
        assert!(!view.is_picking());

        view.show_layer(true);
        let mut one = Macro {
            name: "Hop".to_owned(),
            play: Play::Once,
            steps: vec![Step::Key { usage: 4, down: true }, Step::Key { usage: 4, down: false }],
            release: Vec::new(),
        };
        assert!(view.ask_macro("Hop", &chosen(&["a"])).is_some());
        assert!(view.awaits_macro("Hop"));
        view.macro_read(&one).unwrap();
        assert!(!view.awaits_macro("Hop"));
        let rows = with_names(|names| view.rows(names));
        assert_eq!((rows.len(), rows[0].action.name.as_str()), (1, "Hop"));
        one.play = Play::WhileHeld;
        view.ask_macro("Hop", &chosen(&["a"]));
        assert!(view.macro_read(&one).is_err());
    }

    #[test]
    fn the_competition_mode_turns_keys_off() {
        let mut view = opened();
        view.show_part(2);
        assert_eq!(card(&view, &[]).off, "Windows");
        view.set_off(&chosen(&["c"]), true);
        assert!(card(&view, &["c"]).chosen_off && !card(&view, &["a", "c"]).chosen_off);
        view.set_colour(Colour([0, 0, 9]), &chosen(&[]), &[]);
        view.set_brightness(0.0);
        view.set_random(true);
        let shown = card(&view, &[]);
        assert_eq!(
            (shown.competition_colour, shown.brightness),
            (Color::from_rgb_u8(0, 0, 9), 1)
        );
        assert!(shown.random);
        view.set_off(&chosen(&["c"]), false);
        view.undo();
        assert!(!card(&view, &[]).changed);
    }
}
