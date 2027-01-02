//! The test of a device, as the controller drives it: started from the device's page, fed with
//! what the device sends to Windows (`check_input.rs`, the demo's script otherwise), shown 30
//! times a second while it is open. What it means is worked out in [`crate::view::check`].
//!
//! Nothing is written to a device, and nothing pressed is kept: neither in the log nor in a file.

use std::time::Duration;

use rigsapp_core::gamepad::Stick;
use rigsapp_core::{language, log};
use rigsapp_ipc::{DeviceLighting, SettingKind};
use slint::{Color, ComponentHandle, ModelRc, SharedString, VecModel};

use crate::check_input::{self, Kind, Listener, Wanted};
use crate::view::check::{
    ButtonSaid, ControllerCheck, KeyboardCheck, MouseCheck, PACE_BARS, Session, StickCheck, Tally, Test, Tone, Zone,
    tally,
};
use crate::view::device_buttons::button_map;
use crate::view::logitech_keys::board;
use crate::{
    AppWindow, Check, CheckFix, CheckTone, CheckedButton, CheckedStick, Controller, DeviceControlRow, KEYBOARD_PAGE,
    KeyCap, MOUSE_PAGE, MouseText, Sections, Theme, demo, drawings, gamepad_page, keys, set_if_changed, sync_rows,
    with_controller,
};

const REFRESH: Duration = Duration::from_millis(33);
/// The key beside the left Shift, which American keyboards do not have.
const BESIDE_SHIFT: u8 = 0x64;
/// The names of the keys that said nothing, before "…".
const NAMED: usize = 8;

/// A key of the drawing, and what it types when that can be heard.
struct Drawn {
    cap: KeyCap,
    name: String,
    usage: Option<u8>,
}

/// The test going on, if any, and what the page shows of it.
#[derive(Default)]
pub struct CheckView {
    session: Option<Session>,
    listener: Option<Listener>,
    timer: slint::Timer,
    kind: Option<Kind>,
    keys: Vec<Drawn>,
    /// The user says every key was pressed.
    pressed_all: bool,
    size: i32,
    lists: Lists,
    sticks: [(StickShown, CheckedStick); 2],
    fixed: Option<Fixed>,
}

/// What was done for each stick when the user asked for it, and the zones of before.
struct Fixed {
    zones: [Option<Zone>; 2],
    before: Before,
}

enum Before {
    /// In the controller itself.
    Own([i32; 2]),
    /// In what Rigsapp gives to games, every profile's.
    Games(Vec<[Stick; 2]>),
}

/// The setting of a controller that says how much each stick ignores.
const OWN_ZONES: [&str; 2] = ["left-stick-start", "right-stick-start"];

/// What a stick shows, to change it only when it does.
type StickShown = Option<(bool, (f32, f32), bool, Vec<(f32, f32)>)>;

#[derive(Default)]
struct Lists {
    rows: std::rc::Rc<VecModel<crate::MouseButtonRow>>,
    top: std::rc::Rc<VecModel<SharedString>>,
    left: std::rc::Rc<VecModel<SharedString>>,
    buttons: std::rc::Rc<VecModel<CheckedButton>>,
    trail: std::rc::Rc<VecModel<bool>>,
    pace: std::rc::Rc<VecModel<f32>>,
    keys: std::rc::Rc<VecModel<KeyCap>>,
}

impl CheckView {
    /// What is typed goes to the test alone.
    pub fn takes_keys(&self) -> bool {
        self.kind == Some(Kind::Keyboard)
    }
}

fn ignored_by(zone: Option<Zone>) -> Option<i32> {
    match zone {
        Some(Zone::Ignore(zone)) => Some(zone),
        _ => None,
    }
}

fn tone(tone: Tone) -> CheckTone {
    match tone {
        Tone::Waiting => CheckTone::Waiting,
        Tone::Going => CheckTone::Going,
        Tone::Good => CheckTone::Good,
        Tone::Doubt => CheckTone::Doubt,
        Tone::Bad => CheckTone::Bad,
    }
}

fn number(count: usize) -> i32 {
    i32::try_from(count).unwrap_or(i32::MAX)
}

fn button(place: usize, said: &ButtonSaid) -> CheckedButton {
    CheckedButton {
        role: number(place) + 1,
        tone: tone(said.tone),
        pressed: said.pressed,
        clicks: number(said.clicks),
        doubles: number(said.doubles),
        frantic: said.frantic,
    }
}

/// The keys any keyboard of this size has, by the numbers the makers' lights use.
fn usual_keys(size: i32, beside_shift: bool) -> DeviceLighting {
    let kept = |usage: u8| match usage {
        BESIDE_SHIFT => beside_shift,
        0x31 => !beside_shift,
        0x32 => beside_shift,
        // Many keyboards have neither.
        0x65 | 0xE7 => false,
        0x53..=0x63 => size == 0,
        0x3A..=0x52 => size < 2,
        _ => true,
    };
    let zones = (1..=98_u8).chain(104..=111);
    DeviceLighting {
        effects: Vec::new(),
        paced: false,
        keys: zones
            .filter(|&zone| rigsapp_ipc::key_usage(zone).is_some_and(kept))
            .collect(),
        country: None,
        light: None,
    }
}

/// "A, Z, E…": the keys by their names.
fn named(keys: &[Drawn], usages: &[u8]) -> String {
    let mut names = usages.iter().filter_map(|usage| {
        let known = |key: &&Drawn| key.usage.map(crate::view::check::one_number) == Some(*usage);
        keys.iter().find(known).map(|key| key.name.as_str())
    });
    let mut text = names.by_ref().take(NAMED).collect::<Vec<_>>().join(", ");
    if names.next().is_some() {
        text.push('…');
    }
    text
}

/// The five buttons that click, on the drawing of the mouse called `name`.
fn usual_buttons(name: &str) -> Vec<crate::MouseButtonRow> {
    let first = i32::from(rigsapp_ipc::SMALL_BUTTONS);
    let controls = (1..=5).map(|role| DeviceControlRow {
        control: first + role,
        ..DeviceControlRow::default()
    });
    let mut rows = button_map(name, &controls.collect::<Vec<_>>()).rows;
    rows.iter_mut().for_each(|row| row.control -= first);
    rows
}

/// The wheel is a little higher than the right button and further from the labels: told first,
/// its line would go across the other one.
fn uncross(rows: &mut [crate::MouseButtonRow]) {
    let place = |role| rows.iter().position(|row| row.control == role);
    let (Some(right), Some(wheel)) = (place(2), place(3)) else {
        return;
    };
    let same = rows[right].view == rows[wheel].view && rows[right].side == rows[wheel].side;
    if same && rows[right].row == rows[wheel].row + 1 {
        rows[right].row -= 1;
        rows[wheel].row += 1;
    }
}

fn vendor_of(usb: &str) -> Option<(u16, u16)> {
    let (vendor, product) = usb.split_once(':')?;
    Some((
        u16::from_str_radix(vendor, 16).ok()?,
        u16::from_str_radix(product.get(..4)?, 16).ok()?,
    ))
}

impl Controller {
    /// The device the page shown is about, as the user knows it, and its USB IDs when known.
    fn checked_device(&self, kind: Kind) -> (String, Wanted) {
        let page = self.levels_view.page;
        let base = match kind {
            Kind::Mouse if page == MOUSE_PAGE => self.home.mouse(),
            Kind::Keyboard if page == KEYBOARD_PAGE => self.home.keyboard(),
            _ => None,
        };
        if let Some(device) = base {
            let known = rigsapp_core::device_db::DeviceDb::builtin();
            let ids = known.ok().and_then(|db| {
                let spec = db.devices().iter().find(|spec| spec.id == device.id)?;
                Some((spec.vendor_id, spec.product_id))
            });
            return (device.name.clone(), Wanted(ids));
        }
        let name = match kind {
            Kind::Controller => self.pad_shown().unwrap_or_default(),
            _ => self.device_of_page().unwrap_or_default(),
        };
        let listed = self.home.inventory().iter();
        let same = listed.filter(|entry| !entry.name.is_empty() && name.contains(&entry.name));
        let ids = same.filter_map(|entry| vendor_of(entry.usb_id.as_deref()?)).next();
        (name, Wanted(ids))
    }

    pub(crate) fn start_check(&mut self, kind: &str) {
        let kind = match kind {
            "mouse" => Kind::Mouse,
            "keyboard" => Kind::Keyboard,
            _ => Kind::Controller,
        };
        let Some(window) = self.window.upgrade() else {
            return;
        };
        self.leave_mouse_ram();
        self.leave_keyboard_ram();
        self.capture = None;
        let (name, wanted) = self.checked_device(kind);
        self.check.kind = Some(kind);
        self.draw_checked_keys(&window);
        let page = window.global::<Check>();
        page.set_device(name.as_str().into());
        page.set_kind(
            match kind {
                Kind::Mouse => "mouse",
                Kind::Keyboard => "keyboard",
                Kind::Controller => "controller",
            }
            .into(),
        );
        let of_kind = match kind {
            Kind::Controller => "gamepad",
            Kind::Keyboard => "keyboard",
            _ => "mouse",
        };
        page.set_drawn(drawings::drawn(
            drawings::named(of_kind, &name).map_or("", |model| model.id),
        ));
        self.check.listener = if window.get_demo() {
            let usages = self.check.keys.iter().filter_map(|key| key.usage);
            // The pages' own pictures are drawn from a script of their own.
            (!cfg!(test)).then(|| Listener::Script(demo::check::Script::new(kind, usages.collect())))
        } else {
            match Listener::start(kind, wanted) {
                Ok(listener) => Some(listener),
                Err(error) => {
                    log::line(format_args!("The test of a device cannot hear it: {error}."));
                    None
                }
            }
        };
        log::line(format_args!("Test of a device: {kind:?}, {name}."));
        self.check_again();
        page.set_open(true);
        if !cfg!(test) {
            self.check.timer.start(slint::TimerMode::Repeated, REFRESH, || {
                with_controller(Controller::check_tick);
            });
        }
    }

    pub(crate) fn leave_check(&mut self) {
        self.check.timer.stop();
        self.check.session = None;
        self.check.listener = None;
        self.check.kind = None;
        self.check.keys.clear();
        if let Some(window) = self.window.upgrade() {
            window.global::<Check>().set_open(false);
        }
    }

    /// From nothing, the same device.
    fn check_again(&mut self) {
        let test = match self.check.kind {
            Some(Kind::Mouse) => Test::Mouse(Box::new(MouseCheck::new(self.rate_of_page()))),
            Some(Kind::Keyboard) => Test::Keyboard(KeyboardCheck::default()),
            Some(Kind::Controller) => Test::Controller(ControllerCheck::default()),
            None => return,
        };
        self.check.session = Some(Session::new(test));
        self.check.pressed_all = false;
        self.check.sticks = Default::default();
        self.check.fixed = None;
        if let Some(Listener::Script(script)) = &mut self.check.listener {
            script.again();
        }
        self.show_check();
    }

    /// The reports per second the mouse of the page is set to.
    fn rate_of_page(&self) -> Option<u32> {
        if self.levels_view.page == MOUSE_PAGE {
            let details = self.mouse.details()?;
            return match &details.tuning {
                Some(tuning) => Some(tuning.report_rate_hz.into()),
                None => 1000_u32.checked_div(details.report_interval_ms.into()),
            };
        }
        let set = self
            .settings_of_page()
            .find(|setting| setting.setting == "report-rate")?;
        match &set.kind {
            SettingKind::Choice { value, .. } => u32::try_from(*value).ok(),
            _ => None,
        }
    }

    /// The drawing of the keyboard the page is about: its own when it is known key by key, any
    /// keyboard's otherwise.
    fn draw_checked_keys(&mut self, window: &AppWindow) {
        self.check.keys.clear();
        if self.check.kind != Some(Kind::Keyboard) {
            return;
        }
        let page = window.global::<Check>();
        let french = window.global::<MouseText>().get_french();
        let own = self.levels_view.page == KEYBOARD_PAGE;
        let beside_shift = language::is_french() || self.key_names.name(0x14) == "A";
        let mut sized = false;
        let mut given: Vec<String> = Vec::new();
        let made;
        let view = if own {
            given = self.setup.given();
            &self.keyboard
        } else {
            let listed = self.keys_of_page();
            sized = listed.is_none();
            let lighting = listed.unwrap_or_else(|| usual_keys(self.check.size, beside_shift));
            given.extend(
                lighting
                    .keys
                    .iter()
                    .filter(|key| self.key_has_job(**key))
                    .map(u8::to_string),
            );
            made = board(Some(&lighting), &self.key_names, french);
            &made
        };
        let mut mute = false;
        for mut cap in view.keys(&Default::default()) {
            if !cap.placed {
                continue;
            }
            let usage = if own {
                keys::usage_of_id(&cap.key)
            } else {
                cap.key.parse().ok().and_then(rigsapp_ipc::key_usage)
            };
            let usage = usage
                .filter(|_| !given.iter().any(|key| *key == cap.key.as_str()))
                .filter(|usage| *usage != BESIDE_SHIFT || beside_shift);
            let name = if french && !cap.fr.is_empty() {
                &cap.fr
            } else {
                &cap.name
            };
            let name = name.to_string();
            (cap.lit, cap.note) = (false, SharedString::default());
            if usage.is_none() {
                cap.label = SharedString::default();
                mute = true;
            }
            self.check.keys.push(Drawn { cap, name, usage });
        }
        let details = view.details();
        page.set_columns(details.and_then(|details| details.width).unwrap_or(1.0));
        page.set_rows_high(details.and_then(|details| details.height).unwrap_or(1.0));
        page.set_screen(own && window.global::<crate::KeyboardEditor>().get_keyboard().has_screen);
        page.set_mute_keys(mute);
        page.set_sized(sized);
        page.set_size(self.check.size);
    }

    /// What was heard since the last time.
    fn check_tick(&mut self) {
        let now = check_input::now();
        let heard = match &mut self.check.listener {
            Some(listener) => listener.take(now),
            None => Vec::new(),
        };
        self.check_hears(&heard, now);
    }

    pub(crate) fn check_hears(&mut self, heard: &[crate::view::check::Heard], now: f64) {
        let seen = self.levels_view.focused && !self.levels_view.minimized;
        let demo = matches!(self.check.listener, Some(Listener::Script(_)) | None);
        let Some(session) = &mut self.check.session else {
            return;
        };
        if let Some(window) = self.window.upgrade() {
            window.global::<Check>().set_paused(!seen && !demo);
        }
        if seen || demo {
            heard.iter().for_each(|heard| session.hear(heard));
            session.at(now);
        } else {
            session.pause();
        }
        if session.leaves() {
            self.leave_check();
            return;
        }
        self.show_check();
    }

    fn show_check(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let page = window.global::<Check>();
        let Some(session) = &self.check.session else {
            return;
        };
        page.set_silent(session.silent());
        page.set_other(session.other());
        match &session.test {
            Test::Mouse(mouse) => self.show_checked_mouse(&page, mouse),
            Test::Keyboard(keyboard) => self.show_checked_keyboard(&window, &page, keyboard),
            Test::Controller(controller) => {
                let sides = [&controller.left, &controller.right].map(Clone::clone);
                for (shown, stick) in self.check.sticks.iter_mut().zip(&sides) {
                    show_stick(shown, stick);
                }
                self.show_fix(&window, &page, &sides);
            }
        }
    }

    /// What the controller shown ignores by itself around the middle of each stick, and the most
    /// it can; `None`: it has no such setting.
    fn own_zones(&self) -> Option<[(i32, i32); 2]> {
        let of = |name: &str| {
            let mut settings = self.own_pad_settings()?;
            match settings.find(|setting| setting.setting == name)?.kind {
                SettingKind::Range { value, max, .. } => Some((value, max)),
                _ => None,
            }
        };
        Some([of(OWN_ZONES[0])?, of(OWN_ZONES[1])?])
    }

    /// What to ignore for each stick; worn out: a setting is not enough.
    fn wanted_zones(&self, sticks: &[StickCheck; 2]) -> [Option<Zone>; 2] {
        let own = self.own_zones();
        std::array::from_fn(|side| {
            let zone = sticks[side].zone(own.map_or(0, |own| own[side].0))?;
            let too_much = matches!((zone, own), (Zone::Ignore(zone), Some(own)) if zone > own[side].1);
            Some(if too_much { Zone::WornOut } else { zone })
        })
    }

    /// The sticks, and what can be done or was done for them.
    fn show_fix(&mut self, window: &AppWindow, page: &Check<'_>, sticks: &[StickCheck; 2]) {
        let own = self.own_zones();
        // A change the controller or the service refused is not there any more.
        let kept = self.check.fixed.as_ref().is_some_and(|fixed| {
            (0..2).all(|side| {
                let now = match &fixed.before {
                    Before::Own(_) => own.map(|own| own[side].0),
                    Before::Games(_) => self.pads.ignored(side),
                };
                ignored_by(fixed.zones[side]).is_none_or(|zone| now.is_some_and(|now| now >= zone))
            })
        });
        if !kept {
            self.check.fixed = None;
        }
        // Not worked out again once done: the controller hides more since then.
        let wanted = match &self.check.fixed {
            Some(fixed) => fixed.zones,
            None => self.wanted_zones(sticks),
        };
        let zones = wanted.map(ignored_by);
        // What Rigsapp gives to games is not what the test hears: it may be large enough already.
        let enough =
            own.is_none() && (0..2).all(|side| zones[side].is_none_or(|zone| self.pads.ignored(side) >= Some(zone)));
        let mut state = match (zones, enough) {
            ([None, None], _) => CheckFix::None,
            (_, true) => CheckFix::Done,
            _ if own.is_none() && !self.pads.can_change(window) => CheckFix::None,
            _ => CheckFix::Offered,
        };
        if self.check.fixed.is_some() {
            state = CheckFix::Done;
        }
        page.set_fix(state);
        page.set_can_undo(self.check.fixed.is_some());
        page.set_fix_in_games(own.is_none());
        page.set_games_off(own.is_none() && !self.pads.enabled());
        let [left, right] = std::array::from_fn(|side| CheckedStick {
            zone: match wanted[side] {
                Some(Zone::WornOut) => -1,
                _ => zones[side].unwrap_or(0),
            },
            ..self.check.sticks[side].1.clone()
        });
        page.set_left(left);
        page.set_right(right);
    }

    /// Ignores what the test found, in the controller when it can, in what Rigsapp gives to
    /// games otherwise. Only what is needed: a stick that is fine keeps its setting.
    fn fix_sticks(&mut self) {
        let Some(Session {
            test: Test::Controller(controller),
            ..
        }) = &self.check.session
        else {
            return;
        };
        let sticks = [controller.left.clone(), controller.right.clone()];
        let wanted = self.wanted_zones(&sticks);
        let zones = wanted.map(ignored_by);
        let before = match self.own_zones() {
            Some(own) => {
                self.set_own_zones(zones);
                Before::Own(own.map(|(zone, _)| zone))
            }
            None => {
                let before = self.pads.sticks();
                self.change_pads(|pads| pads.ignore(zones));
                Before::Games(before)
            }
        };
        self.check.fixed = Some(Fixed { zones: wanted, before });
        self.show_check();
    }

    fn undo_fix(&mut self) {
        let Some(fixed) = self.check.fixed.take() else {
            return;
        };
        match fixed.before {
            Before::Own(before) => {
                self.set_own_zones(std::array::from_fn(|side| {
                    ignored_by(fixed.zones[side]).map(|_| before[side])
                }));
            }
            Before::Games(before) => self.change_pads(|pads| pads.put_sticks(&before)),
        }
        self.show_check();
    }

    fn set_own_zones(&mut self, zones: [Option<i32>; 2]) {
        for (name, zone) in OWN_ZONES.into_iter().zip(zones) {
            if let Some(zone) = zone {
                self.set_own_pad(name, zone);
            }
        }
    }

    fn show_checked_mouse(&self, page: &Check<'_>, mouse: &MouseCheck) {
        let lists = &self.check.lists;
        if page.get_mapped() != page.get_device() {
            // By what its buttons do, when its page knows it; where any mouse has them otherwise.
            let own = self.levels_view.page == MOUSE_PAGE;
            let mut rows = if own {
                self.mouse.clicks(&self.key_names)
            } else {
                usual_buttons(&page.get_device())
            };
            uncross(&mut rows);
            let of = |view: &str| {
                let shapes = rows
                    .iter()
                    .map(|row| if row.view == view { row.shape.clone() } else { "".into() });
                let most = rows.iter().filter(|row| row.view == view).map(|row| row.rows).max();
                (shapes.collect::<Vec<_>>(), most.unwrap_or(0))
            };
            let ((top, top_rows), (left, left_rows)) = (of("top"), of("left"));
            lists.top.set_vec(top);
            lists.left.set_vec(left);
            page.set_top_rows(top_rows);
            page.set_left_rows(left_rows);
            let named = rows.into_iter().map(|row| crate::MouseButtonRow {
                button: row.control.to_string().into(),
                ..row
            });
            lists.rows.set_vec(named.collect::<Vec<_>>());
            page.set_mapped(page.get_device());
        }
        let said: Vec<ButtonSaid> = (0..5).map(|role| mouse.button(role)).collect();
        sync_rows(
            &lists.buttons,
            said.iter()
                .enumerate()
                .map(|(place, said)| button(place, said))
                .collect(),
        );
        let last = mouse.last().map(|role| (role, &said[role]));
        page.set_last(last.map_or_else(CheckedButton::default, |(role, said)| button(role, said)));
        sync_rows(
            &lists.trail,
            last.map(|(_, said)| said.trail.clone()).unwrap_or_default(),
        );
        page.set_rate(i32::try_from(mouse.rate()).unwrap_or(0));
        page.set_rate_set(mouse.set.and_then(|set| i32::try_from(set).ok()).unwrap_or(0));
        page.set_rate_tone(tone(mouse.rate_tone()));
        // The last movement stays on the right.
        let pace = mouse.pace();
        let bars = std::iter::repeat_n(0.0, PACE_BARS - pace.len().min(PACE_BARS)).chain(pace);
        sync_rows(&lists.pace, bars.collect());
    }

    fn show_checked_keyboard(&self, window: &AppWindow, page: &Check<'_>, keyboard: &KeyboardCheck) {
        let theme = window.global::<Theme>();
        let (ok, warning, danger) = (theme.get_ok(), theme.get_warning(), theme.get_danger());
        let keys = &self.check.keys;
        let caps = keys.iter().map(|key| {
            let mut cap = key.cap.clone();
            let Some(usage) = key.usage.map(crate::view::check::one_number) else {
                return cap;
            };
            if keyboard.pressed(usage) {
                (cap.lit, cap.colour) = (true, ok);
            }
            cap.hue = match keyboard.doubled(usage) {
                Tone::Good => ok,
                Tone::Going | Tone::Doubt => warning,
                _ if self.check.pressed_all => danger,
                _ => Color::default(),
            };
            // On the drawing of the keyboard, only the light of a key tells.
            if cap.hue != Color::default() {
                (cap.lit, cap.colour) = (true, cap.hue);
            } else if !cap.lit {
                cap.colour = Color::from_rgb_u8(0, 0, 0);
            }
            cap
        });
        sync_rows(&self.check.lists.keys, caps.collect());
        let Tally {
            seen,
            total,
            missing,
            doubled,
            odd,
        } = tally(keyboard, keys.iter().filter_map(|key| key.usage));
        page.set_seen(number(seen));
        page.set_total(number(total));
        page.set_pressed_all(self.check.pressed_all);
        page.set_missing_count(number(missing.len()));
        page.set_missing(named(keys, &missing).into());
        page.set_doubled(named(keys, &doubled).into());
        page.set_odd(named(keys, &odd).into());
    }
}

fn show_stick((before, shown): &mut (StickShown, CheckedStick), stick: &StickCheck) {
    let now = Some((stick.present, stick.at, stick.pushed, stick.rests.clone()));
    if *before == now {
        return;
    }
    let marks = shown.marks.clone();
    let same = before.as_ref().is_some_and(|(.., rests)| *rests == stick.rests);
    *before = now;
    let rests = stick.rests.iter().map(|&(across, up)| crate::StickMark { across, up });
    *shown = CheckedStick {
        present: stick.present,
        tone: tone(stick.tone()),
        across: stick.at.0,
        up: stick.at.1,
        pushed: stick.pushed,
        rests: number(stick.rests.len()),
        marks: if same {
            marks
        } else {
            ModelRc::new(rests.collect::<VecModel<_>>())
        },
        off: stick.off(),
        zone: 0,
    };
}

pub fn connect(window: &AppWindow) {
    let page = window.global::<Check>();
    with_controller(|controller| {
        let lists = &controller.check.lists;
        set_if_changed(&lists.buttons, Vec::new());
        page.set_rows(lists.rows.clone().into());
        page.set_top_shapes(lists.top.clone().into());
        page.set_left_shapes(lists.left.clone().into());
        page.set_buttons(lists.buttons.clone().into());
        page.set_trail(lists.trail.clone().into());
        page.set_pace(lists.pace.clone().into());
        page.set_keys(lists.keys.clone().into());
    });
    page.on_start(|kind| with_controller(|controller| controller.start_check(&kind)));
    page.on_leave(|| with_controller(Controller::leave_check));
    page.on_again(|| with_controller(Controller::check_again));
    page.on_all_pressed(|| {
        with_controller(|controller| {
            controller.check.pressed_all = true;
            controller.show_check();
        });
    });
    page.on_set_size(|size| {
        with_controller(|controller| {
            controller.check.size = size;
            if let Some(window) = controller.window.upgrade() {
                controller.draw_checked_keys(&window);
                controller.show_check();
            }
        });
    });
    page.on_fix_sticks(|| with_controller(Controller::fix_sticks));
    page.on_undo_fix(|| with_controller(Controller::undo_fix));
    let weak = window.as_weak();
    page.on_open_zone(move || {
        with_controller(|controller| {
            controller.leave_check();
            controller.pad_through_rigsapp();
        });
        // The ignored zone is with the sticks.
        if let Some(window) = weak.upgrade()
            && window.get_page() == gamepad_page::PAGE
        {
            window.global::<Sections>().set_open(1);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeyNames;

    #[test]
    fn any_keyboard_is_drawn_in_its_size() {
        let count = |size, french| {
            let keys = usual_keys(size, french);
            board(Some(&keys), &KeyNames::english(), french)
                .keys(&Default::default())
                .len()
        };
        let (full, smaller, compact) = (count(0, true), count(1, true), count(2, true));
        assert_eq!((full - smaller, smaller - compact), (17, 25));
        // 105 keys, less the two that many do not have.
        assert_eq!((full, count(0, false)), (103, 102));
    }

    #[test]
    fn many_keys_are_not_all_named() {
        let key = |usage: u8| Drawn {
            cap: KeyCap::default(),
            name: usage.to_string(),
            usage: Some(usage),
        };
        let keys: Vec<Drawn> = (4..20).map(key).collect();
        assert_eq!(named(&keys, &[4, 9]), "4, 9");
        assert!(named(&keys, &(4..20).collect::<Vec<_>>()).ends_with("11…"));
        assert_eq!(vendor_of("046D:C547"), Some((0x046D, 0xC547)));
        assert_eq!(vendor_of("USB"), None);
    }
}
