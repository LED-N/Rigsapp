//! The lights page: the same light on every device that has some, shown by the service
//! (`rigsapp-service/src/light_sync.rs`).
//!
//! A change shows at once, then goes to the service whole: a few times a second at most while a
//! slider is dragged, since each one lights every device again. The page undoes its changes by
//! itself: what the user chose is one small value, kept when the page opens.
//! The methods are the controller's (see `keyboard_page.rs`).

use std::time::Duration;

use rigsapp_core::device_db::DeviceDb;
use rigsapp_core::light_show::{Colour, Echo, Painted, Reaction, SCENES, scene};
use rigsapp_core::light_sync::{
    BRIGHTNESS, Follower, Follows, Look, PERIODS, Pattern, Plays, Sync, is_offered, sorted_looks,
};
use rigsapp_devices::open::Family;
use rigsapp_ipc::protocol::LightsState;
use rigsapp_ipc::{ReplyBody, RequestBody};
use slint::{Color, ComponentHandle, Model, SharedString, Timer, TimerMode};

use crate::hardware_page::update_list;
use crate::light_stage::Shown;
use crate::lit_scene::{LitScene, drawing};
use crate::my_looks::MyLooks;
use crate::rig::{self, Part, Piece};
use crate::{AppWindow, Controller, LightSync, LitDevice, LitPlace, LookTile, Paint, case_page, scene_art};

pub const PAGE: i32 = 13;
/// Those that show the scene.
pub(crate) const PAGES: [i32; 2] = [PAGE, case_page::PAGE];

/// Between two changes sent.
pub(crate) const PACE: Duration = Duration::from_millis(150);

/// What a pressed key does, in the order of the page; none comes first.
const ECHOES: [Echo; 4] = [Echo::Fade, Echo::Glow, Echo::Line, Echo::Ripple];
/// Of a press asked for on a scene that has none any more.
const PRESS_LASTS: u32 = 800;
/// How much of a rainbow the whole scene shows.
const ACROSS: f32 = 0.45;

/// What the page knows of the lights.
#[derive(Default)]
pub struct LightsView {
    state: LightsState,
    /// What the user chose, until the service says it: what it says meanwhile is older.
    ahead: Option<Sync>,
    /// Of `ahead`: sent, and answered.
    sent: bool,
    answered: bool,
    /// What the page opened with.
    opened: Option<Sync>,
    error: String,
    revision: i32,
    pace: Timer,
    scene: LitScene,
    mine: MyLooks,
    /// The one of `mine` the user chose, even changed since.
    open: Option<usize>,
}

impl LightsView {
    pub fn new(demo: bool) -> Self {
        Self {
            mine: MyLooks::load(demo),
            ..Self::default()
        }
    }

    fn sync(&self) -> &Sync {
        self.ahead.as_ref().unwrap_or(&self.state.sync)
    }

    fn receive(&mut self, state: LightsState) {
        if self.answered || self.ahead.as_ref() == Some(&state.sync) {
            self.ahead = None;
        }
        self.state = state;
    }

    fn replied(&mut self, sync: &Sync, reply: &ReplyBody) {
        if self.ahead.as_ref() != Some(sync) {
            return;
        }
        match reply {
            ReplyBody::Done { .. } => {
                self.error.clear();
                self.answered = true;
                if self.state.sync == *sync {
                    self.ahead = None;
                }
            }
            ReplyBody::Error { message } => {
                self.error.clone_from(message);
                self.ahead = None;
            }
            other => {
                self.error = format!("unexpected reply: {other:?}");
                self.ahead = None;
            }
        }
    }

    /// `false`: it is so already.
    fn change(&mut self, change: impl FnOnce(&mut Sync)) -> bool {
        let mut sync = self.sync().clone();
        change(&mut sync);
        if sync == *self.sync() {
            return false;
        }
        self.ahead = Some(sync);
        (self.sent, self.answered) = (false, false);
        true
    }

    /// What is to be sent now, once.
    fn take_unsent(&mut self) -> Option<Sync> {
        let sync = self.ahead.clone().filter(|_| !self.sent)?;
        self.sent = true;
        Some(sync)
    }

    fn can_undo(&self) -> bool {
        self.opened.as_ref().is_some_and(|opened| opened != self.sync())
    }

    /// The devices on the scene: those that can follow, and the PC.
    fn staged(&self) -> impl Iterator<Item = &Follower> {
        (self.state.devices.iter()).filter(|device| device.follows.can() || is_inside(device))
    }

    /// What stands for each of them: the first of the coolers has the fans at the front, the
    /// motherboard all the rest.
    fn pieces(&self) -> Vec<Piece> {
        let first = |kind: &str| self.staged().position(|device| device.kind.as_deref() == Some(kind));
        let (board, cooler) = (first("motherboard"), first("cooler"));
        (self.staged().enumerate())
            .map(|(at, device)| {
                if Some(at) == board {
                    Piece::Case(if cooler.is_some() { Part::Board } else { Part::Whole })
                } else if Some(at) == cooler {
                    Piece::Case(Part::Front)
                } else if is_inside(device) {
                    Piece::Nothing
                } else {
                    Piece::Model(drawing(&device.id, device.kind.as_deref(), &device.name))
                }
            })
            .collect()
    }

    /// What each of them shows now.
    fn shown(&self) -> Vec<Shown> {
        let Sync { on, look, left_out } = self.sync();
        self.staged()
            .zip(self.scene.places().iter().map(Some).chain(std::iter::repeat(None)))
            .map(|(device, place)| Shown {
                lit: *on && device.follows.can() && !left_out.contains(&device.id),
                pattern: match device.follows {
                    Follows::Nearly(pattern) if !is_pictured(device, look) => pattern,
                    _ => look.pattern,
                },
                colour: look.colour,
                period_ms: look.period_ms,
                brightness: f32::from(look.brightness) / 100.0,
                // One rainbow over all of them.
                span: place.map_or((0.0, 1.0), |place| {
                    let over = ACROSS / self.scene.width.max(1.0);
                    (place.x * over, place.width * over)
                }),
                scene: (look.scene).filter(|_| {
                    matches!(device.follows, Follows::Exactly | Follows::Nearly(Pattern::Wave))
                        || is_pictured(device, look)
                }),
                typed: is_typed_on(device),
                still: is_pictured(device, look),
                alone: is_its_own_way(device),
            })
            .collect()
    }

    /// Something moves on a device that is lit: a speed changes something.
    fn moves(&self) -> bool {
        let sync = self.sync();
        self.staged()
            .filter(|device| !sync.left_out.contains(&device.id) && !is_pictured(device, &sync.look))
            .any(|device| device.plays.moves(&sync.look))
    }

    /// The tiles of the ready-made looks: those that move on the user's devices, then the others.
    fn ready(&self) -> (Vec<LookTile>, Vec<LookTile>) {
        let tile = |at: usize| LookTile {
            id: SCENES[at].id.into(),
            name: SharedString::default(),
            effect: format!("scene:{}", SCENES[at].id).into(),
        };
        let (moving, still) = sorted_looks(&self.state.devices, self.sync());
        (
            moving.into_iter().map(tile).collect(),
            still.into_iter().map(tile).collect(),
        )
    }

    /// The user's own look that is on, changed since or not.
    fn open(&self) -> Option<usize> {
        let look = &self.sync().look;
        let list = self.mine.list();
        let own = |mine: &Painted| look.scene.is_some_and(|scene| scene.scene() == mine.scene());
        self.open
            .filter(|&at| {
                list.get(at)
                    .and_then(|mine| mine.scene())
                    .is_some_and(|mine| own(&mine))
            })
            .or_else(|| list.iter().position(|mine| mine.is(look)))
    }

    /// The tiles of the user's own looks.
    fn mine(&self) -> Vec<LookTile> {
        (self.mine.list().iter())
            .map(|mine| LookTile {
                id: SharedString::default(),
                name: mine.name.as_str().into(),
                effect: mine
                    .scene()
                    .map_or_else(|| "off".into(), |scene| scene_art::name(&scene).into()),
            })
            .collect()
    }

    fn rows(&self) -> Vec<LitDevice> {
        let sync = self.sync();
        let row = |device: &Follower| LitDevice {
            id: device.id.as_str().into(),
            name: crate::view::gear::model_name(&device.name).into(),
            kind: device.kind.as_deref().unwrap_or_default().into(),
            follows: device.follows.can() && !sync.left_out.contains(&device.id),
            instead: match device.follows {
                Follows::Exactly => "",
                Follows::Nearly(_) if is_pictured(device, &sync.look) => "picture",
                Follows::Nearly(Pattern::Wave) if is_its_own_way(device) => "own-way",
                // A keyboard that shows it its own way; the others have one colour for all of it.
                Follows::Nearly(Pattern::Wave) if sync.look.scene.is_some() => "simpler",
                Follows::Nearly(_) if sync.look.scene.is_some() => "main",
                Follows::Nearly(Pattern::Fixed) => "fixed",
                Follows::Nearly(Pattern::Breathing) => "breathing",
                Follows::Nearly(Pattern::Cycle | Pattern::Wave) => "cycle",
                Follows::NeedsFans => "fans",
                Follows::NeedsHelper => "helper",
                Follows::Not => "never",
            }
            .into(),
            keeps_last: device.keeps_last,
            alone: (self.state.devices.iter())
                .filter(|one| one.kind == device.kind)
                .count()
                == 1,
            place: LitPlace::default(),
        };
        let mut rows: Vec<LitDevice> = self.state.devices.iter().map(row).collect();
        for (device, place) in self.staged().zip(self.scene.places()) {
            if let Some(row) = rows.iter_mut().find(|row| row.id == device.id.as_str()) {
                row.place = place.clone();
            }
        }
        // Those that cannot follow last.
        rows.sort_by_key(|row| matches!(row.instead.as_str(), "fans" | "helper" | "never"));
        rows
    }
}

/// It is in the PC.
fn is_inside(device: &Follower) -> bool {
    matches!(device.kind.as_deref(), Some("motherboard" | "cooler"))
}

/// A keyboard that shows the look, or the rainbow, as a still picture: a colour for each key.
fn is_pictured(device: &Follower, look: &Look) -> bool {
    device.follows == Follows::Nearly(Pattern::Fixed)
        && device.kind.as_deref() == Some("keyboard")
        && (look.scene.is_some() || look.pattern == Pattern::Wave)
}

/// A keyboard that plays the nearest of its own effects.
fn is_its_own_way(device: &Follower) -> bool {
    device.follows == Follows::Nearly(Pattern::Wave) && matches!(device.plays, Plays::Alone | Plays::Twinkles)
}

/// A keyboard whose keys answer a press, in the light of all.
fn is_typed_on(device: &Follower) -> bool {
    let db = DeviceDb::builtin().ok();
    let spec = db.as_ref().and_then(|db| db.find_id(&device.id));
    device.follows == Follows::Exactly
        && spec.is_some_and(|spec| Family::of(spec.protocol).pictures_per_second().is_some())
}

/// The scene the light has, changed. Its nearest simple light goes with it.
fn repaint(look: &mut Look, change: impl FnOnce(&mut Painted)) {
    if let Some(mut scene) = look.scene {
        change(&mut scene);
        *look = look.painted(scene);
    }
}

/// `place`: among its colours, then the one of a pressed key.
fn tint(look: &mut Look, place: i32, colour: Colour) {
    repaint(look, |scene| match usize::try_from(place) {
        Ok(place) if place < scene.colours().len() => scene.set_colour(place, colour),
        _ => {
            if let Some(press) = &mut scene.press {
                press.colour = colour;
            }
        }
    });
}

fn shown(Colour([red, green, blue]): Colour) -> Color {
    Color::from_rgb_u8(red, green, blue)
}

fn chosen(colour: Color) -> Colour {
    Colour([colour.red(), colour.green(), colour.blue()])
}

/// From 0 (one round in [`PERIODS`]'s longest) to 100: each step as visible as the others.
pub(crate) fn speed_of(period_ms: u16) -> f32 {
    let (fast, slow) = (f32::from(*PERIODS.start()), f32::from(*PERIODS.end()));
    (slow / f32::from(period_ms)).ln() / (slow / fast).ln() * 100.0
}

pub(crate) fn period_of(speed: f32) -> u16 {
    let (fast, slow) = (f32::from(*PERIODS.start()), f32::from(*PERIODS.end()));
    let period = slow * (fast / slow).powf(speed.clamp(0.0, 100.0) / 100.0);
    ((period / 10.0).round() * 10.0).clamp(fast, slow) as u16
}

impl Controller {
    pub(crate) fn open_lights_page(&mut self) {
        self.lights.error.clear();
        self.lights.open = None;
        self.lights.opened = Some(self.lights.sync().clone());
        self.show_lights();
    }

    /// These devices share the light from now on, or no longer.
    fn follow(&mut self, which: impl Fn(&Follower) -> bool, on: bool) {
        let can = || self.lights.state.devices.iter().filter(|device| device.follows.can());
        let all: Vec<String> = can().map(|device| device.id.clone()).collect();
        let these: Vec<String> = can()
            .filter(|device| which(device))
            .map(|device| device.id.clone())
            .collect();
        self.change_lights(|sync| {
            if !sync.on && on {
                // The first ones: the others stay as they are.
                sync.left_out.extend(all);
                sync.on = true;
            }
            for device in these {
                if on {
                    sync.left_out.remove(&device);
                } else {
                    sync.left_out.insert(device);
                }
            }
        });
    }

    pub(crate) fn lights_changed(&mut self, state: LightsState) {
        if self.lights.state != state {
            self.lights.receive(state);
            self.show_lights();
        }
    }

    pub(crate) fn lights_answered(&mut self, sync: &Sync, reply: &ReplyBody) {
        self.lights.replied(sync, reply);
        self.show_lights();
    }

    pub(crate) fn change_lights(&mut self, change: impl FnOnce(&mut Sync)) {
        if !self.lights.change(change) {
            return;
        }
        self.show_lights();
        if !self.lights.pace.running() {
            self.send_lights();
        }
    }

    fn send_lights(&mut self) {
        let Some(sync) = self.lights.take_unsent() else {
            return;
        };
        self.studio(RequestBody::SetLightSync { sync });
        self.lights.pace.start(TimerMode::SingleShot, PACE, || {
            crate::with_controller(Self::send_lights);
        });
    }

    pub(crate) fn show_lights(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let page = window.global::<LightSync>();
        let open = window.get_page();
        if PAGES.contains(&open) {
            let mut pieces = self.lights.pieces();
            pieces.extend(self.room_piece());
            let mut names: Vec<String> = pieces.iter().map(Piece::name).collect();
            names.push(open.to_string());
            let build = |paint: &Paint<'_>, scale: f32| rig::build(paint, &pieces, scale, open == PAGE);
            if let Some(height) = self.lights.scene.lay_out(&window, names, build) {
                page.set_scene_height(height);
                page.set_cased(pieces.iter().any(|piece| matches!(piece, Piece::Case(_))));
            }
            let lamps = (pieces.last()).filter(|last| matches!(last, Piece::Lamps(..)));
            let place = lamps.and_then(|_| self.lights.scene.places().last().cloned());
            page.set_lamps(place.unwrap_or_default());
        }
        let view = &mut self.lights;
        let Sync { on, look, .. } = view.sync();
        let Look {
            pattern,
            colour: Colour([red, green, blue]),
            period_ms,
            brightness,
            scene,
        } = *look;
        page.set_offered(*on || is_offered(&view.state.devices));
        page.set_on(*on);
        page.set_pattern(Pattern::ALL.iter().position(|&one| one == pattern).unwrap_or(0) as i32);
        page.set_colour(Color::from_rgb_u8(red, green, blue));
        page.set_speed(speed_of(period_ms));
        page.set_brightness(brightness.into());
        let open = view.open();
        page.set_look_id(scene.map_or("", |scene| scene.scene().id).into());
        page.set_look_open(open.map_or(-1, |at| at as i32));
        page.set_look_name(open.map_or("", |at| view.mine.list()[at].name.as_str()).into());
        page.set_look_changed(match (open, scene) {
            (Some(at), _) => !view.mine.list()[at].is(look),
            (None, Some(known)) => {
                let own = Look::of_scene(known.scene(), brightness);
                (own.scene, own.period_ms) != (scene, period_ms)
            }
            (None, None) => false,
        });
        page.set_look_moves(view.moves());
        let (moving, still) = view.ready();
        update_list(page.get_looks(), moving, |list| page.set_looks(list));
        update_list(page.get_still_looks(), still, |list| page.set_still_looks(list));
        let press = scene.and_then(|scene| scene.press);
        page.set_press(
            press
                .and_then(|press| ECHOES.iter().position(|&one| one == press.echo))
                .map_or(0, |at| at as i32 + 1),
        );
        page.set_types(view.staged().any(is_typed_on));
        let tints = scene.map_or_else(Vec::new, |scene| scene.colours().iter().copied().map(shown).collect());
        update_list(page.get_tints(), tints, |list| page.set_tints(list));
        page.set_press_colour(press.map_or(Color::default(), |press| shown(press.colour)));
        update_list(page.get_mine(), view.mine(), |list| page.set_mine(list));
        page.set_can_undo(view.can_undo());
        page.set_error(view.error.as_str().into());
        let follows = |device: &&Follower| !view.sync().left_out.contains(&device.id);
        let mut can = (view.state.devices.iter()).filter(|device| device.follows.can());
        page.set_everyone(can.clone().all(|device| follows(&device)));
        page.set_case_follows(can.any(|device| is_inside(device) && follows(&device)));
        update_list(page.get_devices(), view.rows(), |list| page.set_devices(list));
        view.revision = view.revision.wrapping_add(1);
        page.set_revision(view.revision);
        self.case_follows(self.lights.sync().clone());
        self.room_follows(&self.lights.sync().clone());
        self.play_lights();
    }

    fn lights_seen(&self) -> bool {
        let view = &self.levels_view;
        PAGES.contains(&view.page) && view.focused && !view.minimized
    }

    /// Paints the scene, and goes on while something on it moves and can be seen.
    pub(crate) fn play_lights(&mut self) {
        if !PAGES.contains(&self.levels_view.page) {
            self.lights.scene.leave();
            return;
        }
        if !self.lights_seen() {
            let (time, since) = self.lights.scene.pause(self.lights.sync().look.period_ms);
            self.paint_lights(time, since);
        } else if self.lights.scene.start(Self::next_lights) {
            self.next_lights();
        }
    }

    fn next_lights(&mut self) {
        let (time, since) = self.lights.scene.tick();
        if !self.paint_lights(time, since) {
            self.lights.scene.stop();
        }
    }

    /// `false`: nothing moves any more.
    fn paint_lights(&mut self, time: Duration, since: Duration) -> bool {
        let mut shown = self.lights.shown();
        if self.levels_view.page == case_page::PAGE {
            // Each part of the PC may have a light of its own.
            for (device, shown) in self.lights.staged().zip(&mut shown) {
                if let Some(own) = (!shown.lit).then(|| self.case.own_light(&device.id)).flatten() {
                    *shown = Shown {
                        span: shown.span,
                        ..own
                    };
                }
            }
        }
        shown.extend(self.room.seen_together());
        let (Some(window), Some(picture)) = (self.window.upgrade(), self.lights.scene.paint(&shown, time, since))
        else {
            return false;
        };
        window.global::<LightSync>().set_scene(picture);
        true
    }
}

/// The page asks for everything through the `LightSync` global.
pub fn connect(window: &AppWindow) {
    fn change(change: impl FnOnce(&mut Sync)) {
        crate::with_controller(|controller| controller.change_lights(change));
    }

    /// To the user's own looks, then to what the page shows.
    fn keep(keep: impl FnOnce(&mut LightsView)) {
        crate::with_controller(|controller| {
            keep(&mut controller.lights);
            controller.show_lights();
        });
    }

    let page = window.global::<LightSync>();
    page.on_choose_look(|id| {
        let Some(scene) = scene(&id) else {
            return;
        };
        crate::with_controller(|controller| controller.lights.open = None);
        change(|sync| {
            sync.look = Look::of_scene(scene, sync.look.brightness);
            sync.on = true;
        });
    });
    page.on_choose_mine(|index| {
        crate::with_controller(|controller| {
            let index = usize::try_from(index).unwrap_or(usize::MAX);
            let Some(mine) = controller.lights.mine.list().get(index).cloned() else {
                return;
            };
            controller.lights.open = Some(index);
            controller.change_lights(|sync| {
                sync.look = mine.over(&sync.look);
                sync.on = true;
            });
            // Nothing changed when it was on already.
            controller.show_lights();
        });
    });
    page.on_restore_look(|| {
        crate::with_controller(|controller| {
            let view = &controller.lights;
            let mine = view.open().map(|at| view.mine.list()[at].clone());
            controller.change_lights(|sync| {
                if let Some(mine) = mine {
                    sync.look = mine.over(&sync.look);
                } else if let Some(scene) = sync.look.scene {
                    sync.look = Look::of_scene(scene.scene(), sync.look.brightness);
                }
            });
        });
    });
    page.on_save_look(|name| {
        keep(|view| {
            let look = view.sync().look;
            view.open = view.mine.add(&name, look).or(view.open);
        });
    });
    page.on_keep_changes(|| {
        keep(|view| {
            if let Some(at) = view.open() {
                let look = view.sync().look;
                view.mine.replace(at, look);
            }
        });
    });
    page.on_rename_look(|name| {
        keep(|view| {
            if let Some(at) = view.open() {
                view.mine.rename(at, &name);
            }
        });
    });
    page.on_delete_look(|| {
        keep(|view| {
            if let Some(at) = view.open() {
                view.mine.delete(at);
                view.open = None;
            }
        });
    });
    page.on_set_tint(|place, colour| change(|sync| tint(&mut sync.look, place, chosen(colour))));
    page.on_type_tint(|place, text| {
        if let Ok(colour) = text.trim().parse() {
            change(|sync| tint(&mut sync.look, place, colour));
        }
    });
    page.on_set_press(|index| {
        let echo = usize::try_from(index - 1).ok().and_then(|index| ECHOES.get(index));
        change(|sync| {
            repaint(&mut sync.look, |scene| {
                let own = scene.scene().reaction();
                scene.press = echo.map(|&echo| Reaction {
                    echo,
                    ..scene.press.unwrap_or(Reaction {
                        lasts_ms: own.lasts_ms.max(PRESS_LASTS),
                        ..own
                    })
                });
            });
        });
    });
    page.on_set_on(|on| change(|sync| sync.on = on));
    page.on_set_pattern(|index| {
        let pattern = usize::try_from(index).ok().and_then(|index| Pattern::ALL.get(index));
        change(|sync| {
            sync.look.pattern = pattern.copied().unwrap_or(sync.look.pattern);
            sync.look.scene = None;
            // Choosing a light turns the lights on.
            sync.on = true;
        });
    });
    page.on_set_colour(|colour| {
        change(|sync| sync.look.colour = chosen(colour));
    });
    page.on_type_colour(|text| {
        if let Ok(colour) = text.trim().parse() {
            change(|sync| sync.look.colour = colour);
        }
    });
    page.on_set_speed(|speed| {
        change(|sync| {
            sync.look.period_ms = period_of(speed);
            repaint(&mut sync.look, |_| {});
        });
    });
    page.on_set_brightness(|percent| {
        let (least, most) = (f32::from(*BRIGHTNESS.start()), f32::from(*BRIGHTNESS.end()));
        change(|sync| sync.look.brightness = percent.round().clamp(least, most) as u8);
    });
    page.on_set_follows(|device, on| {
        crate::with_controller(|controller| controller.follow(|one| one.id == device.as_str(), on));
    });
    page.on_set_case_follows(|on| {
        crate::with_controller(|controller| controller.follow(is_inside, on));
    });
    page.on_set_lamps_follow(|on| {
        crate::with_controller(|controller| controller.follow_lamps(on));
    });
    page.on_arrange(|width| {
        // Slint may ask while the controller updates the window.
        Timer::single_shot(Duration::ZERO, move || {
            crate::with_controller(|controller| {
                controller.lights.scene.width = width;
                controller.show_lights();
            });
        });
    });
    page.on_undo(|| {
        crate::with_controller(|controller| {
            if let Some(opened) = controller.lights.opened.clone() {
                controller.change_lights(|sync| *sync = opened);
            }
        });
    });
    let weak = window.as_weak();
    page.on_follows(move |device, _| {
        // From the page's own list: the controller may be the one that asks.
        weak.upgrade().is_some_and(|window| {
            let page = window.global::<LightSync>();
            page.get_on() && page.get_devices().iter().any(|one| one.follows && one.id == device)
        })
    });
}

#[cfg(test)]
mod tests {
    use rigsapp_core::light_sync::Follower;

    use super::*;

    fn view() -> LightsView {
        let device = |id: &str, follows| Follower {
            id: id.to_owned(),
            name: id.to_owned(),
            kind: None,
            follows,
            plays: Plays::default(),
            keeps_last: false,
        };
        let mut view = LightsView::default();
        view.receive(LightsState {
            sync: Sync::default(),
            devices: vec![
                device("mouse", Follows::Not),
                device("keyboard", Follows::Exactly),
                device("headset", Follows::Nearly(Pattern::Cycle)),
            ],
            ..LightsState::default()
        });
        view.opened = Some(view.sync().clone());
        view
    }

    #[test]
    fn a_change_shows_until_the_service_says_it() {
        let mut view = view();
        let old = view.state.clone();
        assert!(!view.change(|sync| sync.on = false) && !view.can_undo());
        assert!(view.change(|sync| sync.on = true) && view.can_undo());
        let first = view.take_unsent().unwrap();
        assert!(view.take_unsent().is_none(), "sent once");
        // The slider went on meanwhile.
        view.change(|sync| sync.look.brightness = 40);
        view.replied(&first, &ReplyBody::Done { warnings: Vec::new() });
        view.receive(LightsState {
            sync: first,
            ..old.clone()
        });
        assert_eq!(view.sync().look.brightness, 40);
        let last = view.take_unsent().unwrap();
        view.replied(&last, &ReplyBody::Done { warnings: Vec::new() });
        assert!(view.sync().on, "the state comes after the answer");
        view.receive(LightsState {
            sync: last,
            ..old.clone()
        });
        assert!(view.ahead.is_none() && view.sync().look.brightness == 40);

        view.change(|sync| sync.look.brightness = 90);
        let refused = view.take_unsent().unwrap();
        let message = "no".to_owned();
        view.replied(&refused, &ReplyBody::Error { message });
        assert_eq!((view.sync().look.brightness, view.error.as_str()), (40, "no"));
        // Another program changes it.
        view.receive(old);
        assert!(!view.sync().on && !view.can_undo());
    }

    #[test]
    fn the_devices_that_cannot_follow_come_last() {
        let mut view = view();
        view.change(|sync| {
            sync.on = true;
            sync.left_out.insert("keyboard".to_owned());
        });
        let rows: Vec<_> = (view.rows().into_iter())
            .map(|row| (row.id.to_string(), row.follows, row.instead.to_string()))
            .collect();
        let row = |id: &str, follows, instead: &str| (id.to_owned(), follows, instead.to_owned());
        assert_eq!(
            rows,
            [
                row("keyboard", false, ""),
                row("headset", true, "cycle"),
                row("mouse", false, "never")
            ]
        );
    }

    #[test]
    fn a_keyboard_that_cannot_move_a_look_shows_its_picture() {
        let mut view = view();
        for device in &mut view.state.devices {
            device.follows = Follows::Nearly(Pattern::Fixed);
            device.kind = Some(device.id.clone());
        }
        let night = Look::of_scene(rigsapp_core::light_show::scene("red-night").unwrap(), 100);
        view.change(|sync| (sync.on, sync.look) = (true, night));
        let row = |view: &LightsView, id: &str| view.rows().into_iter().find(|row| row.id == id).unwrap().instead;
        assert_eq!(
            (row(&view, "keyboard").as_str(), row(&view, "mouse").as_str()),
            ("picture", "main")
        );
        let shown = view.shown();
        let at = |id: &str| view.staged().position(|device| device.id == id).unwrap();
        let (keyboard, mouse) = (&shown[at("keyboard")], &shown[at("mouse")]);
        assert!(keyboard.still && keyboard.scene.is_some());
        assert!(!mouse.still && mouse.scene.is_none());
    }

    #[test]
    fn the_speed_goes_both_ways() {
        assert_eq!((period_of(0.0), period_of(100.0)), (*PERIODS.end(), *PERIODS.start()));
        for period in [1000, 2500, 6000, 20_000] {
            assert_eq!(period_of(speed_of(period)), period);
        }
    }
}
