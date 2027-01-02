//! Everything that cools this PC, seen in one way: coolers and hubs on USB
//! (`rigsapp_hid::coolers`), and the fans of the motherboard and the graphics card through
//! Rigsapp's helper (`rigsapp_fans`), when the user turned it on.
//!
//! Only opens a cooler once somebody asks about it: nothing is polled from here.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use rigsapp_core::cooling::{Channel, Left, Order, Place, Reaction, Unit};
use rigsapp_core::light_sync::{LightProblem, PartNeeds};
use rigsapp_core::log;
use rigsapp_fans::{Fan, Helper, Kind, Request, VERSION};
use rigsapp_hid::coolers::discovery::{self, Found};
use rigsapp_hid::coolers::{self, Cooler, Curve, LEFT_AT, Program};
use rigsapp_hid::hid_transport::HidTransport;

use super::board::Boards;
use super::lights::{COOLER, Lamp, Lit, Moment, Shown};
use crate::vendor;

/// Rigsapp's helper for the fans that need an administrator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HelperState {
    /// The user did not turn it on.
    #[default]
    Absent,
    /// It drives the graphics card's fans only: the motherboard's need the driver.
    GraphicsOnly,
    /// It works, and does not know this motherboard's chip.
    UnknownBoard,
    Ready,
    /// Of another version of Rigsapp.
    Outdated,
}

/// How everything is at one moment.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Look {
    pub processor_c: Option<f32>,
    pub processor_w: Option<f32>,
    pub board_c: Option<f32>,
    pub memory_c: Option<f32>,
    pub graphics_c: Option<f32>,
    pub units: Vec<Unit>,
    pub helper: HelperState,
}

/// What cools: this PC, or an invented one in tests.
pub trait Machine {
    /// Something was plugged in or out. Opens nothing.
    fn scan(&mut self);
    /// Whether there is a cooler on USB, or a helper.
    fn any(&self) -> bool;
    fn look(&mut self) -> Look;
    /// Nobody asks any longer: what only a look needs is put away.
    fn rest(&mut self) {}
    /// Channels by [`Channel::id`]; those that are not named keep what they do.
    fn order(&mut self, unit: &str, orders: &[(String, Order)]) -> Result<(), String>;
    /// The unit does what it did before Rigsapp.
    fn release(&mut self, unit: &str) -> Result<(), String>;
    /// The PC slept: the devices may have forgotten everything.
    fn woke_up(&mut self);
    /// Those with lights, whether they show the shared one or not. Opens nothing.
    fn lamps(&self) -> Vec<Lamp>;
    /// Has each show what was chosen for it, or no longer. Never a speed: what the fans were told stays.
    fn light(&mut self, at: &Moment<'_>) -> Shown;
}

const MOTHERBOARD: &str = "board";
/// Looks between two at which the makers' programs are looked for.
const VENDOR_EVERY: u32 = 8;
/// The same between two lights, when nothing else looks at the device.
pub(super) const VENDOR_REST: Duration = Duration::from_secs(30);

struct Usb {
    found: Found,
    cooler: Option<Cooler<HidTransport>>,
    /// Channels Rigsapp sets.
    driven: BTreeSet<u8>,
    vendor_app: Option<String>,
    looks: u32,
    vendor_checked: Option<Instant>,
    lit: Lit,
    /// It took a command once: the collection opened is the right one.
    answers: bool,
    /// Told once.
    light_problem: Option<String>,
}

#[derive(Default)]
pub struct Pc {
    usb: Vec<Usb>,
    pub(super) boards: Boards,
    helper: Option<Helper>,
    /// The fans the helper told of last, and what each unit of it holds.
    fans: Vec<Fan>,
    /// Of the motherboard's fans.
    reactions: BTreeMap<String, Reaction>,
    installed: bool,
    /// The lines of the log told last, each once until it changes.
    told: BTreeMap<&'static str, String>,
    #[cfg(windows)]
    graphics: Option<Option<crate::sensors::nvml::Reader>>,
}

impl Pc {
    pub fn new() -> Self {
        Self::default()
    }

    fn tell(&mut self, about: &'static str, line: String) {
        if self.told.get(about) != Some(&line) {
            log::line(format_args!("{line}"));
            self.told.insert(about, line);
        }
    }

    /// `None`: no helper.
    pub(super) fn ask(&mut self, request: &Request) -> Option<Result<rigsapp_fans::Reply, String>> {
        if self.helper.is_none() {
            self.helper = Helper::connect().ok();
            self.installed = self.helper.is_some();
        }
        let reply = self.helper.as_mut()?.ask(request);
        if reply.is_err() {
            // It was restarted, perhaps: connected again next time.
            self.helper = None;
        }
        Some(reply.map_err(|error| error.to_string()))
    }

    #[cfg(windows)]
    fn graphics_c(&mut self) -> Option<f32> {
        let reader = self
            .graphics
            .get_or_insert_with(crate::sensors::nvml::Reader::open)
            .as_ref()?;
        let warm = reader.sample().into_iter().filter_map(|card| card.temperature).max()?;
        Some(warm as f32)
    }

    #[cfg(not(windows))]
    fn graphics_c(&mut self) -> Option<f32> {
        None
    }

    fn helper_units(&mut self, look: &mut Look) {
        match self.ask(&Request::Read) {
            Some(Ok(reply)) if reply.version != VERSION => {
                look.helper = HelperState::Outdated;
                self.boards.told(&reply);
            }
            Some(Ok(reply)) => {
                self.boards.told(&reply);
                look.processor_c = reply.processor_c;
                look.processor_w = reply.processor_w;
                look.board_c = reply.board_c;
                look.memory_c = reply.memory_c;
                look.helper = match reply.problem.as_deref() {
                    Some("no-driver") => HelperState::GraphicsOnly,
                    Some("no-chip") => HelperState::UnknownBoard,
                    _ => HelperState::Ready,
                };
                let problem = reply.problem.filter(|problem| !problem.starts_with("no-"));
                self.fans = reply.fans;
                let some = |kind, least| {
                    let mut of = self.fans.iter().filter(|fan| fan.kind == kind);
                    of.any(|fan| fan.rpm.unwrap_or(0) >= least)
                };
                let line = format!(
                    "Fan helper: {:?}; motherboard fans: {}; graphics card fans: {}.",
                    look.helper,
                    match (some(Kind::Motherboard, 1), some(Kind::Motherboard, 0)) {
                        (true, _) => "turning",
                        (false, true) => "none turns on its sockets",
                        (false, false) => "not reachable",
                    },
                    if some(Kind::Graphics, 0) { "found" } else { "none found" },
                );
                self.tell("helper", line);
                let mut units = units(&self.fans, problem.as_deref());
                for channel in units
                    .iter_mut()
                    .filter(|unit| unit.place == Place::Motherboard)
                    .flat_map(|unit| &mut unit.channels)
                {
                    let reaction = self.reactions.entry(channel.id.clone()).or_default();
                    if let (Some(speed), Some(rpm)) = (channel.speed, channel.rpm) {
                        reaction.see(speed, rpm);
                    }
                    channel.unmoved = reaction.unmoved();
                }
                look.units.extend(units);
            }
            Some(Err(_)) | None => {}
        }
    }
}

/// The helper's fans, by what they are plugged in.
fn units(fans: &[Fan], problem: Option<&str>) -> Vec<Unit> {
    let mut units: BTreeMap<String, Unit> = BTreeMap::new();
    for fan in fans {
        // A socket with nothing in it.
        if fan.kind == Kind::Motherboard && !fan.driven && !fan.stalled && fan.rpm.unwrap_or(0) == 0 {
            continue;
        }
        let key = unit_of(fan);
        let unit = units.entry(key.clone()).or_insert_with(|| Unit {
            key,
            name: fan.device.clone(),
            place: match fan.kind {
                Kind::Motherboard => Place::Motherboard,
                Kind::Graphics => Place::Graphics,
            },
            left: Left::ItsOwn,
            follows_liquid: false,
            loses_lights: false,
            liquid_c: None,
            probes: Vec::new(),
            channels: Vec::new(),
            vendor_app: None,
            problem: problem.filter(|_| fan.kind == Kind::Motherboard).map(str::to_owned),
        });
        unit.channels.push(Channel {
            id: fan.id.clone(),
            pump: false,
            name: None,
            number: fan.number,
            rpm: fan.rpm,
            speed: fan.speed,
            least: fan.least,
            settable: fan.settable,
            stalled: fan.stalled,
            unmoved: false,
        });
    }
    units.into_values().collect()
}

/// "board", or "card-0" for the fans "card-0-0" and "card-0-1".
fn unit_of(fan: &Fan) -> String {
    match fan.kind {
        Kind::Motherboard => MOTHERBOARD.to_owned(),
        Kind::Graphics => fan.id.rsplit_once('-').map_or(&*fan.id, |(card, _)| card).to_owned(),
    }
}

impl Usb {
    fn new(found: Found) -> Self {
        Self {
            found,
            cooler: None,
            driven: BTreeSet::new(),
            vendor_app: None,
            looks: 0,
            vendor_checked: None,
            lit: Lit::default(),
            answers: false,
            light_problem: None,
        }
    }

    fn look_for_vendor(&mut self) {
        let running = vendor::running_vendor_app(self.found.model.vendor_id);
        self.vendor_app = running.ok().flatten().map(str::to_owned);
        self.vendor_checked = Some(Instant::now());
        if self.vendor_app.is_some() {
            // Two programs that drive one cooler undo each other's work: it is theirs.
            self.cooler = None;
            self.driven.clear();
        }
    }

    fn lamp(&self) -> Option<Lamp> {
        let model = self.found.model;
        model.lights().map(|lights| Lamp {
            key: self.found.key.clone(),
            name: model.name.to_owned(),
            kind: COOLER,
            lights,
            afterwards: model.afterwards(),
            needs: (model.lit_when_driven() && self.driven.is_empty()).then_some(PartNeeds::Fans),
            problem: match &self.vendor_app {
                Some(app) => Some(LightProblem::Held(app.clone())),
                None => self.light_problem.as_ref().map(|_| LightProblem::Refused),
            },
        })
    }

    fn light(&mut self, at: &Moment<'_>) -> Option<Instant> {
        let lights = self.found.model.lights()?;
        let wanted = at.wanted(&self.found.key, &lights);
        if self.cooler.is_none() {
            // Closed since: nobody knows what it shows now.
            self.lit.forget();
        }
        if wanted.is_none() && !self.lit.shows() {
            return None;
        }
        if wanted.is_some() && self.lamp()?.needs.is_some() {
            self.lit.forget();
            return None;
        }
        if let Some(retry) = self.lit.resting(at.now) {
            return Some(retry);
        }
        if self
            .vendor_checked
            .is_none_or(|checked| checked.elapsed() > VENDOR_REST)
        {
            self.look_for_vendor();
        }
        if self.vendor_app.is_some() {
            self.lit.forget();
            return wanted.map(|_| at.now + VENDOR_REST);
        }
        let shown = self.cooler().map(drop).and_then(|()| {
            // Opened just now. Borrowed apart from `lit`, another field.
            let cooler = self.cooler.as_mut().ok_or_else(String::new)?;
            self.lit.show(cooler, wanted.clone(), at)
        });
        match shown {
            Ok(next) => {
                self.answers |= self.lit.shows();
                self.light_problem = None;
                next
            }
            Err(problem) => {
                if self.driven.is_empty() {
                    // Opened again next time. Else the next look decides, for its fans.
                    self.close();
                }
                self.light_problem = Some(problem);
                let retry = self.lit.rest(at.now);
                wanted.map(|_| retry)
            }
        }
    }

    /// After a failure. One that never answered may have been opened at the wrong place.
    fn close(&mut self) {
        if self.cooler.take().is_some() && !self.answers {
            self.found.try_the_next();
        }
    }

    fn cooler(&mut self) -> Result<&mut Cooler<HidTransport>, String> {
        if self.cooler.is_none() {
            self.cooler = Some(self.found.open().map_err(|error| error.to_string())?);
        }
        self.cooler.as_mut().ok_or_else(String::new)
    }

    fn look(&mut self) -> Unit {
        let model = self.found.model;
        let mut unit = Unit {
            key: self.found.key.clone(),
            name: model.name.to_owned(),
            place: Place::Usb,
            left: left(model.left()),
            follows_liquid: model.follows_liquid(),
            loses_lights: model.loses_lights(),
            liquid_c: None,
            probes: Vec::new(),
            channels: Vec::new(),
            vendor_app: None,
            problem: None,
        };
        if self.looks % VENDOR_EVERY == 0 {
            self.look_for_vendor();
        }
        self.looks = self.looks.wrapping_add(1);
        unit.vendor_app.clone_from(&self.vendor_app);
        if unit.vendor_app.is_some() {
            return unit;
        }
        match self
            .cooler()
            .and_then(|cooler| cooler.read().map_err(|error| error.to_string()))
        {
            Ok(reading) => {
                self.answers = true;
                unit.liquid_c = reading.liquid_c;
                unit.probes = reading.probes;
                unit.channels = channels(&reading.channels, |channel| {
                    self.cooler.as_ref().is_some_and(|cooler| cooler.settable(channel))
                });
            }
            Err(problem) => {
                self.close();
                unit.problem = Some(problem);
            }
        }
        unit
    }

    fn order(&mut self, orders: &[(String, Order)]) -> Result<(), String> {
        if let Some(app) = &self.vendor_app {
            return Err(format!("{app} is running and drives this device"));
        }
        let follows = self.found.model.follows_liquid();
        let mut programs = Vec::new();
        let mut driven = self.driven.clone();
        for (id, order) in orders {
            let id: u8 = id.parse().map_err(|_| format!("no such channel: {id}"))?;
            match order {
                // It never was Rigsapp's: nothing to send.
                Order::Own if !self.driven.contains(&id) => {}
                Order::Own => {
                    driven.remove(&id);
                    // Its device has no way to take back one channel alone.
                    let own = if follows {
                        coolers::balanced(id == PUMP)
                    } else {
                        Program::Speed(LEFT_AT)
                    };
                    programs.push((id, own));
                }
                Order::Speed(speed) => {
                    driven.insert(id);
                    programs.push((id, Program::Speed(*speed)));
                }
                Order::Liquid(points) => {
                    driven.insert(id);
                    let curve = Curve::new(points).ok_or("a curve that goes down")?;
                    programs.push((id, Program::Liquid(curve)));
                }
            }
        }
        if driven.is_empty() {
            return if self.driven.is_empty() { Ok(()) } else { self.release() };
        }
        if programs.is_empty() {
            return Ok(());
        }
        self.cooler()?.set(&programs).map_err(|error| error.to_string())?;
        self.driven = driven;
        Ok(())
    }

    fn release(&mut self) -> Result<(), String> {
        // Opened again if it did not answer the last time: its fans must not stay as they are.
        if self.cooler.is_some() || !self.driven.is_empty() {
            let released = self.cooler()?.release().map_err(|error| error.to_string());
            if released.is_err() {
                self.cooler = None;
            }
            released?;
        }
        self.driven.clear();
        Ok(())
    }
}

/// The pump's channel on the coolers that follow their liquid.
const PUMP: u8 = 0;

fn left(left: discovery::Left) -> Left {
    match left {
        discovery::Left::FollowsLiquid => Left::FollowsLiquid,
        discovery::Left::ItsOwn => Left::ItsOwn,
        discovery::Left::Motherboard => Left::ItsOwnUnlessKilled,
        discovery::Left::Fixed => Left::Steady,
    }
}

fn channels(read: &[coolers::Channel], settable: impl Fn(&coolers::Channel) -> bool) -> Vec<Channel> {
    let (mut fans, mut pumps) = (0, 0);
    read.iter()
        .map(|channel| {
            let count = if channel.pump { &mut pumps } else { &mut fans };
            *count += 1;
            Channel {
                id: channel.id.to_string(),
                pump: channel.pump,
                name: channel.name.map(str::to_owned),
                number: *count,
                rpm: channel.rpm,
                speed: channel.speed,
                least: coolers::floor(channel.pump),
                settable: settable(channel),
                stalled: false,
                unmoved: false,
            }
        })
        .collect()
}

impl Machine for Pc {
    fn scan(&mut self) {
        let found = discovery::find().unwrap_or_default();
        let mut before = std::mem::take(&mut self.usb);
        self.usb = found
            .into_iter()
            .map(|found| match before.iter().position(|usb| usb.found.key == found.key) {
                Some(place) => before.swap_remove(place),
                None => Usb::new(found),
            })
            .collect();
        for usb in &mut self.usb {
            usb.lit.forget();
        }
        if self.helper.is_none() {
            self.helper = Helper::connect().ok();
            self.installed = self.helper.is_some();
        }
        self.scan_boards();
        let coolers: Vec<&str> = self.usb.iter().map(|usb| usb.found.model.name).collect();
        let line = super::inside::line(&self.boards.makers(), &coolers, self.installed);
        self.tell("inside", line);
    }

    fn any(&self) -> bool {
        self.installed || !self.usb.is_empty()
    }

    fn look(&mut self) -> Look {
        let mut look = Look {
            graphics_c: self.graphics_c(),
            ..Default::default()
        };
        // First: it gives the fans back when it hears nothing for a while.
        self.helper_units(&mut look);
        look.units.splice(0..0, self.usb.iter_mut().map(Usb::look));
        look
    }

    fn rest(&mut self) {
        // NVIDIA's library takes many megabytes.
        #[cfg(windows)]
        {
            self.graphics = None;
        }
    }

    fn order(&mut self, unit: &str, orders: &[(String, Order)]) -> Result<(), String> {
        if let Some(usb) = self.usb.iter_mut().find(|usb| usb.found.key == unit) {
            return usb.order(orders);
        }
        let mut speeds = Vec::new();
        let mut back = Vec::new();
        for (id, order) in orders {
            match order {
                Order::Speed(speed) => speeds.push((id.clone(), *speed)),
                Order::Own | Order::Liquid(_) => back.push(id.clone()),
            }
        }
        for request in [Request::Release { fans: back }, Request::Set { speeds }] {
            // An empty release is for every fan.
            if matches!(&request, Request::Release { fans } if fans.is_empty())
                || matches!(&request, Request::Set { speeds } if speeds.is_empty())
            {
                continue;
            }
            let reply = self.ask(&request).ok_or("Rigsapp's fan helper does not run")??;
            if let Some(problem) = reply.problem.filter(|problem| !problem.starts_with("no-")) {
                return Err(problem);
            }
        }
        Ok(())
    }

    fn release(&mut self, unit: &str) -> Result<(), String> {
        if let Some(usb) = self.usb.iter_mut().find(|usb| usb.found.key == unit) {
            return usb.release();
        }
        let of_unit = self.fans.iter().filter(|fan| unit_of(fan) == unit);
        let orders: Vec<_> = of_unit.map(|fan| (fan.id.clone(), Order::Own)).collect();
        self.order(unit, &orders)
    }

    fn woke_up(&mut self) {
        for usb in &mut self.usb {
            if let Some(cooler) = &mut usb.cooler {
                cooler.forget_start();
            }
            usb.lit.forget();
        }
        self.boards.woke_up();
    }

    fn lamps(&self) -> Vec<Lamp> {
        let coolers = self.usb.iter().filter_map(Usb::lamp);
        self.boards.lamps().chain(coolers).collect()
    }

    fn light(&mut self, at: &Moment<'_>) -> Shown {
        let mut shown = Shown::default();
        for usb in &mut self.usb {
            let before = usb.light_problem.clone();
            shown.next = [shown.next, usb.light(at)].into_iter().flatten().min();
            if let Some(problem) = usb.light_problem.clone().filter(|_| usb.light_problem != before) {
                shown.problems.push((usb.found.model.name.to_owned(), problem));
            }
        }
        self.light_boards(at, &mut shown);
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fan(id: &str, kind: Kind, number: u8, rpm: Option<u16>) -> Fan {
        Fan {
            id: id.to_owned(),
            kind,
            device: "Test".to_owned(),
            number,
            rpm,
            speed: Some(40),
            least: 30,
            settable: true,
            driven: false,
            stalled: false,
        }
    }

    #[test]
    fn the_helpers_fans_are_grouped() {
        let fans = [
            fan("card-0-0", Kind::Graphics, 1, None),
            fan("card-0-1", Kind::Graphics, 2, None),
            fan("board-0-0", Kind::Motherboard, 1, Some(900)),
            fan("board-0-1", Kind::Motherboard, 2, Some(0)),
        ];
        let units = units(&fans, None);
        let shape: Vec<_> = units.iter().map(|u| (&*u.key, u.channels.len())).collect();
        assert_eq!(shape, [("board", 1), ("card-0", 2)], "an empty socket is not a fan");
    }
}
