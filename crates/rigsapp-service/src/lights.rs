//! The keyboards whose lighting moves: one thread each (`light_player.rs`), started with the
//! first effect, a game's colours included. A keyboard that never had one keeps being lit from
//! the devices' thread, as before, and costs nothing here; except one that forgets its colours
//! unless it is told to keep them, which has a thread from the first colour on.

use std::collections::BTreeMap;

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_core::light_show::{Colour, Light, MAX_BRIGHTNESS, Show};
use rigsapp_core::light_sync::{Look, Pattern};
use rigsapp_core::matches::{Look as MatchLook, Match};
use rigsapp_devices::keyboard::{open_keyboard, stage};
use rigsapp_devices::open::Family;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::key_colours::KeyColours;

use crate::light_player::{Open, Order, PlayerThread, Scene};
use crate::log;
use crate::pc_senses;

/// The two usages of one key (`#` or `*`, left of Enter): Windows says the first, a keyboard
/// may be numbered by the other.
const TWINS: (u8, u8) = (0x31, 0x32);

/// Rigsapp can show effects on this keyboard.
pub fn plays(spec: &DeviceSpec) -> bool {
    Family::of(spec.protocol).pictures_per_second().is_some()
}

type Start = Box<dyn Fn(&DeviceSpec) -> Option<PlayerThread>>;

struct Playing {
    spec: DeviceSpec,
    player: PlayerThread,
    /// The scenes last given, to know whether they react to the keys.
    everyday_reacts: bool,
    /// `None`: no game has its colours now.
    game_reacts: Option<bool>,
    in_match: bool,
    present: bool,
}

pub struct Lights {
    players: BTreeMap<String, Playing>,
    start: Start,
    seen: bool,
}

impl Lights {
    pub fn new() -> Self {
        Self::with(Box::new(start_player))
    }

    fn with(start: Start) -> Self {
        Self {
            players: BTreeMap::new(),
            start,
            seen: true,
        }
    }

    pub fn has(&self, device: &str) -> bool {
        self.players.contains_key(device)
    }

    pub fn start(&mut self, spec: &DeviceSpec) {
        if self.has(&spec.id) {
            return;
        }
        let Some(player) = (self.start)(spec) else { return };
        player.order(Order::Seen(self.seen));
        let playing = Playing {
            spec: spec.clone(),
            player,
            everyday_reacts: false,
            game_reacts: None,
            in_match: false,
            present: true,
        };
        self.players.insert(spec.id.clone(), playing);
    }

    /// What the keyboard shows out of the games. `false`: it has no effect and never had, the
    /// caller shows it.
    pub fn everyday(&mut self, spec: &DeviceSpec, scene: Scene) -> bool {
        let forgets = Family::of(spec.protocol).keep_alive().is_some();
        if !scene.show.is_empty() || (forgets && !scene.own) {
            self.start(spec);
        }
        let Some(playing) = self.players.get_mut(&spec.id) else {
            return false;
        };
        playing.everyday_reacts = scene.reacts();
        playing.player.order(Order::Everyday(Box::new(scene)));
        true
    }

    pub fn game(&mut self, spec: &DeviceSpec, light: Option<&Light>) {
        let Some(playing) = self.players.get_mut(&spec.id) else {
            return;
        };
        let scene = light.map(|light| scene_of(spec, light));
        playing.game_reacts = scene.as_ref().map(Scene::reacts);
        playing.player.order(Order::Game(scene.map(Box::new)));
    }

    /// The match being played and how this keyboard shows it (`None`: none).
    pub fn play_match(&mut self, device: &str, shown: Option<(MatchLook, Match)>) {
        if let Some(playing) = self.players.get_mut(device)
            && (playing.in_match || shown.is_some())
        {
            playing.in_match = shown.is_some();
            playing.player.order(Order::Match(shown.map(Box::new)));
        }
    }

    pub fn again(&mut self, device: &str) {
        if let Some(playing) = self.players.get_mut(device) {
            playing.present = true;
            playing.player.order(Order::Again);
        }
    }

    pub fn gone(&mut self, device: &str) {
        if let Some(playing) = self.players.get_mut(device) {
            playing.present = false;
            playing.player.order(Order::Gone);
        }
    }

    pub fn seen(&mut self, seen: bool) {
        self.seen = seen;
        for playing in self.players.values() {
            playing.player.order(Order::Seen(seen));
        }
    }

    /// `alone`: the keyboards that answer presses by themselves.
    pub fn wants_presses(&self, alone: impl Fn(&str) -> bool) -> bool {
        self.seen
            && self.players.values().any(|playing| {
                playing.present && playing.game_reacts.unwrap_or(playing.everyday_reacts) && !alone(&playing.spec.id)
            })
    }

    pub fn pressed(&self, ids: (u16, u16), usage: u8) {
        for playing in self.players.values() {
            if (playing.spec.vendor_id, playing.spec.product_id) != ids {
                continue;
            }
            let key = stage::key_of_usage(&playing.spec, usage).or_else(|| {
                let twin = (usage == TWINS.0).then_some(TWINS.1)?;
                stage::key_of_usage(&playing.spec, twin)
            });
            if let Some(key) = key {
                playing.player.order(Order::Press(key));
            }
        }
    }
}

/// The light every device shows together, on this keyboard. One Rigsapp does not play effects on
/// shows a still picture.
pub fn synced_scene(spec: &DeviceSpec, look: &Look) -> Scene {
    let Colour([red, green, blue]) = look.still();
    let still = KeyColours::uniform(Rgb::new(red, green, blue));
    let show = look.show((spec.keys.iter()).map(|key| (key.id.as_str(), key.group.as_deref())));
    let (colours, show) = match look.pattern {
        _ if plays(spec) => (still, show),
        _ if look.scene.is_some() => (stage::first_picture(spec, &still, &show), Show::default()),
        Pattern::Wave => (stage::first_picture(spec, &still, &show), Show::default()),
        _ => (still, Show::default()),
    };
    Scene {
        colours,
        brightness: MAX_BRIGHTNESS,
        own: false,
        show,
        in_step: true,
    }
}

fn scene_of(spec: &DeviceSpec, light: &Light) -> Scene {
    let mut colours = KeyColours::default();
    for key in &spec.keys {
        if let Some(colour) = light.keys.get(&key.id) {
            let [red, green, blue] = colour.0;
            colours.set(key.led, Rgb::new(red, green, blue));
        }
    }
    Scene {
        colours,
        brightness: light.brightness,
        own: false,
        show: light.show.clone(),
        in_step: false,
    }
}

fn start_player(spec: &DeviceSpec) -> Option<PlayerThread> {
    let pictures = Family::of(spec.protocol).pictures_per_second()?;
    let id = spec.id.clone();
    let open: Open = Box::new(move || {
        open_keyboard(&id)
            .map(|opened| opened.board)
            .map_err(|error| error.to_string())
    });
    match PlayerThread::start(spec.clone(), pictures, open, pc_senses::of_this_pc()) {
        Ok(player) => {
            log::line(format_args!(
                "Keyboard {}: its lighting has a thread of its own now ({pictures} pictures a second at most).",
                spec.id
            ));
            Some(player)
        }
        Err(error) => {
            log::line(format_args!(
                "Keyboard {}: its lighting's thread did not start ({error}).",
                spec.id
            ));
            None
        }
    }
}

#[cfg(test)]
mod recorded {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::mpsc::Receiver;

    use super::*;

    impl Lights {
        /// Without a thread nor a keyboard; the orders are lost.
        pub fn recorded() -> Self {
            Self::with(Box::new(|_| Some(PlayerThread::listened().0)))
        }

        /// The same, with the orders of the players started.
        pub fn heard() -> (Self, Rc<RefCell<Vec<Receiver<Order>>>>) {
            let heard = Rc::new(RefCell::new(Vec::new()));
            let inboxes = Rc::clone(&heard);
            let lights = Self::with(Box::new(move |_| {
                let (player, inbox) = PlayerThread::listened();
                inboxes.borrow_mut().push(inbox);
                Some(player)
            }));
            (lights, heard)
        }
    }
}
