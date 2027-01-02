//! The connected lamps of the room: linking them, and the light of each, or the one of all the
//! devices, which the service gives them (`rigsapp-service/src/lamps.rs`).
//!
//! A change shows at once; it goes to the service a few times a second at most, and never before
//! the answer to the one before: a bridge takes about ten orders a second. The page undoes its
//! changes by itself. What the lamps do elsewhere (their maker's app, a switch on the wall) is
//! read again every few seconds, only while the page can be seen.
//! The methods are the controller's (see `keyboard_page.rs`).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use rigsapp_core::lamps::{Brand, Glow, Lamp, LampLight, Problem, Shape, full, white};
use rigsapp_core::language::pick;
use rigsapp_core::light_show::Colour;
use rigsapp_core::light_sync::{Pattern, Sync};
use rigsapp_ipc::{LampsDetails, LampsState, ReplyBody, RequestBody};
use slint::{Color, ComponentHandle, SharedString, Timer, TimerMode};

use crate::hardware_page::update_list;
use crate::light_stage::Shown;
use crate::lights_page::{PACE, period_of, speed_of};
use crate::lit_scene::LitScene;
use crate::rig::{self, Piece, Portrait};
use crate::{
    AppWindow, Controller, LightLook, LightSync, LitPlace, Paint, Room, RoomLamp, RoomLink, case_page, drawings,
    lights_page,
};

pub const PAGE: i32 = 15;

/// Between two readings, and while something is looked for or its button waited for.
const READ: Duration = Duration::from_secs(3);
const WAIT: Duration = Duration::from_secs(1);

/// The tiles: a white, a colour, then those of the patterns that move, and an effect of the lamp.
const WHITE: i32 = 0;
const COLOUR: i32 = 1;
const OWN: i32 = 5;
const MOVING: [Pattern; 3] = [Pattern::Breathing, Pattern::Cycle, Pattern::Wave];

/// The whites offered for lamps that make them out of colours.
const WHITES: (u16, u16) = (2200, 6500);
/// The least a lit lamp shows on a screen: at 1 % it still lights a room.
const LEAST: f32 = 0.35;

/// Following the light of all the devices, but for those left out.
type Following = (bool, BTreeSet<String>);

struct Opened {
    following: Following,
    sync_on: bool,
    lights: BTreeMap<String, LampLight>,
}

/// Where the next light starts from: the last one looked at.
struct Start {
    kelvin: u16,
    colour: Colour,
    period_ms: u16,
    brightness: u8,
}

pub struct RoomView {
    state: LampsState,
    /// The light of all the devices.
    sync: Sync,
    details: Option<LampsDetails>,
    /// What the user chose, until the service has done it.
    ahead: BTreeMap<String, LampLight>,
    /// Of `ahead`, what is not sent yet.
    unsent: BTreeSet<String>,
    /// The service has not answered the last lights sent.
    waits: bool,
    follow_ahead: Option<Following>,
    follows_sent: u32,
    opened: Option<Opened>,
    /// The lamps changed since.
    touched: BTreeSet<String>,
    /// The only lamp set; `None`: all of them.
    only: Option<String>,
    /// The only room shown.
    room: Option<String>,
    start: Start,
    /// The last colour picked, dark as the user made it.
    picked: Colour,
    error: String,

    /// The page shows how to link lamps.
    adding: bool,
    searched: bool,
    /// The first bridge the search finds is linked without another click.
    link_first: bool,
    /// The lamp whose button is waited for, and the one whose button was not pressed.
    linking: Option<String>,
    missed: Option<String>,
    /// The one being linked already was: it only gains smoother effects.
    again: Option<String>,

    pace: Timer,
    reading: Timer,
    scene: LitScene,
}

impl Default for RoomView {
    fn default() -> Self {
        Self {
            state: LampsState::default(),
            sync: Sync::default(),
            details: None,
            ahead: BTreeMap::new(),
            unsent: BTreeSet::new(),
            waits: false,
            follow_ahead: None,
            follows_sent: 0,
            opened: None,
            touched: BTreeSet::new(),
            only: None,
            room: None,
            start: Start {
                kelvin: 2700,
                colour: Colour([115, 83, 240]),
                period_ms: 4000,
                brightness: 80,
            },
            picked: Colour([115, 83, 240]),
            error: String::new(),
            adding: false,
            searched: false,
            link_first: false,
            linking: None,
            missed: None,
            again: None,
            pace: Timer::default(),
            reading: Timer::default(),
            scene: LitScene::default(),
        }
    }
}

impl RoomView {
    fn lamps(&self) -> &[Lamp] {
        self.details.as_ref().map_or(&[], |details| &details.lamps)
    }

    /// Those of the room chosen.
    fn staged(&self) -> impl Iterator<Item = &Lamp> {
        (self.lamps().iter()).filter(|lamp| self.room.is_none() || lamp.room == self.room)
    }

    fn following(&self) -> Following {
        self.follow_ahead.clone().unwrap_or_else(|| {
            self.details.as_ref().map_or_else(Default::default, |details| {
                let left_out = details.left_out.iter().cloned().collect();
                (details.follow && self.sync.on, left_out)
            })
        })
    }

    fn follows(&self, lamp: &Lamp) -> bool {
        let (on, left_out) = self.following();
        on && !self.ahead.contains_key(&lamp.id) && !left_out.contains(&lamp.id)
    }

    fn light(&self, lamp: &Lamp) -> LampLight {
        if let Some(light) = self.ahead.get(&lamp.id) {
            return light.clone();
        }
        if self.follows(lamp) {
            return LampLight {
                on: lamp.light.on || self.follow_ahead.is_some(),
                ..lamp.nearest(&LampLight::of_look(&self.sync.look))
            };
        }
        lamp.light.clone()
    }

    fn is_on(&self, lamp: &Lamp) -> bool {
        lamp.reachable && self.light(lamp).on
    }

    /// The lamps set below the scene.
    fn set(&self) -> Vec<&Lamp> {
        let following = self.following().0;
        self.staged()
            .filter(|lamp| match &self.only {
                Some(only) => *only == lamp.id,
                None => !following,
            })
            .filter(|lamp| lamp.reachable && !self.follows(lamp))
            .collect()
    }

    /// The same, but for those that are off among others that are on: they stay so.
    fn changed(&self) -> Vec<&Lamp> {
        let set = self.set();
        let some_on = set.iter().any(|lamp| self.is_on(lamp));
        set.into_iter().filter(|lamp| !some_on || self.is_on(lamp)).collect()
    }

    fn give(&mut self, lights: BTreeMap<String, LampLight>) {
        for (id, light) in lights {
            self.touched.insert(id.clone());
            self.unsent.insert(id.clone());
            self.ahead.insert(id, light);
        }
    }

    fn change(&mut self, change: impl Fn(&Self, &mut LampLight, &Lamp)) {
        let next = |lamp: &&Lamp| {
            let mut light = self.light(lamp);
            light.on = true;
            change(self, &mut light, lamp);
            (lamp.id.clone(), lamp.nearest(&light))
        };
        let lights = self.changed().iter().map(next).collect();
        self.give(lights);
    }

    fn turn(&mut self, turned: impl Fn(&Lamp) -> bool, on: bool) {
        let lights = self
            .staged()
            .filter(|lamp| lamp.reachable && turned(lamp) && self.is_on(lamp) != on)
            .map(|lamp| (lamp.id.clone(), LampLight { on, ..self.light(lamp) }))
            .collect();
        self.give(lights);
    }

    /// One lamp alone, whatever is chosen: it lights up at this brightness.
    fn dim(&mut self, id: &str, brightness: u8) {
        let light = self.staged().find(|lamp| lamp.id == id && lamp.reachable).map(|lamp| {
            let light = LampLight {
                on: true,
                brightness,
                ..self.light(lamp)
            };
            (lamp.id.clone(), lamp.nearest(&light))
        });
        self.give(light.into_iter().collect());
    }

    fn choose(&mut self, id: &str) -> Option<Following> {
        let (on, mut left_out) = self.following();
        let again = self.only.as_deref() == Some(id);
        self.only = (!again).then(|| id.to_owned());
        if !on {
            return None;
        }
        if again {
            left_out.remove(id);
        } else if !left_out.insert(id.to_owned()) {
            // It was left out already: its light is only looked at.
            return None;
        }
        Some((on, left_out))
    }

    /// What is to be sent now, once.
    fn take_unsent(&mut self) -> Option<BTreeMap<String, LampLight>> {
        if self.waits || self.unsent.is_empty() {
            return None;
        }
        self.waits = true;
        let unsent = std::mem::take(&mut self.unsent);
        let light = |id: String| self.ahead.get(&id).cloned().map(|light| (id, light));
        Some(unsent.into_iter().filter_map(light).collect())
    }

    fn replied(&mut self, request: &RequestBody, reply: ReplyBody) {
        let failed = match reply {
            ReplyBody::Lamps(details) => {
                self.details = Some(*details);
                None
            }
            ReplyBody::Error { message } => Some(message),
            other => Some(format!("unexpected reply: {other:?}")),
        };
        match request {
            RequestBody::SetLamps { .. } => {
                self.waits = false;
                if failed.is_some() {
                    self.unsent.clear();
                }
                let unsent = &self.unsent;
                self.ahead.retain(|id, _| unsent.contains(id));
            }
            RequestBody::FollowLamps { .. } => {
                self.follows_sent = self.follows_sent.saturating_sub(1);
                if self.follows_sent == 0 {
                    self.follow_ahead = None;
                }
            }
            _ => {}
        }
        // A reading that fails is told by the lamps' own problems.
        match failed {
            Some(message) if *request != RequestBody::Lamps => self.error = message,
            Some(_) => {}
            None if *request != RequestBody::Lamps => self.error.clear(),
            None => {}
        }
        self.settle();
    }

    /// Follows what the service says of the lamps.
    fn settle(&mut self) {
        let Some(details) = &self.details else {
            return;
        };
        let gone = |id: &String| details.lamps.iter().all(|lamp| lamp.id != *id);
        if self.only.as_ref().is_some_and(gone) {
            self.only = None;
        }
        let empty = |room: &String| details.lamps.iter().all(|lamp| lamp.room.as_ref() != Some(room));
        if self.room.as_ref().is_some_and(empty) {
            self.room = None;
        }
        if self.opened.is_none() {
            let (on, left_out) = self.following();
            self.opened = Some(Opened {
                following: (on, left_out),
                sync_on: self.sync.on,
                lights: self
                    .lamps()
                    .iter()
                    .map(|lamp| (lamp.id.clone(), lamp.light.clone()))
                    .collect(),
            });
        }
        self.settle_links();
    }

    fn settle_links(&mut self) {
        let Some(details) = &self.details else {
            return;
        };
        let now = details.linking.as_ref().map(|linking| linking.id.clone());
        if let Some(before) = std::mem::replace(&mut self.linking, now.clone())
            && now.is_none()
        {
            let button = |found: &&rigsapp_core::lamps::Found| found.id == before && found.brand.has_button();
            self.missed = details.found.iter().find(button).map(|found| found.id.clone());
            if self.again.as_ref() == Some(&before) {
                self.missed = Some(before);
            } else if self.missed.is_none()
                && details.found.is_empty()
                && !details.searching
                && !details.linked.is_empty()
            {
                self.adding = false;
            }
        }
        let done = |id: &String| details.linked.iter().any(|link| link.id == *id && !link.smoother_again);
        if self.again.as_ref().is_some_and(done) {
            (self.again, self.missed, self.adding) = (None, None, false);
        }
        if details.linking.is_none()
            && let Some(problem) = &details.problem
            && self.missed.is_none()
        {
            self.error.clone_from(problem);
        }
    }

    /// The bridge to link now that the search found it.
    fn first_bridge(&mut self) -> Option<String> {
        let details = self.details.as_ref().filter(|_| self.link_first)?;
        if details.linking.is_some() {
            return None;
        }
        let id = details
            .found
            .iter()
            .find(|found| found.brand == Brand::Hue)
            .map(|found| found.id.clone());
        if id.is_some() || !details.searching {
            self.link_first = false;
        }
        id
    }

    fn can_undo(&self) -> bool {
        self.opened.as_ref().is_some_and(|opened| {
            opened.following != self.following()
                || self.lamps().iter().any(|lamp| {
                    self.touched.contains(&lamp.id)
                        && (opened.lights.get(&lamp.id)).is_some_and(|light| *light != self.light(lamp))
                })
        })
    }

    /// The lights the page opened with, for the lamps it changed that did not follow.
    fn lights_before(&self) -> BTreeMap<String, LampLight> {
        let Some(opened) = &self.opened else {
            return BTreeMap::new();
        };
        let (followed, left_out) = &opened.following;
        (self.lamps().iter())
            .filter(|lamp| self.touched.contains(&lamp.id) && (!followed || left_out.contains(&lamp.id)))
            .filter_map(|lamp| Some((lamp.id.clone(), opened.lights.get(&lamp.id)?.clone())))
            .collect()
    }

    /// The whites of the lamps set.
    fn whites(&self) -> Option<(u16, u16)> {
        let of = |lamp: &&Lamp| lamp.kelvins.or(lamp.colours.then_some(WHITES));
        (self.set().iter().filter_map(of)).reduce(|one, other| (one.0.min(other.0), one.1.max(other.1)))
    }

    /// The effects that all those that have some know.
    fn effects(&self) -> Vec<String> {
        let mut lists = self
            .set()
            .into_iter()
            .map(|lamp| &lamp.effects)
            .filter(|list| !list.is_empty());
        let Some(first) = lists.next() else {
            return Vec::new();
        };
        let others: Vec<_> = lists.collect();
        (first.iter())
            .filter(|effect| others.iter().all(|list| list.contains(effect)))
            .cloned()
            .collect()
    }

    /// The tile chosen for the lamps set. The first of them is where the next light starts from.
    fn look_at(&mut self) -> i32 {
        let lights: Vec<LampLight> = self.changed().into_iter().map(|lamp| self.light(lamp)).collect();
        let Some(first) = lights.first() else {
            return -1;
        };
        self.start.brightness = first.brightness;
        match &first.glow {
            Glow::White { kelvin } => self.start.kelvin = *kelvin,
            Glow::Colour(colour) => self.start.colour = *colour,
            Glow::Moves {
                pattern,
                colour,
                period_ms,
            } => {
                self.start.period_ms = *period_ms;
                if pattern.has_colour() {
                    self.start.colour = *colour;
                }
            }
            Glow::Painted { period_ms, .. } => self.start.period_ms = *period_ms,
            Glow::Own(_) => {}
        }
        let tile = |light: &LampLight| match &light.glow {
            Glow::White { .. } => WHITE,
            Glow::Colour(_) => COLOUR,
            Glow::Moves { pattern, .. } => MOVING
                .iter()
                .position(|one| one == pattern)
                .map_or(COLOUR, |at| COLOUR + 1 + at as i32),
            // Only while they follow the devices.
            Glow::Painted { .. } => -1,
            Glow::Own(_) => OWN,
        };
        let one = tile(first);
        if first.on && lights.iter().all(|light| tile(light) == one) {
            one
        } else {
            -1
        }
    }

    fn look(&self) -> LightLook {
        let (colour, share) = full(self.picked);
        // The bar of the colours stays where the user left it.
        let same = colour == self.start.colour && percent(share * 100.0) == self.start.brightness;
        let Colour([red, green, blue]) = if same { self.picked } else { self.start.colour };
        LightLook {
            pattern: -1,
            colour: Color::from_rgb_u8(red, green, blue),
            speed: speed_of(self.start.period_ms),
            brightness: self.start.brightness.into(),
        }
    }

    /// Every room, if there are several.
    fn rooms(&self) -> Vec<String> {
        let rooms: BTreeSet<&String> = self.lamps().iter().filter_map(|lamp| lamp.room.as_ref()).collect();
        if rooms.len() < 2 {
            return Vec::new();
        }
        rooms.into_iter().cloned().collect()
    }

    /// The scenes of the room chosen: which one is on, their names, their ids.
    fn scenes(&self) -> (Option<usize>, Vec<(String, String)>) {
        let several = self.room.is_none() && !self.rooms().is_empty();
        let scenes = self.details.as_ref().map_or(&[][..], |details| &details.scenes);
        let here: Vec<_> = (scenes.iter())
            .filter(|scene| self.room.is_none() || scene.room == self.room)
            .collect();
        let name = |scene: &rigsapp_core::lamps::Scene| match &scene.room {
            Some(room) if several => format!("{room}, {}", scene.name),
            _ => scene.name.clone(),
        };
        let on = here.iter().position(|scene| scene.on).filter(|_| self.ahead.is_empty());
        (on, here.iter().map(|scene| (name(scene), scene.id.clone())).collect())
    }

    fn rows(&self) -> Vec<RoomLamp> {
        let following = self.following().0;
        let places = self.scene.places().iter().cloned().map(Some);
        (self.staged().zip(places.chain(std::iter::repeat(None))))
            .map(|(lamp, place)| {
                let follows = self.follows(lamp);
                RoomLamp {
                    id: lamp.id.as_str().into(),
                    name: lamp.name.as_str().into(),
                    detail: match &lamp.room {
                        Some(room) if follows && self.is_on(lamp) => room.as_str().into(),
                        _ => said(lamp.reachable, &self.light(lamp)).into(),
                    },
                    on: self.is_on(lamp),
                    reachable: lamp.reachable,
                    chosen: if following {
                        follows
                    } else {
                        self.only.as_ref().is_none_or(|only| *only == lamp.id)
                    },
                    brightness: self.light(lamp).brightness.into(),
                    place: place.unwrap_or_else(LitPlace::default),
                }
            })
            .collect()
    }

    fn shown(&self) -> Vec<Shown> {
        let waves = |lamp: &&Lamp| {
            matches!(
                self.light(lamp).glow,
                Glow::Moves {
                    pattern: Pattern::Wave,
                    ..
                } | Glow::Painted { .. }
            ) && self.is_on(lamp)
        };
        // In the order the lamps themselves take (`rigsapp-devices/src/lamps`).
        let mut rainbow: Vec<&Lamp> = self.lamps().iter().filter(waves).collect();
        rainbow.sort_by_key(|lamp| (lamp.room.is_none(), &lamp.room, &lamp.name, &lamp.id));
        let share = 1.0 / rainbow.len().max(1) as f32;
        (self.staged())
            .map(|lamp| {
                let light = self.light(lamp);
                let (pattern, colour, period_ms) = match light.glow {
                    Glow::White { kelvin } => (Pattern::Fixed, white(kelvin), self.start.period_ms),
                    Glow::Colour(colour) => (Pattern::Fixed, colour, self.start.period_ms),
                    Glow::Moves {
                        pattern,
                        colour,
                        period_ms,
                    } => (pattern, colour, period_ms),
                    // Slower than on a desk, as the lamps play it.
                    Glow::Painted { scene, period_ms } => (Pattern::Fixed, scene.main(), period_ms.saturating_mul(3)),
                    Glow::Own(_) => (Pattern::Fixed, white(2700), self.start.period_ms),
                };
                let at = rainbow.iter().position(|other| other.id == lamp.id).unwrap_or(0) as f32 * share;
                Shown {
                    lit: self.is_on(lamp),
                    pattern,
                    colour,
                    period_ms,
                    brightness: LEAST + (1.0 - LEAST) * f32::from(light.brightness) / 100.0,
                    span: if lamp.points > 1 {
                        (at, share)
                    } else {
                        (at + share / 2.0, 0.0)
                    },
                    scene: match light.glow {
                        Glow::Painted { scene, .. } => Some(scene),
                        _ => None,
                    },
                    typed: false,
                    still: false,
                    alone: false,
                }
            })
            .collect()
    }

    /// As one light, among the devices: that of the first one that is on.
    pub fn seen_together(&self) -> Option<Shown> {
        let shown = self.shown();
        let first = shown.iter().find(|one| one.lit).or(shown.first())?;
        Some(Shown {
            span: (0.25, 0.2),
            ..*first
        })
    }

    fn links(&self) -> Vec<RoomLink> {
        let linked = self.details.as_ref().map_or(&[][..], |details| &details.linked);
        (linked.iter())
            .map(|link| RoomLink {
                id: link.id.as_str().into(),
                name: link.name.as_str().into(),
                brand: brand(link.brand).into(),
                problem: match link.problem {
                    None => "",
                    Some(Problem::Silent) => "silent",
                    Some(Problem::Refused) => "refused",
                    Some(Problem::Stranger) => "stranger",
                }
                .into(),
                smoother_again: link.smoother_again && link.problem.is_none(),
            })
            .collect()
    }

    fn found(&self) -> Vec<RoomLink> {
        let found = self.details.as_ref().map_or(&[][..], |details| &details.found);
        (found.iter())
            .map(|found| RoomLink {
                id: found.id.as_str().into(),
                name: found.name.as_str().into(),
                brand: brand(found.brand).into(),
                problem: SharedString::default(),
                smoother_again: false,
            })
            .collect()
    }
}

fn brand(brand: Brand) -> &'static str {
    match brand {
        Brand::Hue => "hue",
        Brand::Nanoleaf => "nanoleaf",
        Brand::Govee => "govee",
        Brand::Elgato => "elgato",
    }
}

fn percent(value: f32) -> u8 {
    value.round().clamp(1.0, 100.0) as u8
}

/// What a lamp shows, under its name.
fn said(reachable: bool, light: &LampLight) -> String {
    if !reachable {
        return pick("Doesn’t answer", "Ne répond pas").to_owned();
    }
    if !light.on {
        return pick("Off", "Éteint").to_owned();
    }
    let brightness = format!("{}{}", light.brightness, pick("%", "\u{202f}%"));
    match &light.glow {
        Glow::White { kelvin } => {
            let white = match kelvin {
                ..=2800 => pick("Warm white", "Blanc chaud"),
                ..=3800 => pick("Soft white", "Blanc doux"),
                ..=5200 => pick("Neutral white", "Blanc neutre"),
                _ => pick("Cool white", "Blanc froid"),
            };
            format!("{white}, {brightness}")
        }
        Glow::Own(effect) => effect_name(effect).to_owned(),
        _ => brightness,
    }
}

/// The effects of Hue lamps have names in English only; those of Nanoleaf are the user's.
fn effect_name(effect: &str) -> &str {
    match effect {
        "candle" => pick("Candle", "Bougie"),
        "fire" => pick("Fireplace", "Feu de cheminée"),
        "prism" => pick("Prism", "Prisme"),
        "sparkle" => pick("Sparkle", "Étincelles"),
        "opal" => pick("Opal", "Opale"),
        "glisten" => pick("Glisten", "Reflets"),
        "underwater" => pick("Underwater", "Sous l’eau"),
        "cosmos" => pick("Cosmos", "Cosmos"),
        "sunbeam" => pick("Sunbeam", "Rayon de soleil"),
        "enchant" => pick("Enchant", "Enchantement"),
        other => other,
    }
}

/// The picture of an effect of a lamp, among those of `effect_art.rs`.
fn effect_art(effect: &str) -> &'static str {
    match effect {
        "candle" | "fire" => "fire",
        "sparkle" | "glisten" => "starlight",
        "underwater" => "smoke",
        "cosmos" | "enchant" | "opal" => "fade",
        "prism" => "wave",
        _ => "gradient",
    }
}

fn portrait(shape: Shape) -> Portrait {
    match shape {
        Shape::Bulb | Shape::Ceiling | Shape::Spot => Portrait::Hangs,
        Shape::Table | Shape::Floor => Portrait::Stands,
        Shape::Strip => Portrait::Strip,
        Shape::Bar => Portrait::Model("any-lamp-bar"),
        Shape::Panels => Portrait::Model("any-lamp-panels"),
    }
}

/// From the warmest (0) to the coolest (100): each step as visible as the others.
fn tint_of(kelvin: u16, (warm, cool): (u16, u16)) -> f32 {
    let mired = |kelvin: u16| 1e6 / f32::from(kelvin.max(1));
    let room = mired(warm) - mired(cool);
    if room <= 0.0 {
        return 50.0;
    }
    ((mired(warm) - mired(kelvin)) / room * 100.0).clamp(0.0, 100.0)
}

fn kelvin_of(tint: f32, (warm, cool): (u16, u16)) -> u16 {
    let mired = |kelvin: u16| 1e6 / f32::from(kelvin.max(1));
    let at = mired(warm) + (mired(cool) - mired(warm)) * tint.clamp(0.0, 100.0) / 100.0;
    (1e6 / at).round() as u16
}

impl Controller {
    /// `page` is the one that now shows: the lights pages all tell how many lamps are on.
    pub(crate) fn show_room_page(&mut self, page: i32) {
        if page == PAGE {
            self.room.error.clear();
            (self.room.only, self.room.opened) = (None, None);
            (self.room.adding, self.room.searched, self.room.missed) = (false, false, None);
            self.room.touched.clear();
            self.show_room();
            self.studio(RequestBody::Lamps);
        } else {
            if [lights_page::PAGE, case_page::PAGE].contains(&page) && self.room.state.linked > 0 {
                self.studio(RequestBody::Lamps);
            }
            self.play_room();
        }
    }

    pub(crate) fn room_changed(&mut self, state: LampsState) {
        let news = self.room.state != state;
        self.room.state = state;
        if news && [lights_page::PAGE, case_page::PAGE, PAGE].contains(&self.levels_view.page) {
            self.studio(RequestBody::Lamps);
        }
        self.show_room();
    }

    /// The light of all the devices, as the lights page has it now.
    pub(crate) fn room_follows(&mut self, sync: &Sync) {
        if self.room.sync != *sync {
            self.room.sync = sync.clone();
            self.show_room();
        }
    }

    pub(crate) fn room_answered(&mut self, request: &RequestBody, reply: ReplyBody) {
        self.room.replied(request, reply);
        if let Some(found) = self.room.first_bridge() {
            self.link_room(found);
        }
        if !self.room.pace.running() {
            self.send_room();
        }
        self.show_room();
    }

    fn link_room(&mut self, found: String) {
        let again = |link: &RoomLink| link.smoother_again && found == link.id.as_str();
        self.room.again = self.room.links().iter().any(again).then(|| found.clone());
        self.room.missed = None;
        self.room.error.clear();
        self.studio(RequestBody::LinkLamps { found });
    }

    fn search_room(&mut self, at: Option<String>, ask_maker: bool) {
        (self.room.searched, self.room.link_first) = (true, true);
        self.room.missed = None;
        self.room.error.clear();
        self.studio(RequestBody::SearchLamps { at, ask_maker });
        self.show_room();
    }

    fn change_room(&mut self, change: impl FnOnce(&mut RoomView)) {
        change(&mut self.room);
        if !self.room.pace.running() {
            self.send_room();
        }
        self.show_room();
    }

    fn send_room(&mut self) {
        let Some(lights) = self.room.take_unsent() else {
            return;
        };
        self.studio(RequestBody::SetLamps { lights });
        self.room.pace.start(TimerMode::SingleShot, PACE, || {
            crate::with_controller(Self::send_room);
        });
    }

    fn follow_room(&mut self, (on, left_out): Following) {
        let sent = left_out.iter().cloned().collect();
        self.room.follow_ahead = Some((on, left_out));
        self.room.follows_sent += 1;
        self.studio(RequestBody::FollowLamps { on, left_out: sent });
        self.show_room();
    }

    pub(crate) fn follow_lamps(&mut self, on: bool) {
        self.room.only = None;
        // Turned on again, all of them follow.
        self.follow_room((on, BTreeSet::new()));
    }

    fn undo_room(&mut self) {
        let Some((following, sync_on)) =
            (self.room.opened.as_ref()).map(|opened| (opened.following.clone(), opened.sync_on))
        else {
            return;
        };
        let lights = self.room.lights_before();
        let now = self.room.following();
        // The service answers in turn: a lamp given a light leaves the others, then follows again.
        if !lights.is_empty() {
            self.room.ahead.clear();
            self.room.unsent.clear();
            self.room.ahead.clone_from(&lights);
            self.room.waits = true;
            self.studio(RequestBody::SetLamps { lights });
        }
        if following.0 || now != following {
            self.follow_room(following);
        }
        if !sync_on {
            self.change_lights(|sync| sync.on = false);
        }
        self.room.touched.clear();
        self.show_room();
    }

    fn show_room(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let page = window.global::<Room>();
        let view = &mut self.room;
        let linked = view
            .details
            .as_ref()
            .map_or(view.state.linked, |details| details.linked.len());
        page.set_linked(i32::try_from(linked).unwrap_or(i32::MAX));
        page.set_lit(view.lamps().iter().filter(|lamp| view.is_on(lamp)).count() as i32);
        page.set_count(view.lamps().len() as i32);
        page.set_follow(view.following().0);
        window.global::<LightSync>().set_lamps_follow(view.following().0);
        if window.get_page() != PAGE {
            self.play_room();
            if lights_page::PAGES.contains(&window.get_page()) {
                // They are on that scene too.
                self.show_lights();
            }
            return;
        }
        page.set_adding(view.adding);
        let drawn: Vec<Portrait> = view.staged().map(|lamp| portrait(lamp.shape)).collect();
        let names = view
            .staged()
            .map(|lamp| format!("{} {:?}", lamp.id, lamp.shape))
            .collect();
        let build = |paint: &Paint<'_>, scale: f32| rig::cards(paint, &drawn, scale);
        if !drawn.is_empty()
            && let Some(height) = view.scene.lay_out(&window, names, build)
        {
            page.set_scene_height(height);
        }

        let mut rooms: Vec<SharedString> = view.rooms().iter().map(|room| room.as_str().into()).collect();
        let at = (view.room.as_ref()).and_then(|room| rooms.iter().position(|name| name.as_str() == room.as_str()));
        if !rooms.is_empty() {
            rooms.insert(0, pick("Everywhere", "Partout").into());
        }
        update_list(page.get_rooms(), rooms, |list| page.set_rooms(list));
        page.set_room(at.map_or(0, |at| at as i32 + 1));
        update_list(page.get_lamps(), view.rows(), |list| page.set_lamps(list));

        page.set_tile(view.look_at());
        page.set_look(view.look());
        let set = view.set();
        let name = (set.first()).filter(|_| view.only.is_some() || view.lamps().len() == 1);
        page.set_only(name.map_or_else(SharedString::default, |lamp| lamp.name.as_str().into()));
        page.set_only_id(
            name.filter(|_| view.only.is_some())
                .map_or_else(SharedString::default, |lamp| lamp.id.as_str().into()),
        );
        page.set_settable(!set.is_empty());
        page.set_colours(set.iter().any(|lamp| lamp.colours));
        let points: usize = (set.iter().filter(|lamp| lamp.colours))
            .map(|lamp| usize::from(lamp.points))
            .sum();
        page.set_rainbow(points > 1);
        let whites = view.whites();
        page.set_tints(whites.is_some());
        page.set_tint(tint_of(view.start.kelvin, whites.unwrap_or(WHITES)));
        let effects = view.effects();
        let playing = view.changed().first().and_then(|lamp| match view.light(lamp).glow {
            Glow::Own(effect) => effects.iter().position(|one| *one == effect),
            _ => None,
        });
        let names = effects.iter().map(|effect| effect_name(effect).into()).collect();
        let art = effects.iter().map(|effect| effect_art(effect).into()).collect();
        update_list(page.get_effect_art(), art, |list| page.set_effect_art(list));
        update_list(page.get_effects(), names, |list| page.set_effects(list));
        page.set_effect(playing.map_or(-1, |at| at as i32));
        let (on, scenes) = view.scenes();
        let names = scenes.iter().map(|(name, _)| name.as_str().into()).collect();
        update_list(page.get_scenes(), names, |list| page.set_scenes(list));
        page.set_playing(on.map_or(-1, |at| at as i32));
        page.set_can_undo(view.can_undo());
        page.set_error(view.error.as_str().into());

        let details = view.details.as_ref();
        let searching = details.is_some_and(|details| details.searching);
        let linking = details.and_then(|details| details.linking.as_ref());
        let mut found = view.found();
        let missed = (view.missed.as_ref()).and_then(|id| {
            found
                .iter()
                .chain(&view.links())
                .find(|one| one.id.as_str() == id)
                .cloned()
        });
        let aside = linking.map(|linking| &linking.id).or(view.missed.as_ref());
        found.retain(|one| aside.is_none_or(|id| one.id.as_str() != id));
        page.set_searching(searching);
        page.set_searched(view.searched);
        page.set_linking(linking.map_or("", |linking| brand(linking.brand)).into());
        page.set_seconds_left(linking.map_or(0, |linking| linking.seconds_left.into()));
        page.set_missed(missed.unwrap_or_default());
        update_list(page.get_links(), view.links(), |list| page.set_links(list));
        update_list(page.get_found(), found, |list| page.set_found(list));

        let every = if searching || linking.is_some() { WAIT } else { READ };
        if view.reading.running() && view.reading.interval() != every {
            view.reading.stop();
        }
        self.play_room();
        if self.room_seen() && !self.room.reading.running() {
            self.room.reading.start(TimerMode::Repeated, every, || {
                crate::with_controller(|controller| controller.studio(RequestBody::Lamps));
            });
        }
    }

    /// The lamps, beside the devices: two that hang, and a strip, at most.
    pub(crate) fn room_piece(&self) -> Option<Piece> {
        let lamps = self.room.lamps();
        let strips = lamps.iter().filter(|lamp| lamp.shape == Shape::Strip).count();
        let hung = (lamps.len() - strips).min(2);
        (!lamps.is_empty()).then_some(Piece::Lamps(hung, strips > 0))
    }

    fn room_seen(&self) -> bool {
        let seen = &self.levels_view;
        seen.page == PAGE && seen.focused && !seen.minimized
    }

    /// Paints the lamps, and goes on while one of them moves and can be seen.
    pub(crate) fn play_room(&mut self) {
        if !self.room_seen() {
            self.room.reading.stop();
        }
        if self.levels_view.page != PAGE {
            self.room.scene.leave();
        } else if self.room.lamps().is_empty() {
            self.room.scene.stop();
        } else if !self.room_seen() {
            let (time, since) = self.room.scene.pause(self.room.start.period_ms);
            self.paint_room(time, since);
        } else if self.room.scene.start(Self::next_room) {
            self.next_room();
        }
    }

    fn next_room(&mut self) {
        let (time, since) = self.room.scene.tick();
        if !self.paint_room(time, since) {
            self.room.scene.stop();
        }
    }

    /// `false`: nothing moves any more.
    fn paint_room(&mut self, time: Duration, since: Duration) -> bool {
        let shown = self.room.shown();
        let (Some(window), Some(picture)) = (self.window.upgrade(), self.room.scene.paint(&shown, time, since)) else {
            return false;
        };
        window.global::<Room>().set_scene(picture);
        true
    }
}

/// The page asks for everything through the `Room` global.
pub fn connect(window: &AppWindow) {
    fn change(change: impl Fn(&RoomView, &mut LampLight, &Lamp)) {
        crate::with_controller(|controller| controller.change_room(|view| view.change(change)));
    }
    fn colour(picked: Colour) {
        let (colour, share) = full(picked);
        crate::with_controller(|controller| controller.room.picked = picked);
        change(|_, light, _| {
            light.glow = match light.glow {
                Glow::Moves {
                    pattern: Pattern::Breathing,
                    period_ms,
                    ..
                } => Glow::Moves {
                    pattern: Pattern::Breathing,
                    colour,
                    period_ms,
                },
                _ => Glow::Colour(colour),
            };
            // A darker colour is a dimmer lamp.
            if share < 1.0 {
                light.brightness = percent(share * 100.0);
            }
        });
    }

    let page = window.global::<Room>();
    page.set_bridge(drawings::drawn("any-hue-bridge"));
    page.set_panels(drawings::drawn("any-lamp-panels"));
    page.set_table(drawings::drawn("any-lamp-table"));
    page.on_arrange(|width| {
        // Slint may ask while the controller updates the window.
        Timer::single_shot(Duration::ZERO, move || {
            crate::with_controller(|controller| {
                controller.room.scene.width = width;
                controller.show_room();
            });
        });
    });
    page.on_choose_room(|index| {
        crate::with_controller(|controller| {
            let rooms = controller.room.rooms();
            let at = usize::try_from(index).ok().and_then(|index| index.checked_sub(1));
            controller.room.room = at.and_then(|at| rooms.get(at).cloned());
            controller.room.only = None;
            controller.show_room();
        });
    });
    page.on_choose(|lamp| {
        crate::with_controller(|controller| match controller.room.choose(&lamp) {
            Some(following) => controller.follow_room(following),
            None => controller.show_room(),
        });
    });
    page.on_choose_all(|| {
        crate::with_controller(|controller| {
            controller.room.only = None;
            controller.show_room();
        });
    });
    page.on_turn(|lamp, on| {
        crate::with_controller(|controller| {
            controller.change_room(|view| view.turn(|one| one.id == lamp.as_str(), on));
        });
    });
    page.on_dim(|lamp, brightness| {
        crate::with_controller(|controller| {
            controller.change_room(|view| view.dim(&lamp, percent(brightness)));
        });
    });
    page.on_turn_all(|on| crate::with_controller(|controller| controller.change_room(|view| view.turn(|_| true, on))));
    page.on_set_follow(|on| crate::with_controller(|controller| controller.follow_lamps(on)));
    page.on_set_tile(|tile| {
        change(|view, light, _| {
            light.glow = match tile {
                WHITE => Glow::White {
                    kelvin: view.start.kelvin,
                },
                COLOUR => Glow::Colour(view.start.colour),
                moving => {
                    let at = usize::try_from(moving - COLOUR - 1).unwrap_or(0);
                    Glow::Moves {
                        pattern: MOVING.get(at).copied().unwrap_or(Pattern::Breathing),
                        colour: view.start.colour,
                        period_ms: view.start.period_ms,
                    }
                }
            };
        });
    });
    page.on_set_tint(|tint| {
        change(|view, light, _| {
            light.glow = Glow::White {
                kelvin: kelvin_of(tint, view.whites().unwrap_or(WHITES)),
            };
        });
    });
    page.on_set_colour(|picked| colour(Colour([picked.red(), picked.green(), picked.blue()])));
    page.on_type_colour(|text| {
        if let Ok(typed) = text.trim().parse() {
            colour(typed);
        }
    });
    page.on_set_speed(|speed| {
        change(|_, light, _| {
            if let Glow::Moves { period_ms, .. } = &mut light.glow {
                *period_ms = period_of(speed);
            }
        });
    });
    page.on_set_brightness(|value| change(|_, light, _| light.brightness = percent(value)));
    page.on_set_effect(|index| {
        change(|view, light, lamp| {
            let effect = usize::try_from(index)
                .ok()
                .and_then(|at| view.effects().get(at).cloned());
            if let Some(effect) = effect.filter(|effect| lamp.effects.contains(effect)) {
                light.glow = Glow::Own(effect);
            }
        });
    });
    page.on_play_scene(|index| {
        crate::with_controller(|controller| {
            let (_, scenes) = controller.room.scenes();
            let scene = usize::try_from(index).ok().and_then(|at| scenes.into_iter().nth(at));
            if let Some((_, scene)) = scene {
                let lamps: Vec<String> = controller.room.staged().map(|lamp| lamp.id.clone()).collect();
                controller.room.touched.extend(lamps);
                controller.studio(RequestBody::PlayLampScene { scene });
            }
        });
    });
    page.on_undo(|| crate::with_controller(Controller::undo_room));

    page.on_add(|| {
        crate::with_controller(|controller| {
            (controller.room.adding, controller.room.searched) = (true, false);
            controller.show_room();
        });
    });
    page.on_done(|| {
        crate::with_controller(|controller| {
            controller.room.adding = false;
            controller.room.error.clear();
            if controller.room.linking.take().is_some() {
                controller.studio(RequestBody::StopLinkingLamps);
            }
            controller.show_room();
        });
    });
    page.on_search(|| crate::with_controller(|controller| controller.search_room(None, false)));
    page.on_ask_maker(|| crate::with_controller(|controller| controller.search_room(None, true)));
    page.on_search_at(|address| {
        let address = address.trim().to_owned();
        crate::with_controller(|controller| controller.search_room(Some(address), false));
    });
    page.on_link(|found| crate::with_controller(|controller| controller.link_room(found.into())));
    page.on_link_again(|linked| {
        crate::with_controller(|controller| {
            (controller.room.adding, controller.room.searched) = (true, false);
            controller.link_room(linked.into());
        });
    });
    page.on_stop_linking(|| {
        crate::with_controller(|controller| {
            // Not a button that nobody pressed.
            controller.room.linking = None;
            if controller.room.again.take().is_some() {
                controller.room.adding = false;
            }
            controller.studio(RequestBody::StopLinkingLamps);
        });
    });
    page.on_unlink(|linked| {
        crate::with_controller(|controller| controller.studio(RequestBody::UnlinkLamps { linked: linked.into() }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::lamps::Lamps;

    fn view() -> (RoomView, Lamps) {
        let lamps = Lamps::default();
        let mut view = RoomView::default();
        view.replied(&RequestBody::Lamps, ReplyBody::Lamps(Box::new(lamps.details())));
        (view, lamps)
    }

    #[test]
    fn a_change_is_for_the_lit_lamps_or_the_only_one() {
        let (mut view, mut lamps) = view();
        let off = view
            .lamps()
            .iter()
            .find(|lamp| lamp.reachable && !lamp.light.on)
            .unwrap()
            .id
            .clone();
        assert!(!view.can_undo());
        view.change(|_, light, _| light.brightness = 33);
        assert!(view.can_undo() && !view.ahead.contains_key(&off));
        assert!(view.ahead.values().all(|light| light.brightness == 33));

        let lights = view.take_unsent().unwrap();
        view.change(|_, light, _| light.brightness = 40);
        assert!(view.take_unsent().is_none(), "one at a time");
        let request = RequestBody::SetLamps { lights };
        let reply = lamps.answer(&request);
        view.replied(&request, reply);
        assert_eq!(view.start.brightness, 80);
        view.look_at();
        assert_eq!(view.start.brightness, 40, "the last change still shows");
        assert!(view.take_unsent().is_some());

        view.choose(&off);
        view.change(|_, light, _| light.glow = Glow::Colour(Colour([0, 255, 0])));
        assert!(view.ahead[&off].on);
        let before = view.lights_before();
        assert!(!before[&off].on);
    }

    #[test]
    fn a_lamp_left_out_can_be_set_and_follows_again() {
        let (mut view, _) = view();
        view.follow_ahead = Some((true, BTreeSet::new()));
        assert!(view.set().is_empty());
        let lamp = view
            .lamps()
            .iter()
            .find(|lamp| lamp.reachable && lamp.light.on)
            .unwrap()
            .id
            .clone();
        let left = view.choose(&lamp).unwrap();
        assert!(left.1.contains(&lamp));
        view.follow_ahead = Some(left);
        assert_eq!(view.set().len(), 1);
        let again = view.choose(&lamp).unwrap();
        assert!(again.1.is_empty() && view.only.is_none());
    }

    #[test]
    fn whites_go_from_warm_to_cool_and_back() {
        for kelvin in [2200, 2700, 4000, 6500] {
            let back = kelvin_of(tint_of(kelvin, WHITES), WHITES);
            assert!(back.abs_diff(kelvin) < 5, "{kelvin} {back}");
        }
        assert_eq!((tint_of(2200, WHITES), tint_of(6500, WHITES)), (0.0, 100.0));
    }
}
