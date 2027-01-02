//! The connected lamps of the room: Philips Hue ([`hue`]), Nanoleaf ([`nanoleaf`]), Govee
//! ([`govee`]) and Elgato ([`elgato`]), each on the home network, without an account.
//!
//! [`Lamps`] keeps the user's choices for all of them (`rigsapp_core::lamps`). A lamp is only told
//! something when the user chooses it, or while a light that moves is on it; nothing is asked of any
//! of them otherwise.
//!
//! The keys the lamps gave are secrets: they stay in `lamps.json`, and no log line names one.

mod dtls;
mod elgato;
mod find;
mod govee;
pub(crate) mod http;
mod hue;
mod hue_stream;
mod nanoleaf;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rigsapp_core::lamps::Glow;
use rigsapp_core::lamps::{Brand, Choice, Found, Lamp, LampLight, Linked, Problem, Scene, moment};
use rigsapp_core::light_show::Colour;
use rigsapp_core::light_sync::{Look, Pattern};
use rigsapp_core::storage;
use serde::{Deserialize, Serialize};

pub use find::{ask_maker, at, search};

/// One that did not answer is asked again after this, then after twice as long, and so on.
const RETRY: Duration = Duration::from_secs(10);
const RETRY_LONGEST: Duration = Duration::from_secs(300);
/// Those that light up again when told a colour are asked whether they are still on.
const CHECK: Duration = Duration::from_secs(10);
const LOOKS_AGAIN: Duration = Duration::from_millis(1500);
const LARGEST_FILE: u64 = 1024 * 1024;

/// What a link says it reaches.
#[derive(Default)]
struct Home {
    lamps: Vec<Lamp>,
    scenes: Vec<Scene>,
}

/// A bridge, or a lamp that is alone.
trait Link: Send {
    fn read(&mut self) -> Result<Home, Problem>;

    /// A light it keeps; or, for one that moves, what must be said before its first moment.
    fn set(&mut self, lamp: &str, light: &LampLight) -> Result<(), Problem>;

    /// Between two calls of [`Link::show`], with this many lamps that move.
    fn step(&self, lamps: usize) -> Duration;

    /// Has a lamp glide to these colours. Never turns it on.
    fn show(&mut self, lamp: &str, colours: &[Colour], brightness: f32, over: Duration) -> Result<(), Problem>;

    /// Whether a lamp turned off elsewhere has to be read, not to be turned on again.
    fn checked(&self) -> bool {
        false
    }

    /// Those of these lamps, all that move, that it can show together and often
    /// ([`Link::show_all`]), and how many colours each takes. The others are told one by one.
    fn stream(&mut self, _: &[String]) -> BTreeMap<String, u8> {
        BTreeMap::new()
    }

    /// Between two calls of [`Link::show_all`].
    fn stream_step(&self) -> Duration {
        Duration::MAX
    }

    fn show_all(&mut self, _: &[Moment]) {}

    /// For the log: how it goes about it, since last time.
    fn take_news(&mut self) -> Option<String> {
        None
    }

    fn play_scene(&mut self, _: &str) -> Result<(), Problem> {
        Ok(())
    }

    /// The user no longer wants Rigsapp to reach it.
    fn forget(&mut self) {}
}

/// What a lamp shows in one image of a light that moves.
struct Moment<'a> {
    lamp: &'a str,
    colours: Vec<Colour>,
    brightness: f32,
}

/// A link as it is kept. Its keys are secrets.
#[derive(Clone, Serialize, Deserialize)]
pub struct KeptLink {
    pub id: String,
    pub brand: Brand,
    pub name: String,
    host: SocketAddrV4,
    #[serde(default)]
    key: String,
    /// SHA-256 of the one it showed when it was linked.
    #[serde(default)]
    certificate: String,
    /// For what a Hue Bridge streams; `None`: linked before Rigsapp asked for one. Empty: it gave
    /// none.
    #[serde(default)]
    client_key: Option<String>,
}

impl KeptLink {
    fn open(&self) -> Box<dyn Link> {
        match self.brand {
            Brand::Hue => Box::new(hue::Bridge::new(self)),
            Brand::Nanoleaf => Box::new(nanoleaf::Panels::new(self)),
            Brand::Govee => Box::new(govee::Alone::new(self)),
            Brand::Elgato => Box::new(elgato::Light::new(self)),
        }
    }
}

/// Asks to be let in; `None`: its button is still to be pressed.
pub fn pair(found: &Found) -> Result<Option<KeptLink>, String> {
    let address: SocketAddrV4 = found.host.parse().map_err(|_| "its address is not one".to_owned())?;
    if !find::is_home(*address.ip()) {
        return Err("it is not on the home network".to_owned());
    }
    match found.brand {
        Brand::Hue => hue::pair(found, address).map_err(|failure| failure.to_string()),
        Brand::Nanoleaf => nanoleaf::pair(found, address).map_err(|failure| failure.to_string()),
        Brand::Govee => Ok(Some(govee::link(found, address))),
        Brand::Elgato => Ok(Some(elgato::link(found, address))),
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    links: Vec<KeptLink>,
    #[serde(default)]
    choice: Choice,
    /// What the lamps that Rigsapp drives showed before it.
    #[serde(default)]
    before: BTreeMap<String, LampLight>,
}

struct Live {
    kept: KeptLink,
    link: Box<dyn Link>,
    home: Home,
    read: Option<Instant>,
    problem: Option<Problem>,
    failures: u32,
    retry: Option<Instant>,
    /// When the next of its lamps that move is told, and which.
    next: Option<Instant>,
    turn: usize,
    /// The next image of those shown together.
    image: Option<Instant>,
}

impl Live {
    fn new(kept: KeptLink) -> Self {
        Self {
            link: kept.open(),
            kept,
            home: Home::default(),
            read: None,
            problem: None,
            failures: 0,
            retry: None,
            next: None,
            turn: 0,
            image: None,
        }
    }

    /// Keeps what an exchange with it says of it.
    fn heard<T>(&mut self, result: Result<T, Problem>) -> Result<T, Problem> {
        match result {
            Ok(value) => {
                (self.problem, self.failures, self.retry) = (None, 0, None);
                Ok(value)
            }
            Err(problem) => {
                self.problem = Some(problem);
                let wait = RETRY.saturating_mul(1 << self.failures.min(5)).min(RETRY_LONGEST);
                self.failures += 1;
                self.retry = Some(Instant::now() + wait);
                self.read = None;
                for lamp in &mut self.home.lamps {
                    lamp.reachable = false;
                }
                Err(problem)
            }
        }
    }

    fn may_be_asked(&self) -> bool {
        self.retry.is_none_or(|retry| Instant::now() >= retry)
    }

    fn read(&mut self) -> bool {
        let read = self.link.read();
        let Ok(mut home) = self.heard(read) else {
            return false;
        };
        for lamp in &mut home.lamps {
            lamp.id = format!("{}/{}", self.kept.id, lamp.id);
        }
        for scene in &mut home.scenes {
            scene.id = format!("{}/{}", self.kept.id, scene.id);
        }
        self.home = home;
        self.read = Some(Instant::now());
        true
    }

    /// Looks for it at another address of the network: a router may give it a new one.
    fn follow(&mut self) -> bool {
        let mut moved = None;
        search(LOOKS_AGAIN, &mut |found| {
            if found.id == self.kept.id {
                moved = found.host.parse().ok();
            }
        });
        let Some(host) = moved.filter(|host| *host != self.kept.host) else {
            return false;
        };
        self.kept.host = host;
        self.link = self.kept.open();
        true
    }
}

pub struct Lamps {
    file: Option<PathBuf>,
    kept: Kept,
    links: Vec<Live>,
    shared: Option<Look>,
    /// What each lamp driven by Rigsapp was last told to show.
    playing: BTreeMap<String, LampLight>,
    /// The PC is going off, and they went with it.
    off: bool,
}

impl Lamps {
    /// `file`: where the links and choices are kept.
    pub fn open(file: Option<PathBuf>) -> Self {
        let kept: Kept = file
            .as_ref()
            .map_or_else(Kept::default, |file| storage::load_mended(file, LARGEST_FILE));
        let links = kept.links.iter().cloned().map(Live::new).collect();
        Self {
            file,
            kept,
            links,
            shared: None,
            playing: BTreeMap::new(),
            off: false,
        }
    }

    pub fn linked(&self) -> Vec<Linked> {
        let links = self.links.iter().map(|live| Linked {
            id: live.kept.id.clone(),
            brand: live.kept.brand,
            name: live.kept.name.clone(),
            problem: live.problem,
            smoother_again: live.kept.brand == Brand::Hue && live.kept.client_key.is_none(),
        });
        links.collect()
    }

    /// To link one again without a search. It stays linked as it is until then.
    pub fn again(&self, id: &str) -> Option<Found> {
        let kept = &self.links.iter().find(|live| live.kept.id == id)?.kept;
        Some(Found {
            id: kept.id.clone(),
            brand: kept.brand,
            name: kept.name.clone(),
            host: kept.host.to_string(),
        })
    }

    /// For the log.
    pub fn take_news(&mut self) -> Vec<String> {
        self.links.iter_mut().filter_map(|live| live.link.take_news()).collect()
    }

    pub fn choice(&self) -> &Choice {
        &self.kept.choice
    }

    /// Every lamp, as it is now or as it was last seen.
    pub fn lamps(&self) -> Vec<Lamp> {
        let all = self.links.iter().flat_map(|live| &live.home.lamps);
        let shown = all.map(|lamp| {
            let mut lamp = lamp.clone();
            if let Some(drawn) = self.playing.get(&lamp.id) {
                lamp.light = LampLight {
                    on: lamp.light.on,
                    ..drawn.clone()
                };
            }
            lamp
        });
        shown.collect()
    }

    pub fn scenes(&self) -> Vec<Scene> {
        self.links
            .iter()
            .flat_map(|live| live.home.scenes.iter().cloned())
            .collect()
    }

    /// Asks again those read longer ago than `age`. One that does not answer is left alone for a
    /// while, unless the user just `asked`.
    pub fn refresh(&mut self, age: Duration, asked: bool) {
        let mut moved = false;
        for live in &mut self.links {
            if live.read.is_some_and(|read| read.elapsed() <= age) || !(asked || live.may_be_asked()) {
                continue;
            }
            // Not at the first failure: most often it is only slow.
            let lost = matches!(live.problem, Some(Problem::Silent | Problem::Stranger));
            if !live.read() && lost && live.follow() {
                moved = true;
                live.read();
            }
        }
        if moved {
            self.save();
        }
    }

    pub fn add(&mut self, link: KeptLink) {
        self.links.retain(|live| live.kept.id != link.id);
        self.links.push(Live::new(link));
        self.save();
    }

    /// Gives its lamps back what they showed, then forgets it.
    pub fn unlink(&mut self, id: &str) {
        let Some(at) = self.links.iter().position(|live| live.kept.id == id) else {
            return;
        };
        let its = |lamp: &String| lamp.starts_with(&format!("{id}/"));
        for lamp in self
            .kept
            .before
            .keys()
            .filter(|lamp| its(lamp))
            .cloned()
            .collect::<Vec<_>>()
        {
            let _ = self.give_back(&lamp);
        }
        self.links.remove(at).link.forget();
        self.kept.before.retain(|lamp, _| !its(lamp));
        self.kept.choice.moving.retain(|lamp, _| !its(lamp));
        self.kept.choice.left_out.retain(|lamp| !its(lamp));
        self.playing.retain(|lamp, _| !its(lamp));
        self.save();
    }

    /// The light of all the devices, if there is one.
    pub fn set_shared(&mut self, look: Option<Look>) {
        self.shared = look;
    }

    pub fn follow(&mut self, on: bool, left_out: Vec<String>) {
        self.kept.choice.follow = on;
        self.kept.choice.left_out = left_out.into_iter().take(500).collect();
        self.save();
    }

    /// The user lights these lamps so. One that followed the devices no longer does.
    pub fn set(&mut self, lights: &BTreeMap<String, LampLight>) -> Result<(), String> {
        lights.values().try_for_each(LampLight::check)?;
        let all = self.lamps();
        let chosen: Vec<(&Lamp, LampLight)> = lights
            .iter()
            .filter_map(|(id, light)| {
                let lamp = all.iter().find(|lamp| lamp.id == *id)?;
                Some((lamp, lamp.nearest(light)))
            })
            .collect();
        if chosen.is_empty() {
            return Err("these lamps are gone".to_owned());
        }
        self.leave(chosen.iter().map(|(lamp, _)| lamp.id.clone()).collect(), all.len());
        let mut problem = None;
        for (lamp, light) in chosen {
            if light.on && light.glow.moves() {
                // Turned off elsewhere, and on again here.
                if !lamp.light.on {
                    self.playing.remove(&lamp.id);
                }
                self.kept.choice.moving.insert(lamp.id.clone(), light);
                continue;
            }
            self.kept.choice.moving.remove(&lamp.id);
            self.kept.before.remove(&lamp.id);
            self.playing.remove(&lamp.id);
            if let Err(error) = self.tell(&lamp.id, &light) {
                problem = Some(error);
            }
        }
        self.save();
        match problem {
            Some(Problem::Refused) => Err("the lamps no longer let Rigsapp in: link them again".to_owned()),
            Some(Problem::Stranger) => Err("another device answers in place of the lamps".to_owned()),
            Some(Problem::Silent) => Err("the lamps do not answer".to_owned()),
            None => Ok(()),
        }
    }

    /// These no longer show the light of the devices; all of them: none does.
    fn leave(&mut self, lamps: Vec<String>, all: usize) {
        let choice = &mut self.kept.choice;
        if !choice.follow || self.shared.is_none() {
            return;
        }
        if lamps.len() == all {
            choice.follow = false;
            choice.left_out.clear();
        } else {
            choice.left_out.extend(lamps);
        }
    }

    pub fn play_scene(&mut self, id: &str) -> Result<(), String> {
        let gone = || "this scene is gone".to_owned();
        let live = self
            .links
            .iter_mut()
            .find(|live| live.home.scenes.iter().any(|scene| scene.id == id));
        let live = live.ok_or_else(gone)?;
        let scene = live
            .home
            .scenes
            .iter()
            .find(|scene| scene.id == id)
            .cloned()
            .ok_or_else(gone)?;
        let within = |lamp: &&Lamp| lamp.room == scene.room;
        let lamps: Vec<String> = live
            .home
            .lamps
            .iter()
            .filter(within)
            .map(|lamp| lamp.id.clone())
            .collect();
        let (_, name) = id.split_once('/').ok_or_else(gone)?;
        let played = live.link.play_scene(name);
        live.heard(played).map_err(|_| "the lamps do not answer".to_owned())?;
        live.read = None;
        for lamp in &lamps {
            self.kept.choice.moving.remove(lamp);
            self.kept.before.remove(lamp);
            self.playing.remove(lamp);
        }
        let all = self.links.iter().map(|live| live.home.lamps.len()).sum();
        self.leave(lamps, all);
        self.save();
        Ok(())
    }

    /// After a sleep of the PC: nothing said before counts.
    pub fn woke_up(&mut self) {
        for live in &mut self.links {
            live.link = live.kept.open();
            (live.read, live.retry, live.next, live.image) = (None, None, None, None);
        }
        self.playing.clear();
        self.off = false;
    }

    /// Has each lamp show what was chosen, at this moment of the lights that move. Returns when to
    /// come back; `None`: not before a choice changes.
    pub fn play(&mut self, now: Instant, ms: u64) -> Option<Instant> {
        if self.off {
            return None;
        }
        let choice = &self.kept.choice;
        let shared = choice.follow && self.shared.is_some();
        if !shared && choice.moving.is_empty() && self.kept.before.is_empty() {
            return None;
        }
        self.refresh(Duration::MAX, false);
        self.settle();
        let retry = self.links.iter().filter_map(|live| live.retry).min();
        self.show(now, ms).into_iter().chain(retry).min()
    }

    /// Starts and ends the lights that Rigsapp drives.
    fn settle(&mut self) {
        let mut changed = false;
        for lamp in self
            .links
            .iter()
            .flat_map(|live| live.home.lamps.clone())
            .collect::<Vec<_>>()
        {
            if !lamp.reachable {
                continue;
            }
            let wanted = self.kept.choice.drawn(&lamp.id, self.shared.as_ref());
            let Some(wanted) = wanted.map(|light| lamp.nearest(&light)) else {
                if self.kept.before.contains_key(&lamp.id) {
                    changed |= self.give_back(&lamp.id).is_ok();
                }
                continue;
            };
            if self.playing.get(&lamp.id) == Some(&wanted) {
                continue;
            }
            self.kept.before.entry(lamp.id.clone()).or_insert_with(|| {
                changed = true;
                lamp.light.clone()
            });
            if self.tell(&lamp.id, &wanted).is_ok() {
                self.playing.insert(lamp.id, wanted);
            }
        }
        if changed {
            self.save();
        }
    }

    fn give_back(&mut self, lamp: &str) -> Result<(), Problem> {
        if let Some(before) = self.kept.before.get(lamp).cloned() {
            self.tell(lamp, &before)?;
            self.kept.before.remove(lamp);
        }
        self.playing.remove(lamp);
        Ok(())
    }

    fn tell(&mut self, lamp: &str, light: &LampLight) -> Result<(), Problem> {
        let (link, name) = lamp.split_once('/').ok_or(Problem::Silent)?;
        let live = self
            .links
            .iter_mut()
            .find(|live| live.kept.id == link)
            .ok_or(Problem::Silent)?;
        let told = live.link.set(name, light);
        live.heard(told)?;
        if let Some(known) = live.home.lamps.iter_mut().find(|known| known.id == lamp) {
            // Off, it keeps its colour for later.
            if light.on {
                known.light = light.clone();
            } else {
                known.light.on = false;
            }
        }
        Ok(())
    }

    /// The next lamp of each link that is due.
    fn show(&mut self, now: Instant, ms: u64) -> Option<Instant> {
        let moving = |lamp: &&Lamp| {
            let light = self.playing.get(&lamp.id);
            lamp.light.on && lamp.reachable && light.is_some_and(|light| light.glow.moves())
        };
        let all: Vec<Vec<Lamp>> = self
            .links
            .iter()
            .map(|live| live.home.lamps.iter().filter(moving).cloned().collect())
            .collect();
        // A rainbow or a scene goes from one lamp to the next, over all those that show one.
        let mut wave: Vec<(&Option<String>, &str, &str)> = all
            .iter()
            .flatten()
            .filter(|lamp| {
                matches!(
                    self.playing[&lamp.id].glow,
                    Glow::Moves {
                        pattern: Pattern::Wave,
                        ..
                    } | Glow::Painted { .. }
                )
            })
            .map(|lamp| (&lamp.room, lamp.name.as_str(), lamp.id.as_str()))
            .collect();
        wave.sort_unstable();
        let room = 1.0 / wave.len().max(1) as f32;

        let mut soonest: Option<Instant> = None;
        for (live, lamps) in self.links.iter_mut().zip(&all) {
            let its = live.kept.id.clone() + "/";
            let driven = self
                .playing
                .iter()
                .any(|(lamp, light)| lamp.starts_with(&its) && light.glow.moves());
            // Before the next moment, whether it is still on.
            if driven && live.link.checked() && live.read.is_some_and(|read| read.elapsed() > CHECK) {
                live.read();
            }
            let place = |lamp: &Lamp| {
                let at = wave.iter().position(|(_, _, id)| *id == lamp.id).unwrap_or(0);
                (at as f32 * room, room)
            };
            let names: Vec<String> = lamps.iter().map(|lamp| lamp.id[its.len()..].to_owned()).collect();
            let together = if live.may_be_asked() {
                live.link.stream(&names)
            } else {
                BTreeMap::new()
            };
            let (together, lamps): (Vec<(&Lamp, u8)>, Vec<&Lamp>) = {
                let of = |lamp: &Lamp| together.get(&lamp.id[its.len()..]).copied();
                (
                    lamps.iter().filter_map(|lamp| Some((lamp, of(lamp)?))).collect(),
                    lamps.iter().filter(|lamp| of(lamp).is_none()).collect(),
                )
            };
            if together.is_empty() {
                live.image = None;
            } else {
                let step = live.link.stream_step();
                if live.image.is_none_or(|image| now >= image) {
                    let moments: Vec<Moment> = together
                        .iter()
                        .map(|(lamp, points)| {
                            let (colours, brightness) = moment(&self.playing[&lamp.id], *points, place(lamp), ms);
                            Moment {
                                lamp: &lamp.id[its.len()..],
                                colours,
                                brightness,
                            }
                        })
                        .collect();
                    live.link.show_all(&moments);
                    let due = live.image.filter(|image| now.saturating_duration_since(*image) < step);
                    live.image = Some(due.unwrap_or(now) + step);
                }
                soonest = soonest.into_iter().chain(live.image).min();
            }
            if lamps.is_empty() {
                live.next = None;
                if driven && live.link.checked() {
                    let check = live.read.unwrap_or(now) + CHECK;
                    soonest = Some(soonest.map_or(check, |at| at.min(check)));
                }
                continue;
            }
            let step = live.link.step(lamps.len());
            if live.next.is_none_or(|next| now >= next) {
                live.turn = (live.turn + 1) % lamps.len();
                let lamp = lamps[live.turn];
                let glides = step * u32::try_from(lamps.len()).unwrap_or(1);
                let then = ms + u64::try_from(glides.as_millis()).unwrap_or(0);
                let (colours, brightness) = moment(&self.playing[&lamp.id], lamp.points, place(lamp), then);
                let name = &lamp.id[its.len()..];
                let shown = live.link.show(name, &colours, brightness, glides);
                let shown = live.heard(shown);
                // From when it was due, not from now: no lamp falls behind the others.
                let due = live.next.filter(|next| now.saturating_duration_since(*next) < step);
                live.next = shown.is_ok().then(|| due.unwrap_or(now) + step);
            }
            if let Some(next) = live.next {
                soonest = Some(soonest.map_or(next, |at| at.min(next)));
            }
        }
        soonest
    }

    /// The PC goes off or sleeps, the lamps with it. What was chosen for them stays: those that
    /// Rigsapp drives are lit again with the PC.
    pub fn turn_off(&mut self) {
        self.off = true;
        for live in &mut self.links {
            live.link.stream(&[]);
        }
        for lamp in self.lamps() {
            let lit = lamp.light.on || self.playing.contains_key(&lamp.id);
            if lamp.reachable && lit {
                let _ = self.tell(
                    &lamp.id,
                    &LampLight {
                        on: false,
                        ..lamp.light
                    },
                );
            }
        }
    }

    /// Rigsapp stops: the lamps it drives show again what they did before. The choices stay.
    pub fn close(&mut self) {
        if self.off {
            self.save();
            return;
        }
        for lamp in self.kept.before.keys().cloned().collect::<Vec<_>>() {
            let _ = self.give_back(&lamp);
        }
        for live in &mut self.links {
            live.link.stream(&[]);
        }
        self.save();
    }

    fn save(&mut self) {
        self.kept.links = self.links.iter().map(|live| live.kept.clone()).collect();
        if let Some(file) = &self.file {
            // The next change tries again.
            let _ = storage::save(file, &self.kept);
        }
    }
}
