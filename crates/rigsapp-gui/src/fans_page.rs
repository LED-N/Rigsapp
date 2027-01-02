//! The fans page: coolers, hubs, the motherboard's fans and the graphics card's, driven by the
//! service (`rigsapp-service/src/cooling.rs`).
//!
//! A change shows at once, then goes to the service. Until it answered that very change, what it
//! says of this fan is older than what the user sees ([`FansView::ahead`]).
//! The methods are the controller's (see `keyboard_page.rs`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use rigsapp_core::cooling::{self, Channel, Choice, Heat, Left, Mode, POINTS, Place, Source, Unit};
use rigsapp_ipc::{CoolingDetails, FanHelper, ReplyBody, RequestBody};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::hardware_page::update_list;
use crate::{AppWindow, Controller, FanCard, FanPoint, FanRow, FanUnit, Fans, log};

pub const PAGE: i32 = 11;

/// More devices than the page has sections for: the first ones show.
const UNITS: usize = 7;
/// The setup's exit code when the user said no to Windows.
const REFUSED: i32 = 2;
/// The place of `Mode::Fixed` and `Mode::Curve` among the page's modes.
const FIXED: i32 = 4;
const CURVE: i32 = 5;

/// What the page knows of the fans.
#[derive(Default)]
pub struct FansView {
    details: Option<CoolingDetails>,
    /// The choices sent and not answered yet, by device and fan.
    ahead: BTreeMap<(String, String), Choice>,
    /// The device and the fan shown, by their keys: others may come and go.
    unit: String,
    channel: String,
    error: String,
    /// Windows' prompt is open.
    working: bool,
    /// How the last setup ended, when it did nothing: as the window has it.
    setup_problem: &'static str,
    /// What the fan may follow, as the window has it.
    names: crate::Choices,
}

fn place_of(mode: &Mode) -> i32 {
    match mode {
        Mode::Own => 0,
        Mode::Quiet => 1,
        Mode::Balanced => 2,
        Mode::Fast => 3,
        Mode::Fixed { .. } => FIXED,
        Mode::Curve { .. } => CURVE,
    }
}

fn place_name(place: Place) -> &'static str {
    match place {
        Place::Usb => "usb",
        Place::Motherboard => "motherboard",
        Place::Graphics => "graphics",
    }
}

/// The fan's temperature is one of a liquid: other curves, another range.
fn is_liquid(source: Source) -> bool {
    matches!(source, Source::Liquid | Source::Probe { .. })
}

fn heat<'a>(details: &CoolingDetails, unit: &'a Unit) -> Heat<'a> {
    Heat {
        processor: details.processor_c,
        graphics: details.graphics_c,
        liquid: unit.liquid_c,
        probes: &unit.probes,
    }
}

fn degrees(celsius: Option<f32>) -> i32 {
    celsius.map_or(-1, |celsius| celsius.round().clamp(0.0, 150.0) as i32)
}

/// `(°C, percent)`, warmest last.
type Points = Vec<(u8, u8)>;

/// The curve a user's own one starts from.
fn start_of(mode: &Mode, source: Source, pump: bool, least: u8) -> Vec<(u8, u8)> {
    let ready = cooling::curve(mode, source, pump).filter(|points| cooling::valid_curve(points));
    ready
        .or_else(|| cooling::curve(&Mode::Balanced, source, pump))
        .unwrap_or_default()
        .into_iter()
        .map(|(celsius, speed)| (celsius, speed.max(least)))
        .collect()
}

/// The range of the drawing: that of the temperature followed, and every point of the curve.
fn range(source: Source, points: &[(u8, u8)]) -> (u8, u8) {
    let (from, to) = if is_liquid(source) { (20, 60) } else { (20, 100) };
    let first = points.first().map_or(from, |point| point.0);
    let last = points.last().map_or(to, |point| point.0);
    // The ready-made "full speed" starts at 0: no need to show that far.
    (if first >= 10 { from.min(first) } else { from }, to.max(last))
}

/// A point goes where the hand is, never past its neighbours, nor down when it gets warmer.
fn moved(points: &mut [(u8, u8)], index: usize, celsius: i32, speed: i32, least: u8, ends: (u8, u8)) {
    if index >= points.len() {
        return;
    }
    let before = index.checked_sub(1).map(|before| points[before]);
    let after = points.get(index + 1).copied();
    let low = before.map_or(ends.0, |point| point.0 + 1);
    let high = after.map_or(ends.1, |point| point.0 - 1).max(low);
    let slow = before.map_or(least, |point| point.1);
    let fast = after.map_or(100, |point| point.1).max(slow);
    points[index] = (
        celsius.clamp(low.into(), high.into()) as u8,
        speed.clamp(slow.into(), fast.into()) as u8,
    );
}

/// A new point in the middle of the widest part.
fn with_one_more(points: &mut Vec<(u8, u8)>) {
    if points.len() >= POINTS {
        return;
    }
    let widest = (1..points.len()).max_by_key(|&index| points[index].0 - points[index - 1].0);
    if let Some(index) = widest {
        let (before, after) = (points[index - 1], points[index]);
        if after.0 - before.0 >= 2 {
            let middle = |a: u8, b: u8| a + (b - a) / 2;
            points.insert(index, (middle(before.0, after.0), middle(before.1, after.1)));
        }
    }
}

/// The line of the speeds, from one side of the drawing to the other.
fn line(points: &[(i32, i32)], from: i32, to: i32, width: i32, height: i32) -> String {
    use std::fmt::Write;
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return String::new();
    };
    let span = (to - from).max(1);
    let mut path = String::new();
    for (celsius, speed) in std::iter::once((from, first.1))
        .chain(points.iter().copied())
        .chain(std::iter::once((to, last.1)))
    {
        let x = (celsius - from).clamp(0, span) * width / span;
        let y = (100 - speed.clamp(0, 100)) * height / 100;
        let _ = write!(path, "{}{x} {y}", if path.is_empty() { "M" } else { "L" });
    }
    path
}

impl FansView {
    /// The service answered `request`.
    fn receive(&mut self, request: &RequestBody, reply: ReplyBody) {
        if let RequestBody::SetCooling { unit, channel, choice } = request {
            let key = (unit.clone(), channel.clone());
            if self.ahead.get(&key) == Some(choice) {
                self.ahead.remove(&key);
            }
        }
        match reply {
            ReplyBody::Cooling(details) => {
                self.details = Some(*details);
                self.error.clear();
            }
            ReplyBody::Error { message } => self.error = message,
            ReplyBody::Done { .. } => {}
            other => self.error = format!("unexpected reply: {other:?}"),
        }
        self.settle();
    }

    fn units(&self) -> &[Unit] {
        let units = self.details.as_ref().map_or(&[][..], |details| &details.units);
        &units[..units.len().min(UNITS)]
    }

    /// The device and the fan shown are there: else the first ones.
    fn settle(&mut self) {
        let unit = self.unit().or_else(|| self.units().first());
        let channel = unit.and_then(|unit| {
            let same = unit.channels.iter().find(|channel| channel.id == self.channel);
            same.or_else(|| unit.channels.first())
        });
        let (unit, channel) = (
            unit.map(|unit| unit.key.clone()).unwrap_or_default(),
            channel.map(|channel| channel.id.clone()).unwrap_or_default(),
        );
        (self.unit, self.channel) = (unit, channel);
    }

    fn unit(&self) -> Option<&Unit> {
        self.units().iter().find(|unit| unit.key == self.unit)
    }

    fn channel(&self) -> Option<(&Unit, &Channel)> {
        let unit = self.unit()?;
        let channel = unit.channels.iter().find(|channel| channel.id == self.channel)?;
        Some((unit, channel))
    }

    fn choice(&self, unit: &Unit, channel: &Channel) -> Choice {
        let ahead = self.ahead.get(&(unit.key.clone(), channel.id.clone()));
        let kept = || self.details.as_ref()?.choices.get(&unit.key)?.get(&channel.id);
        ahead.or_else(kept).cloned().unwrap_or_default()
    }

    fn source(&self, unit: &Unit, choice: &Choice) -> Source {
        let usual = || {
            self.details
                .as_ref()
                .map_or(Source::Hottest, |details| heat(details, unit).usual(unit.place))
        };
        choice.source.unwrap_or_else(usual)
    }

    /// What this device's fans may follow.
    fn sources(&self, unit: &Unit, now: Source) -> Vec<Source> {
        let mut sources = Vec::new();
        if unit.liquid_c.is_some() {
            sources.push(Source::Liquid);
        }
        let graphics = self
            .details
            .as_ref()
            .is_some_and(|details| details.graphics_c.is_some());
        if graphics {
            sources.extend([Source::Hottest, Source::Processor, Source::Graphics]);
        } else {
            sources.push(Source::Processor);
        }
        sources.extend(unit.probes.iter().map(|&(number, _)| Source::Probe { number }));
        if !sources.contains(&now) {
            sources.insert(0, now);
        }
        sources
    }

    fn row(&self, unit: &Unit, channel: &Channel) -> FanRow {
        let choice = self.choice(unit, channel);
        FanRow {
            name: choice
                .name
                .as_ref()
                .or(channel.name.as_ref())
                .map_or("", String::as_str)
                .into(),
            number: channel.number.into(),
            pump: channel.pump || choice.pump,
            rpm: channel.rpm.map_or(-1, i32::from),
            speed: channel.speed.map_or(-1, i32::from),
            mode: place_of(&choice.mode),
            settable: channel.settable,
            stalled: channel.stalled,
            unmoved: channel.unmoved,
            unit: self.units().iter().position(|one| one.key == unit.key).unwrap_or(0) as i32,
            row: (unit.channels.iter().position(|one| one.id == channel.id)).unwrap_or(0) as i32,
            of: Default::default(),
            place: place_name(unit.place).into(),
        }
    }

    /// The fans of every device; those that would have the same name say whose they are.
    fn all(&self) -> Vec<FanRow> {
        let mut rows: Vec<FanRow> = (self.units().iter())
            .flat_map(|unit| unit.channels.iter().map(|channel| self.row(unit, channel)))
            .collect();
        let named = |row: &FanRow| (row.name.clone(), row.number, row.pump, row.place == "graphics");
        let names: Vec<_> = rows.iter().map(named).collect();
        for row in &mut rows {
            if names.iter().filter(|name| **name == named(row)).count() > 1
                && let Some(unit) = self.units().get(row.unit as usize)
            {
                row.of = crate::view::gear::model_name(&unit.name).into();
            }
        }
        rows
    }

    fn unit_row(&self, unit: &Unit) -> FanUnit {
        let settable = || unit.channels.iter().filter(|channel| channel.settable);
        let mut modes = settable().map(|channel| place_of(&self.choice(unit, channel).mode));
        let first = modes.next().unwrap_or(0);
        let details = self.details.as_ref();
        FanUnit {
            place: place_name(unit.place).into(),
            name: crate::view::gear::model_name(&unit.name).into(),
            celsius: degrees(match unit.place {
                Place::Usb => unit.liquid_c,
                Place::Motherboard => details.and_then(|details| details.processor_c),
                Place::Graphics => details.and_then(|details| details.graphics_c),
            }),
            mode: if modes.all(|mode| mode == first) { first } else { -1 },
            left: match unit.left {
                Left::FollowsLiquid => "liquid",
                Left::ItsOwn => "own",
                Left::ItsOwnUnlessKilled => "own-unless-killed",
                Left::Steady => "steady",
            }
            .into(),
            loses_lights: unit.loses_lights,
            vendor_app: unit.vendor_app.as_deref().unwrap_or_default().into(),
            problem: unit.problem.as_deref().unwrap_or_default().into(),
        }
    }

    /// The fan shown, the points of its curve, and what it may follow.
    fn card(&self) -> Option<(FanCard, Points, Vec<Source>)> {
        let (unit, channel) = self.channel()?;
        let details = self.details.as_ref()?;
        let choice = self.choice(unit, channel);
        let source = self.source(unit, &choice);
        let sources = self.sources(unit, source);
        let least = channel.least_for(&choice);
        // As the service plays it: never under what the fan needs.
        let points: Vec<_> = cooling::curve(&choice.mode, source, channel.pump || choice.pump)
            .unwrap_or_default()
            .into_iter()
            .map(|(celsius, speed)| (celsius, speed.max(least)))
            .collect();
        let (from, to) = range(source, &points);
        let celsius = heat(details, unit).of(source);
        let card = FanCard {
            fan: self.row(unit, channel),
            own_name: choice.name.as_deref().unwrap_or_default().into(),
            fixed: match choice.mode {
                Mode::Fixed { speed } => speed.max(least).into(),
                _ => 0,
            },
            least: least.into(),
            source: sources
                .iter()
                .position(|&other| other == source)
                .and_then(|index| i32::try_from(index).ok())
                .unwrap_or(-1),
            celsius: degrees(celsius),
            blind: celsius.is_none() && matches!(source, Source::Processor | Source::Hottest),
            said_pump: choice.pump,
            pump_known: unit.channels.iter().any(|channel| channel.pump),
            from: from.into(),
            to: to.into(),
            others: !channel.pump
                && unit
                    .channels
                    .iter()
                    .filter(|other| other.settable && !other.pump)
                    .count()
                    > 1,
        };
        Some((card, points, sources))
    }

    /// Changes the fan shown; gives what to send.
    fn change(&mut self, change: impl FnOnce(&Self, &Unit, &Channel, &mut Choice)) -> Option<RequestBody> {
        let (unit, channel) = self.channel()?;
        let before = self.choice(unit, channel);
        let mut choice = before.clone();
        change(self, unit, channel, &mut choice);
        if choice == before {
            return None;
        }
        let (unit, channel) = (unit.key.clone(), channel.id.clone());
        Some(self.keep(unit, channel, choice))
    }

    fn keep(&mut self, unit: String, channel: String, choice: Choice) -> RequestBody {
        self.ahead.insert((unit.clone(), channel.clone()), choice.clone());
        RequestBody::SetCooling { unit, channel, choice }
    }

    fn set_mode(&mut self, mode: i32) -> Option<RequestBody> {
        self.change(|view, unit, channel, choice| {
            if place_of(&choice.mode) == mode {
                return;
            }
            let (source, least) = (view.source(unit, choice), channel.least_for(choice));
            choice.mode = match mode {
                0 => Mode::Own,
                1 => Mode::Quiet,
                2 => Mode::Balanced,
                3 => Mode::Fast,
                FIXED => Mode::Fixed {
                    speed: channel.speed.unwrap_or(cooling::UNKNOWN).max(least),
                },
                CURVE => Mode::Curve {
                    points: start_of(&choice.mode, source, channel.pump || choice.pump, least),
                },
                _ => return,
            };
        })
    }

    fn set_source(&mut self, index: usize) -> Option<RequestBody> {
        self.change(|view, unit, channel, choice| {
            let before = view.source(unit, choice);
            let Some(&source) = view.sources(unit, before).get(index) else {
                return;
            };
            choice.source = Some(source);
            // A curve made for a liquid at 40 °C says nothing of a processor at 80 °C.
            if is_liquid(before) != is_liquid(source)
                && let Mode::Curve { points } = &mut choice.mode
            {
                let least = channel.least.max(if choice.pump { cooling::PUMP_LEAST } else { 0 });
                *points = start_of(&Mode::Balanced, source, channel.pump || choice.pump, least);
            }
        })
    }

    fn change_curve(&mut self, change: impl FnOnce(&mut Vec<(u8, u8)>, u8, (u8, u8))) -> Option<RequestBody> {
        self.change(|view, unit, channel, choice| {
            let (source, least) = (view.source(unit, choice), channel.least_for(choice));
            if let Mode::Curve { points } = &mut choice.mode {
                let ends = range(source, points);
                change(points, least, ends);
            }
        })
    }

    /// The other fans of the device, but its pumps, turn as this one does.
    fn same_for_all(&mut self) -> Vec<RequestBody> {
        let Some((unit, channel)) = self.channel() else {
            return Vec::new();
        };
        let model = self.choice(unit, channel);
        let others: Vec<_> = unit
            .channels
            .iter()
            .filter(|other| other.id != channel.id && other.settable && !other.pump)
            .filter_map(|other| {
                let before = self.choice(unit, other);
                let choice = Choice {
                    mode: model.mode.clone(),
                    source: model.source,
                    ..before.clone()
                };
                (!before.pump && choice != before).then(|| (unit.key.clone(), other.id.clone(), choice))
            })
            .collect();
        others
            .into_iter()
            .map(|(unit, channel, choice)| self.keep(unit, channel, choice))
            .collect()
    }

    fn select_unit(&mut self, index: usize) {
        if let Some(unit) = self.units().get(index) {
            let key = unit.key.clone();
            if key != self.unit {
                self.unit = key;
                self.channel.clear();
            }
            self.settle();
        }
    }

    fn select(&mut self, index: usize) {
        if let Some(channel) = self.unit().and_then(|unit| unit.channels.get(index)) {
            self.channel = channel.id.clone();
        }
    }
}

fn source_key(source: Source) -> String {
    match source {
        Source::Processor => "processor".to_owned(),
        Source::Graphics => "graphics".to_owned(),
        Source::Hottest => "hottest".to_owned(),
        Source::Liquid => "liquid".to_owned(),
        Source::Probe { number } => number.to_string(),
    }
}

/// The setup beside the window; `None` in a build that was not installed.
fn setup() -> Option<PathBuf> {
    let program = std::env::current_exe()
        .ok()?
        .with_file_name(rigsapp_core::distribution::MAINTENANCE);
    program.is_file().then_some(program)
}

impl Controller {
    /// The page opens: "Undo my changes" goes back to what is there now.
    pub(crate) fn open_fans_page(&mut self) {
        self.fans.error.clear();
        self.studio(RequestBody::MarkCooling);
        self.studio(RequestBody::Cooling);
        self.look_for_anti_cheat();
        self.fans.setup_problem = "";
        self.look_inside();
        self.show_fans();
    }

    /// Once per opening of a page that offers the driver: it only warns before that one is added.
    pub(crate) fn look_for_anti_cheat(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let anti_cheat = (!window.get_demo())
            .then(|| rigsapp_core::conflicts::running_strict_anti_cheat().ok().flatten())
            .flatten();
        window
            .global::<Fans>()
            .set_anti_cheat(anti_cheat.unwrap_or_default().into());
    }

    pub(crate) fn fans_answered(&mut self, request: &RequestBody, reply: ReplyBody) {
        self.fans.receive(request, reply);
        self.show_fans();
    }

    /// The page asks every two seconds, while it can be seen.
    fn refresh_fans(&mut self) {
        if !self.levels_view.minimized {
            self.studio(RequestBody::Cooling);
        }
    }

    fn change_fans(&mut self, change: impl FnOnce(&mut FansView) -> Option<RequestBody>) {
        if let Some(request) = change(&mut self.fans) {
            self.studio(request);
        }
        self.show_fans();
    }

    /// Has the setup put Rigsapp's helper among Windows' services, or take it away.
    fn install_fans(&mut self, what: &str) {
        let Some(program) = setup().filter(|_| !self.fans.working) else {
            return;
        };
        let what = what.to_owned();
        let started = std::thread::Builder::new().name("fan setup".to_owned()).spawn(move || {
            let outcome = std::process::Command::new(program).args(["--fans", &what]).status();
            let problem = match &outcome {
                Ok(status) if status.success() => "",
                Ok(status) if status.code() == Some(REFUSED) => "refused",
                _ => "failed",
            };
            match outcome {
                Ok(status) if status.success() => log::line(format_args!("Fan setup: \"{what}\" done.")),
                Ok(status) if status.code() == Some(REFUSED) => {
                    log::line(format_args!("Fan setup: \"{what}\" refused at Windows' prompt."));
                }
                Ok(status) => log::line(format_args!("Fan setup: \"{what}\" failed ({status}).")),
                Err(error) => log::line(format_args!("Fan setup: it did not start ({error}).")),
            }
            let _ = slint::invoke_from_event_loop(move || {
                crate::with_controller(|controller| {
                    controller.fans.working = false;
                    controller.fans.setup_problem = problem;
                    controller.studio(RequestBody::Cooling);
                    controller.show_fans();
                });
            });
        });
        match started {
            Ok(_) => self.fans.working = true,
            Err(error) => log::line(format_args!("Fan setup: no thread ({error}).")),
        }
        self.show_fans();
    }

    pub(crate) fn show_fans(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let page = window.global::<Fans>();
        let view = &mut self.fans;
        let units: Vec<_> = view.units().iter().map(|unit| view.unit_row(unit)).collect();
        let place = |index: Option<usize>| index.and_then(|index| i32::try_from(index).ok()).unwrap_or(0);
        let unit = place(view.units().iter().position(|unit| unit.key == view.unit));
        let shown = view.unit();
        let row = place(shown.and_then(|unit| unit.channels.iter().position(|channel| channel.id == view.channel)));
        let rows: Vec<_> = shown
            .map(|unit| unit.channels.iter().map(|channel| view.row(unit, channel)).collect())
            .unwrap_or_default();
        let all = view.all();
        let turning = all.iter().position(|fan| !fan.pump && fan.rpm > 0);
        page.set_turning(turning.map_or(-1, |at| at as i32));
        update_list(page.get_all(), all, |list| page.set_all(list));
        update_list(page.get_units(), units, |list| page.set_units(list));
        update_list(page.get_rows(), rows, |list| page.set_rows(list));
        page.set_unit(unit);
        page.set_row(row);
        let (card, points, sources) = view.card().unwrap_or_default();
        let points: Vec<_> = points
            .into_iter()
            .map(|(celsius, speed)| FanPoint {
                celsius: celsius.into(),
                speed: speed.into(),
            })
            .collect();
        // The point being dragged stays the same one; the line needs a new list to follow.
        update_list(page.get_points(), points.clone(), |list| page.set_points(list));
        page.set_outline(ModelRc::new(VecModel::from(points)));
        let sources = sources.into_iter().map(|source| source_key(source).into()).collect();
        if let Some(sources) = view.names.update(sources) {
            page.set_sources(sources);
        }
        page.set_card(card);
        let details = view.details.as_ref();
        window
            .global::<crate::Host>()
            .set_processor(degrees(details.and_then(|details| details.processor_c)));
        let host = window.global::<crate::Host>();
        host.set_memory_warm(degrees(details.and_then(|details| details.memory_c)));
        host.set_board_warm(degrees(details.and_then(|details| details.board_c)));
        host.set_watts(
            details
                .and_then(|details| details.processor_w)
                .map_or(0, |watts| watts.round() as i32),
        );
        page.set_read(details.is_some());
        page.set_error(view.error.as_str().into());
        page.set_can_undo(!view.ahead.is_empty() || details.is_some_and(|details| details.can_undo));
        page.set_helper(
            match details.map(|details| details.helper).unwrap_or_default() {
                FanHelper::Absent => "absent",
                FanHelper::GraphicsOnly => "graphics",
                FanHelper::UnknownBoard => "unknown",
                FanHelper::Ready => "ready",
                FanHelper::Outdated => "outdated",
            }
            .into(),
        );
        let turns = |place: Place| (details.iter()).any(|details| details.units.iter().any(|unit| unit.place == place));
        page.set_board_turns(turns(Place::Motherboard));
        page.set_card_turns(turns(Place::Graphics));
        page.set_setup_problem(view.setup_problem.into());
        page.set_working(view.working);
        page.set_installable(window.get_demo() || setup().is_some());
    }
}

/// The page asks for everything through the `Fans` global.
pub fn connect(window: &AppWindow) {
    use crate::with_controller;

    fn change(change: impl FnOnce(&mut FansView) -> Option<RequestBody>) {
        with_controller(|controller| controller.change_fans(change));
    }
    fn at(index: i32) -> usize {
        usize::try_from(index).unwrap_or(usize::MAX)
    }

    let page = window.global::<Fans>();
    page.on_line(|points, from, to, width, height| {
        let points: Vec<_> = points.iter().map(|point| (point.celsius, point.speed)).collect();
        line(&points, from, to, width, height).into()
    });
    page.on_refresh(|| with_controller(Controller::refresh_fans));
    page.on_select_unit(|index| {
        change(|view| {
            view.select_unit(at(index));
            None
        });
    });
    page.on_select(|index| {
        change(|view| {
            view.select(at(index));
            None
        });
    });
    page.on_set_mode(|mode| change(|view| view.set_mode(mode)));
    page.on_set_fixed(|speed| {
        change(|view| {
            view.change(|_, _, channel, choice| {
                if matches!(choice.mode, Mode::Fixed { .. }) {
                    let least = channel.least_for(choice);
                    choice.mode = Mode::Fixed {
                        speed: speed.clamp(least.into(), 100) as u8,
                    };
                }
            })
        });
    });
    page.on_set_source(|index| change(|view| view.set_source(at(index))));
    page.on_set_name(|name| {
        let name = name.trim().chars().take(30).collect::<String>();
        change(|view| view.change(|_, _, _, choice| choice.name = (!name.is_empty()).then_some(name)));
    });
    page.on_set_pump(|on| change(|view| view.change(|_, _, _, choice| choice.pump = on)));
    page.on_move_point(|index, celsius, speed| {
        change(|view| view.change_curve(|points, least, ends| moved(points, at(index), celsius, speed, least, ends)));
    });
    page.on_add_point(|| change(|view| view.change_curve(|points, _, _| with_one_more(points))));
    page.on_remove_point(|index| {
        change(|view| {
            view.change_curve(|points, _, _| {
                if points.len() > 2 && at(index) < points.len() {
                    points.remove(at(index));
                }
            })
        });
    });
    page.on_same_for_all(|| {
        with_controller(|controller| {
            for request in controller.fans.same_for_all() {
                controller.studio(request);
            }
            controller.show_fans();
        });
    });
    page.on_undo(|| {
        with_controller(|controller| {
            controller.fans.ahead.clear();
            controller.studio(RequestBody::UndoCoolingChanges);
            controller.show_fans();
        });
    });
    page.on_install(|what| with_controller(|controller| controller.install_fans(&what)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> FansView {
        let mut view = FansView::default();
        let details = crate::demo::fans::details();
        view.receive(&RequestBody::Cooling, ReplyBody::Cooling(Box::new(details)));
        view
    }

    fn sent(request: Option<RequestBody>) -> (String, Choice) {
        match request {
            Some(RequestBody::SetCooling { channel, choice, .. }) => (channel, choice),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_change_shows_until_its_own_answer() {
        let mut view = view();
        let old = view.details.clone().unwrap();
        let first = view.set_mode(1).unwrap();
        let second = view.set_mode(3).unwrap();
        view.receive(&first, ReplyBody::Cooling(Box::new(old.clone())));
        assert_eq!(
            view.card().unwrap().0.fan.mode,
            3,
            "the latest, not the answer to the first"
        );
        view.receive(&second, ReplyBody::Cooling(Box::new(old)));
        assert_eq!(view.card().unwrap().0.fan.mode, 0, "what the service says");
        let refused = view.set_mode(2).unwrap();
        let message = "no".to_owned();
        view.receive(&refused, ReplyBody::Error { message });
        assert_eq!((view.card().unwrap().0.fan.mode, view.error.as_str()), (0, "no"));
    }

    #[test]
    fn a_curve_is_always_one_the_service_takes() {
        let mut view = view();
        for unit in 0..view.units().len() {
            view.select_unit(unit);
            for channel in 0..view.unit().unwrap().channels.len() {
                view.select(channel);
                for before in [3, FIXED, 1] {
                    view.set_mode(before);
                    let (_, choice) = sent(view.set_mode(CURVE));
                    let Mode::Curve { points } = choice.mode else { panic!() };
                    assert!(cooling::valid_curve(&points), "{points:?}");
                }
            }
        }
        view.select_unit(0);
        for _ in 0..20 {
            view.change_curve(|points, _, _| with_one_more(points));
        }
        for (index, celsius, speed) in [(0, 200, -5), (3, -10, 300), (7, 500, 0), (1, 0, 0), (9, 1, 1)] {
            view.change_curve(|points, least, ends| moved(points, index, celsius, speed, least, ends));
            let (_, points, _) = view.card().unwrap();
            assert!(points.len() == POINTS && cooling::valid_curve(&points), "{points:?}");
        }
    }

    #[test]
    fn a_curve_does_not_go_from_the_liquid_to_the_processor() {
        let mut view = view();
        view.set_mode(CURVE);
        let (card, points, sources) = view.card().unwrap();
        assert_eq!((sources[0], card.source, card.to), (Source::Liquid, 0, 60));
        let processor = sources.iter().position(|&source| source == Source::Processor).unwrap();
        view.set_source(processor);
        let (card, others, _) = view.card().unwrap();
        assert_ne!(points, others);
        assert_eq!(card.to, 100);
    }

    #[test]
    fn the_same_for_all_leaves_the_pumps_alone() {
        let mut view = view();
        let hub = view
            .units()
            .iter()
            .position(|unit| unit.channels.iter().filter(|channel| !channel.pump).count() > 2)
            .unwrap();
        view.select_unit(hub);
        let fan = view
            .unit()
            .unwrap()
            .channels
            .iter()
            .position(|channel| !channel.pump)
            .unwrap();
        view.select(fan);
        view.set_mode(3);
        view.same_for_all();
        let unit = view.unit().unwrap();
        for channel in &unit.channels {
            let mode = view.choice(unit, channel).mode;
            assert_eq!(mode == Mode::Fast, channel.settable && !channel.pump, "{channel:?}");
        }
    }

    #[test]
    fn the_line_spans_the_drawing() {
        assert_eq!(
            line(&[(40, 50), (60, 100)], 20, 60, 400, 100),
            "M0 50L200 50L400 0L400 0"
        );
        assert_eq!(line(&[], 20, 60, 400, 100), "");
    }
}
