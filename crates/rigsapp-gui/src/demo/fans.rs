//! Made-up coolers and fans for `--demo`, which turn the way the service would have them.

use super::word;
use rigsapp_core::cooling::{Channel, Choices, Follower, Heat, Left, Mode, Order, Place, Source, Unit};
use rigsapp_ipc::{CoolingDetails, FanHelper, ReplyBody, RequestBody};

fn channel(id: &str, number: u8, pump: bool, rpm: u16, speed: u8) -> Channel {
    Channel {
        id: id.to_owned(),
        pump,
        name: None,
        number,
        rpm: Some(rpm),
        speed: Some(speed),
        least: if pump { 60 } else { 20 },
        settable: true,
        stalled: false,
        unmoved: false,
    }
}

fn unit(key: &str, name: &str, place: Place, left: Left, channels: Vec<Channel>) -> Unit {
    Unit {
        key: key.to_owned(),
        name: name.to_owned(),
        place,
        left,
        follows_liquid: left == Left::FollowsLiquid,
        loses_lights: false,
        liquid_c: None,
        probes: Vec::new(),
        channels,
        vendor_app: None,
        problem: None,
    }
}

pub fn details() -> CoolingDetails {
    let mut cooler = unit(
        "h100i",
        "Corsair H100i Platinum",
        Place::Usb,
        Left::FollowsLiquid,
        vec![
            channel("fan1", 1, false, 1040, 46),
            channel("fan2", 2, false, 1025, 46),
            channel("pump", 0, true, 2350, 75),
        ],
    );
    cooler.liquid_c = Some(33.4);
    let hub = unit(
        "hub",
        "NZXT RGB & Fan Controller",
        Place::Usb,
        Left::Steady,
        (1..=3)
            .map(|n| channel(&format!("fan{n}"), n, false, 780 + 15 * u16::from(n), 40))
            .collect(),
    );
    let mut board = unit(
        "board",
        "NCT6798D",
        Place::Motherboard,
        Left::ItsOwn,
        (1..=4)
            .map(|n| channel(&format!("fan{n}"), n, false, 700 + 40 * u16::from(n), 38))
            .collect(),
    );
    board.channels[0].unmoved = true;
    board.channels[3].rpm = Some(0);
    board.channels[3].settable = false;
    let card = unit(
        "card",
        "GeForce RTX 3060 Ti",
        Place::Graphics,
        Left::ItsOwn,
        vec![channel("fan1", 1, false, 1350, 42), channel("fan2", 2, false, 1342, 42)],
    );
    CoolingDetails {
        processor_c: Some(54.0),
        processor_w: Some(65.0),
        board_c: Some(38.0),
        memory_c: Some(41.0),
        graphics_c: Some(61.0),
        helper: FanHelper::Ready,
        units: vec![cooler, hub, board, card],
        choices: Choices::new(),
        can_undo: false,
    }
}

/// What the preview wants the page to say of the helper.
#[cfg(test)]
pub static HELPER: std::sync::Mutex<FanHelper> = std::sync::Mutex::new(FanHelper::Ready);

pub struct DemoFans {
    details: CoolingDetails,
    /// As they were at first: how fast each turns at a speed.
    before: CoolingDetails,
    marked: Choices,
}

/// A usual PC, its fans named by its user.
fn usual() -> CoolingDetails {
    let mut all = details();
    all.units.remove(1);
    all.units[1].channels.truncate(1);
    all.units[1].channels[0].unmoved = false;
    all.units[2].channels.truncate(1);
    let name = |all: &mut CoolingDetails, unit: &str, channel: &str, name: &str| {
        let choice = rigsapp_core::cooling::Choice {
            name: Some(name.to_owned()),
            mode: if channel == "pump" { Mode::Own } else { Mode::Balanced },
            source: (unit == "h100i" && channel != "pump").then_some(Source::Processor),
            ..Default::default()
        };
        let choices = all.choices.entry(unit.to_owned()).or_default();
        choices.insert(channel.to_owned(), choice);
    };
    all.units[0].channels.insert(1, channel("middle", 3, false, 1033, 46));
    name(&mut all, "h100i", "fan1", word("Avant, en haut", "Front, top"));
    name(&mut all, "h100i", "middle", word("Avant, au milieu", "Front, middle"));
    name(&mut all, "h100i", "fan2", word("Avant, en bas", "Front, bottom"));
    name(&mut all, "board", "fan1", word("Arrière", "Rear"));
    all
}

impl DemoFans {
    pub fn new() -> Self {
        let details = if crate::demo::whole() { details() } else { usual() };
        Self {
            before: details.clone(),
            details,
            marked: Choices::new(),
        }
    }

    pub fn answer(&mut self, request: &RequestBody) -> ReplyBody {
        match request {
            RequestBody::SetCooling { unit, channel, choice } => {
                let of_unit = self.details.choices.entry(unit.clone()).or_default();
                of_unit.insert(channel.clone(), choice.clone());
            }
            RequestBody::MarkCooling => self.marked = self.details.choices.clone(),
            RequestBody::UndoCoolingChanges => self.details.choices = self.marked.clone(),
            _ => {}
        }
        #[cfg(test)]
        {
            self.details.helper = *HELPER.lock().unwrap();
        }
        self.turn();
        self.details.can_undo = self.details.choices != self.marked;
        ReplyBody::Cooling(Box::new(self.details.clone()))
    }

    fn turn(&mut self) {
        for (unit, before) in self.details.units.iter_mut().zip(&self.before.units) {
            let whole = unit.clone();
            let heat = Heat {
                processor: self.details.processor_c,
                graphics: self.details.graphics_c,
                liquid: whole.liquid_c,
                probes: &whole.probes,
            };
            for (channel, before) in unit.channels.iter_mut().zip(&before.channels) {
                let choice = self
                    .details
                    .choices
                    .get(&whole.key)
                    .and_then(|unit| unit.get(&channel.id));
                let order = choice.map(|choice| Follower::default().order(&whole, channel, choice, &heat));
                let speed = match order {
                    Some(Order::Speed(speed)) => Some(speed),
                    Some(Order::Liquid(points)) => heat.liquid.map(|c| rigsapp_core::cooling::at(&points, c)),
                    Some(Order::Own) | None => before.speed,
                };
                let full = before
                    .rpm
                    .zip(before.speed)
                    .map(|(rpm, speed)| u32::from(rpm) * 100 / u32::from(speed.max(1)));
                channel.rpm = full
                    .zip(speed)
                    .and_then(|(full, speed)| u16::try_from(full * u32::from(speed) / 100).ok());
                channel.speed = speed;
            }
        }
    }
}
