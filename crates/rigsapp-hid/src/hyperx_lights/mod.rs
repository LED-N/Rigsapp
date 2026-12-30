//! The lights of HyperX keyboards, microphones and of the first Pulsefire Haste.
//!
//! They have no setting to change: Rigsapp draws each picture and sends it. The device shows it for
//! a while, then goes back to its own light, so that a still picture is sent again
//! ([`Model::keep_ms`]), and nothing has to be undone. The commands that keep a picture in the
//! device are never sent, nor any other.
//!
//! Written from the documentation of another project (OpenRGB), without any of these devices: tried
//! on [`SimulatedLamps`](crate::fake::SimulatedLamps) only. What a key does, the game mode, the
//! gain and the pattern of a microphone are not documented, or have a button of their own.

mod keys;
pub mod models;
#[cfg(test)]
mod tests;

use std::thread;
use std::time::{Duration, Instant};

use crate::color::Rgb;
pub use crate::drawn_lights::{FRAME_MS, moves};
use crate::drawn_lights::{Lamp, SPREAD, choices, colour_of};
use crate::hid_transport::{CollectionSpec, HidTransport};
use crate::listing::HidList;
use crate::logitech_hidpp20::{Error, Light, Lights};
use crate::razer::keys::{FIRST_PLAIN_LIGHT, LOGO_LIGHT, number_of, place_of};
use crate::transport::{Transport, TransportError};
use keys::FN;
use models::{Dialect, Lamps, Model};

const VENDOR_PAGES: u16 = 0xFF00;
/// The number of the Fn key on the other keyboards that Rigsapp lights.
const FN_LIGHT: u8 = 170;
const REPORT_LEN: usize = 65;

/// How a picture starts, and what comes before each colour.
const START: u8 = 0x04;
const DIRECT: u8 = 0xF2;
const COLOUR: u8 = 0x81;
const PER_PACKET: usize = 16;
/// The same for the recent devices, which number their packets.
const RECENT: u8 = 0x44;
const RECENT_START: u8 = 1;
const RECENT_COLOURS: u8 = 2;
const PER_RECENT_PACKET: usize = 20;
/// The Alloy Origins Core.
const CORE_COLOURS: u8 = 0xA2;
const CORE_LEN: usize = 380;
const PER_CORE_PACKET: usize = 60;

/// Between the two reports of a microphone.
const MICROPHONE_PAUSE: Duration = Duration::from_millis(15);
const ANSWER: Duration = Duration::from_millis(500);

#[derive(Debug, Clone)]
pub struct LampsEndpoint {
    pub model: &'static Model,
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub instance: String,
    /// Its other collections that may be the one: this device's documentation names no page.
    others: Vec<String>,
}

/// Those whose lights can be set, by the vendor collections that may take them.
pub fn find_endpoints(list: &HidList) -> Vec<LampsEndpoint> {
    let mut found: Vec<LampsEndpoint> = Vec::new();
    for info in &list.collections {
        let Some(model) = models::of(info.vendor_id, info.product_id) else {
            continue;
        };
        let is_theirs = info.usage_page >= VENDOR_PAGES
            && info.interface_number == model.interface
            && model.usage_page.is_none_or(|page| page == info.usage_page);
        if !is_theirs {
            continue;
        }
        let endpoint = LampsEndpoint {
            model,
            path: info.path.clone(),
            vendor_id: info.vendor_id,
            product_id: info.product_id,
            instance: info.instance().to_owned(),
            others: Vec::new(),
        };
        match found.iter_mut().find(|known| known.instance == endpoint.instance) {
            Some(known) => {
                known.others.push(endpoint.path);
                known.others.sort();
                if known.others[0] < known.path {
                    std::mem::swap(&mut known.path, &mut known.others[0]);
                }
            }
            None => found.push(endpoint),
        }
    }
    found
}

/// The one of several collections to send the lights to, from how long the reports of each are
/// (one more; 0: it did not open): the first that takes them whole, else the first that takes the most.
fn best_of(lengths: &[usize]) -> Option<usize> {
    let room = |at: &usize| lengths[*at].min(1 + REPORT_LEN);
    (0..lengths.len()).rev().max_by_key(room)
}

impl Dialect {
    /// It takes its pictures as feature reports, not output ones.
    fn by_feature(self) -> bool {
        matches!(self, Self::Marked | Self::Mouse | Self::Microphone)
    }
}

impl LampsEndpoint {
    /// Windows may list first a collection that takes nothing: the one opened is the one whose
    /// reports are long enough, which it knows without asking the device.
    pub fn open(&self) -> Result<Painter<HidTransport>, TransportError> {
        let mut opened = vec![self.open_at(&self.path)];
        opened.extend(self.others.iter().map(|path| self.open_at(path)));
        let lengths: Vec<usize> = opened
            .iter()
            .map(|one| match one.as_ref().map(HidTransport::lengths) {
                Ok(Some((_, feature))) if self.model.dialect.by_feature() => 1 + feature,
                Ok(Some((output, _))) => 1 + output,
                Ok(None) => 1,
                Err(_) => 0,
            })
            .collect();
        let best = opened.swap_remove(best_of(&lengths).unwrap_or(0));
        Ok(Painter::new(best?, self.model))
    }

    fn open_at(&self, path: &str) -> Result<HidTransport, TransportError> {
        let id = match self.model.dialect {
            Dialect::Recent { .. } => RECENT,
            _ => 0,
        };
        let spec = CollectionSpec {
            path,
            output_report_ids: &[id],
        };
        HidTransport::open(&[spec])
    }
}

fn lamps(model: &Model) -> Vec<Lamp> {
    let lamp = |at: usize, number, x: f32, y: f32| Lamp {
        number,
        at: at as u8,
        x,
        y,
    };
    match model.lamps {
        Lamps::Logo => vec![lamp(0, LOGO_LIGHT, 0.0, 0.0)],
        Lamps::Keys(usages) => {
            let lit = usages.iter().enumerate().filter(|(_, usage)| **usage != 0);
            lit.map(|(at, &usage)| {
                let (number, place) = match usage {
                    FN => (FN_LIGHT, Some((5, 12))),
                    usage => (number_of(usage), place_of(usage)),
                };
                let (row, column) = place.unwrap_or_default();
                lamp(at, number, column.into(), row.into())
            })
            .collect()
        }
        Lamps::Across(count) => {
            let step = SPREAD / f32::from(count);
            (0..count)
                .map(|at| lamp(at.into(), FIRST_PLAIN_LIGHT + at, f32::from(at) * step, 0.0))
                .collect()
        }
        Lamps::Down { rows, columns } => {
            let step = SPREAD / f32::from(columns);
            let all = (0..rows).flat_map(|row| (0..columns).map(move |column| (row, column)));
            all.map(|(row, column)| {
                let at = models::ring_light(rows, row, column);
                lamp(at, FIRST_PLAIN_LIGHT + row, f32::from(column) * step, row.into())
            })
            .collect()
        }
    }
}

/// What the user can choose from.
pub fn lights(model: &Model) -> Option<Lights> {
    choices(&lamps(model))
}

/// The colour of each position when `light` has been showing for `ms`.
pub fn picture(model: &Model, light: &Light, ms: u64) -> Vec<Rgb> {
    let mut picture = vec![Rgb::new(0, 0, 0); model.lamps.count()];
    for lamp in lamps(model) {
        picture[usize::from(lamp.at)] = colour_of(&lamp, light, ms);
    }
    picture
}

/// A report whose first byte is its ID, as long as these devices take them.
fn report(start: &[u8]) -> Vec<u8> {
    let mut report = start.to_vec();
    report.resize(REPORT_LEN, 0);
    report
}

fn marked(colours: &[Rgb]) -> Vec<u8> {
    let colours = colours.iter().flat_map(|colour| {
        let [r, g, b] = colour.to_bytes();
        [COLOUR, r, g, b]
    });
    report(&[0].into_iter().chain(colours).collect::<Vec<_>>())
}

/// Six greens and two zeros twice, then the reds, then the blues, for twelve colours.
fn interlaced(picture: &[Rgb]) -> Vec<u8> {
    let mut bytes = vec![0; CORE_LEN];
    for (index, colour) in picture.iter().enumerate() {
        let at = index / 12 * 48 + index / 6 % 2 * 8 + index % 6;
        let [r, g, b] = colour.to_bytes();
        for (shift, part) in [(0, g), (16, r), (32, b)] {
            bytes[at + shift] = part;
        }
    }
    bytes
}

/// The reports that show a picture, in order.
fn reports(model: &Model, picture: &[Rgb]) -> Vec<Vec<u8>> {
    let start = |at: usize, value: u8| {
        let mut start = report(&[0, START, DIRECT]);
        start[at] = value;
        start
    };
    match model.dialect {
        Dialect::Marked => {
            let packets = picture.len().div_ceil(PER_PACKET) as u8;
            let first = start(9, packets);
            std::iter::once(first)
                .chain(picture.chunks(PER_PACKET).map(marked))
                .collect()
        }
        Dialect::Mouse => {
            let mut colour = marked(picture);
            colour[8] = 2;
            vec![start(8, 2), colour]
        }
        Dialect::Microphone => vec![marked(picture), start(9, 1)],
        Dialect::Core => {
            let bytes = interlaced(picture);
            let packet = |(number, part): (u8, &[u8])| {
                let head = [0, CORE_COLOURS, number, 0, part.len() as u8];
                report(&[&head[..], part].concat())
            };
            (0..).zip(bytes.chunks(PER_CORE_PACKET)).map(packet).collect()
        }
        Dialect::Recent { start, .. } => {
            let colours: Vec<u8> = picture.iter().flat_map(|colour| colour.to_bytes()).collect();
            let packet = |(number, part): (u8, &[u8])| report(&[&[RECENT, RECENT_COLOURS, number, 0], part].concat());
            let first = report(&[RECENT, RECENT_START, start]);
            let packets = (0..).zip(colours.chunks(3 * PER_RECENT_PACKET)).map(packet);
            std::iter::once(first).chain(packets).collect()
        }
    }
}

/// Whether Rigsapp may send this to such a device: what shows a picture, and nothing else.
fn is_allowed(dialect: Dialect, report: &[u8]) -> bool {
    match (dialect, report) {
        (Dialect::Marked | Dialect::Mouse | Dialect::Microphone, [0, START, DIRECT, rest @ ..]) => {
            // A picture is shown, its number of packets is told: nothing else has a value.
            rest.iter().filter(|byte| **byte != 0).count() == 1
        }
        (Dialect::Marked | Dialect::Mouse | Dialect::Microphone, [0, COLOUR, ..])
        | (Dialect::Core, [0, CORE_COLOURS, ..])
        | (Dialect::Recent { .. }, [RECENT, RECENT_START | RECENT_COLOURS, ..]) => true,
        _ => false,
    }
}

/// An open device that shows what it is given.
pub struct Painter<T: Transport> {
    transport: T,
    model: &'static Model,
    waits: bool,
}

impl<T: Transport> Painter<T> {
    pub fn new(transport: T, model: &'static Model) -> Self {
        Self {
            transport,
            model,
            waits: true,
        }
    }

    /// Without the pauses that only a real device needs.
    pub fn without_pauses(mut self) -> Self {
        self.waits = false;
        self
    }

    pub fn model(&self) -> &'static Model {
        self.model
    }

    pub fn show(&mut self, picture: &[Rgb]) -> Result<(), Error> {
        let answers = matches!(self.model.dialect, Dialect::Recent { answers: true, .. });
        let is_feature = self.model.dialect.by_feature();
        if answers {
            while self.transport.read(Duration::ZERO)?.is_some() {}
        }
        for report in reports(self.model, picture) {
            if !is_allowed(self.model.dialect, &report) {
                return Err(Error::Refused("this is never sent to this device".to_owned()));
            }
            if is_feature {
                self.transport.send_feature(&report)?;
            } else {
                self.transport.write(&report)?;
            }
            if answers {
                self.wait_for(&report)?;
            }
            if self.waits && self.model.dialect == Dialect::Microphone {
                thread::sleep(MICROPHONE_PAUSE);
            }
        }
        Ok(())
    }

    /// The device says that it took a report before it takes the next one.
    fn wait_for(&mut self, sent: &[u8]) -> Result<(), Error> {
        let end = Instant::now() + ANSWER;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let Some(answer) = self.transport.read(left)? else {
                return Err(Error::Timeout {
                    feature_index: sent[0],
                    function: sent[1],
                });
            };
            if answer.get(14..16) == Some(&sent[..2]) {
                return Ok(());
            }
        }
    }
}
