//! Mice of the small makers: many brands, few chips. The brands that share a chip share its
//! protocol, so there is one file per protocol here, and tables for what differs.
//!
//! These mice keep everything in their own memory and work alone with it. A protocol is reduced
//! to one thing, a [`Link`]: reading and writing the bytes at a place. Each setting is then a
//! [`Field`], which says where it is and how its bytes read; nothing else is written, and the
//! bytes around a value are written back as they were. A changed value is read again and compared.
//!
//! Every [`Link`] refuses the places it does not know before anything is sent: firmware, factory
//! reset and pairing are out of reach. Only the makers' own HID collections are opened, never the
//! mouse or keyboard ones.
//!
//! Written from the documentation of the OpenMouse project (AGPL: facts only, no code), and
//! tried on simulated mice only.

pub mod areson;
pub mod asus;
pub mod asus_headsets;
pub mod atk_nearlink;
pub mod audeze;
pub mod aula;
mod backup;
pub mod buttons;
pub mod compx;
pub mod compx_pages;
pub mod cooler_master;
pub mod cooler_master_keys;
pub mod cooler_master_mm712;
pub mod darmoshark;
mod discovery;
pub mod endgame;
pub mod endgame_ot;
pub mod epos;
pub(crate) mod field;
pub mod finalmouse;
pub mod glorious;
pub mod glorious_wireless;
pub mod gwolves;
pub mod hyperx;
pub mod incott;
pub mod infinity;
pub mod inzone;
pub mod keychron;
pub mod keychron_nordic;
pub mod ksnake;
pub mod lamps;
pub mod mchose;
pub mod mchose_a5;
pub mod mchose_v3;
pub mod microsoft;
pub mod ninjutso;
mod paged;
pub mod pulsar_xs1;
pub mod pwnage;
pub mod rapoo_vt2;
pub mod rawm;
pub mod redragon;
pub mod redragon_m690;
pub mod roccat;
pub mod roccat_kone;
pub mod soundlink;
pub mod vaxee;
pub mod wallhack;
pub mod wlmouse_4k;
pub mod zaunkoenig;

pub use backup::MemoryBackup;
pub use buttons::Buttons;
pub use discovery::{Endpoint, Family, find_endpoints, vendors};
pub use field::Field;

use crate::battery::BatteryStatus;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::options::{DeviceOption, OptionKind, OptionValue};
use crate::razer::Remap;

/// The bytes of a mouse, whatever its protocol. A place is an address or a command: only the
/// [`Link`] knows.
pub trait Link: Send {
    fn read(&mut self, place: u32, len: usize) -> Result<Vec<u8>, Error>;

    /// Several places, in this order: together when the protocol can.
    fn read_all(&mut self, places: &[(u32, usize)]) -> Result<Vec<Vec<u8>>, Error> {
        places.iter().map(|&(place, len)| self.read(place, len)).collect()
    }

    /// Writes to the permanent memory of the mouse.
    fn write(&mut self, place: u32, bytes: &[u8]) -> Result<(), Error>;

    fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        Ok(None)
    }

    /// For a mouse that takes its settings and never tells them: all that Rigsapp gave it. What
    /// it was never given reads as on a new one.
    fn given(&self) -> Option<Image> {
        None
    }

    /// What [`Link::given`] returned another time.
    fn recall(&mut self, _given: Image) {}

    /// Whether this place was never given to such a mouse, in its profile in use.
    fn is_guess(&self, _place: u32) -> bool {
        false
    }
}

/// Reads neighbours at once: the places below `end` are addresses, and `gap` bytes between two of
/// them are worth reading for nothing. The others are read one by one.
pub(crate) fn together(
    places: &[(u32, usize)],
    end: u32,
    gap: u32,
    mut read: impl FnMut(u32, usize) -> Result<Vec<u8>, Error>,
) -> Result<Vec<Vec<u8>>, Error> {
    let mut wanted: Vec<(u32, u32)> = places
        .iter()
        .filter(|(place, _)| *place < end)
        .map(|&(place, len)| (place, place + len as u32))
        .collect();
    wanted.sort_unstable();
    let mut spans: Vec<(u32, u32)> = Vec::new();
    for (start, end) in wanted {
        match spans.last_mut() {
            Some(last) if start <= last.1 + gap => last.1 = last.1.max(end),
            _ => spans.push((start, end)),
        }
    }
    let known = spans
        .into_iter()
        .map(|(start, end)| Ok((start, read(start, (end - start) as usize)?)))
        .collect::<Result<Vec<_>, Error>>()?;
    places
        .iter()
        .map(|&(place, len)| {
            let part = known.iter().find_map(|(start, bytes)| {
                let from = place.checked_sub(*start)? as usize;
                bytes.get(from..from + len)
            });
            match part {
                Some(part) => Ok(part.to_vec()),
                None => read(place, len),
            }
        })
        .collect()
}

/// The profile in use: another one changes every other setting.
pub const PROFILE: &str = "profile";
/// The pointer's speed, of a mouse without steps.
const DPI: &str = "dpi";
pub const DPI_STEPS: &str = "dpi-steps";
pub const DPI_ACTIVE: &str = "dpi-active";
pub const DPI_STEP: &str = "dpi-step-";
pub(crate) const LIGHT: &str = "light";
const DPI_COLOUR: &str = "dpi-colour-";

/// What a mouse has, and where.
#[derive(Default)]
pub struct Layout {
    pub maker: &'static str,
    pub name: String,
    /// What tells this very mouse from another of its model, when it says it.
    pub serial: Option<String>,
    pub fields: Vec<Field>,
    pub buttons: Option<Buttons>,
    pub has_battery: bool,
    /// Not every mouse of this layout has all of it: what one refuses to read is left out.
    pub probes: bool,
    /// The DPI steps are written at once with their number, which fills the new ones.
    pub steps_together: bool,
}

/// What was read at some places of the memory: to show the settings, or to give them all back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Image {
    pub pieces: Vec<(u32, Vec<u8>)>,
}

impl Image {
    fn get(&self, place: u32, len: usize) -> Option<&[u8]> {
        self.pieces
            .iter()
            .find(|(at, bytes)| *at == place && bytes.len() == len)
            .map(|(_, bytes)| bytes.as_slice())
    }
}

/// A mouse, open.
pub struct SmallMouse {
    link: Box<dyn Link>,
    layout: Layout,
}

impl SmallMouse {
    pub fn new(link: impl Link + 'static, layout: Layout) -> Self {
        Self {
            link: Box::new(link),
            layout,
        }
    }

    pub fn maker(&self) -> &'static str {
        self.layout.maker
    }

    pub fn name(&self) -> &str {
        &self.layout.name
    }

    pub fn serial(&self) -> Option<&str> {
        self.layout.serial.as_deref()
    }

    pub fn has_battery(&self) -> bool {
        self.layout.has_battery
    }

    pub fn battery(&mut self) -> Result<Option<BatteryStatus>, Error> {
        self.link.battery()
    }

    /// See [`Link::given`].
    pub fn given(&self) -> Option<Image> {
        self.link.given()
    }

    pub fn recall(&mut self, given: Image) {
        self.link.recall(given);
    }

    /// The settings shown as on a new mouse, since this one does not tell them.
    pub fn guesses(&self) -> Vec<String> {
        let fields = self.layout.fields.iter();
        fields
            .filter(|field| self.link.is_guess(field.place))
            .map(|field| field.id.clone())
            .collect()
    }

    /// Everything Rigsapp may change, as it is now: also what a backup keeps.
    pub fn read_image(&mut self) -> Result<Image, Error> {
        let mut places: Vec<(u32, usize)> = self
            .layout
            .fields
            .iter()
            .map(|field| (field.place, field.len))
            .collect();
        if let Some(buttons) = &self.layout.buttons {
            places.extend(buttons.list.iter().map(|button| (button.place, button.len)));
        }
        let mut wanted: Vec<(u32, usize)> = Vec::new();
        for place in places {
            if !wanted.contains(&place) {
                wanted.push(place);
            }
        }
        if self.layout.probes {
            let mut pieces = Vec::new();
            for (place, len) in wanted {
                match self.link.read(place, len) {
                    Ok(bytes) => pieces.push((place, bytes)),
                    Err(Error::Refused(_)) => {}
                    Err(error) => return Err(error),
                }
            }
            return Ok(Image { pieces });
        }
        let read = self.link.read_all(&wanted)?;
        Ok(Image {
            pieces: wanted.into_iter().map(|(place, _)| place).zip(read).collect(),
        })
    }

    /// The settings, as `image` holds them. One whose bytes make no sense is left out: it would
    /// show a value that is not the mouse's.
    pub fn options(&self, image: &Image) -> Vec<DeviceOption> {
        let options: Vec<DeviceOption> = self
            .layout
            .fields
            .iter()
            .filter_map(|field| {
                let value = field.value(image.get(field.place, field.len)?)?;
                let option = DeviceOption::new(field.id.clone(), field.kind.clone(), value);
                // The only light of the mouse.
                Some(if field.id == LIGHT {
                    option.with_detail(1)
                } else {
                    option
                })
            })
            .collect();
        let steps = number_of(&options, DPI_STEPS);
        options
            .into_iter()
            .filter(|option| match (step_of(&option.id), steps) {
                (Some(step), Some(steps)) => step <= steps,
                _ => true,
            })
            .map(|mut option| {
                // Only the steps in use can be chosen.
                if option.id == DPI_ACTIVE
                    && let (OptionKind::Choice(values), Some(steps)) = (&mut option.kind, steps)
                {
                    values.retain(|value| *value <= steps);
                }
                option
            })
            .collect()
    }

    /// The buttons and what they do; `None`: something Rigsapp does not know, left as it is.
    pub fn jobs(&self, image: &Image) -> Vec<(u8, Option<Remap>)> {
        let Some(buttons) = &self.layout.buttons else {
            return Vec::new();
        };
        buttons
            .list
            .iter()
            .filter_map(|button| {
                let bytes = image.get(button.place, button.len)?;
                Some((button.role, (buttons.decode)(&bytes[button.at..])))
            })
            .collect()
    }

    pub fn can_do(&self, job: Remap) -> bool {
        let buttons = self.layout.buttons.as_ref();
        buttons.is_some_and(|buttons| (buttons.encode)(job).is_some())
    }

    /// What a button does when it is new.
    pub fn own_job(&self, role: u8) -> Option<Remap> {
        let buttons = self.layout.buttons.as_ref()?;
        buttons
            .list
            .iter()
            .find(|button| button.role == role)
            .map(|button| button.own)
    }

    /// Changes one setting, for good, and returns it as the mouse now has it.
    pub fn set_option(&mut self, id: &str, value: OptionValue) -> Result<DeviceOption, Error> {
        let index = self
            .layout
            .fields
            .iter()
            .position(|field| field.id == id)
            .ok_or_else(|| Error::Refused(format!("this device has no setting \"{id}\"")))?;
        let wanted = {
            let field = &self.layout.fields[index];
            DeviceOption::new(id, field.kind.clone(), value)
        };
        if !wanted.accepts(value) {
            return Err(Error::Refused(format!(
                "the device does not take {value:?} for \"{id}\""
            )));
        }
        let steps = self.current(DPI_STEPS)?.and_then(OptionValue::number);
        if id == DPI_ACTIVE && steps.is_some() && value.number() > steps {
            return Err(Error::Refused("this DPI step is not in use".to_owned()));
        }
        if id == DPI_STEPS {
            self.prepare_steps(value)?;
        }
        let value = self.write_field(index, value)?;
        Ok(DeviceOption { value, ..wanted })
    }

    fn current(&mut self, id: &str) -> Result<Option<OptionValue>, Error> {
        let Some(field) = self.layout.fields.iter().find(|field| field.id == id) else {
            return Ok(None);
        };
        match self.link.read(field.place, field.len) {
            Ok(bytes) => Ok(field.value(&bytes)),
            Err(Error::Refused(_)) if self.layout.probes => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Returns the value the mouse now has: the nearest it can.
    fn write_field(&mut self, index: usize, value: OptionValue) -> Result<OptionValue, Error> {
        let Self { link, layout } = self;
        let field = &layout.fields[index];
        let before = link.read(field.place, field.len)?;
        let mut after = before.clone();
        field.put(&mut after, value)?;
        let value = field.value(&after).unwrap_or(value);
        if field.value(&before) == Some(value) && !link.is_guess(field.place) {
            return Ok(value);
        }
        link.write(field.place, &after)?;
        let now = link.read(field.place, field.len)?;
        match field.value(&now) {
            Some(now) if now == value => Ok(value),
            now => Err(Error::Refused(format!(
                "the device keeps {now:?} for \"{}\" instead of {value:?}",
                field.id
            ))),
        }
    }

    /// A step that comes into use has a value first, and the one in use stays one of them.
    fn prepare_steps(&mut self, value: OptionValue) -> Result<(), Error> {
        let (Some(before), Some(wanted)) = (self.current(DPI_STEPS)?.and_then(OptionValue::number), value.number())
        else {
            return Ok(());
        };
        let active = self.current(DPI_ACTIVE)?.and_then(OptionValue::number);
        if active.is_some_and(|active| active > wanted) {
            self.set_option(DPI_ACTIVE, 1.into())?;
        }
        if self.layout.steps_together {
            return Ok(());
        }
        let mut last = self.current(&format!("{DPI_STEP}{before}"))?;
        for step in before + 1..=wanted {
            let id = format!("{DPI_STEP}{step}");
            let Some(index) = self.layout.fields.iter().position(|field| field.id == id) else {
                continue;
            };
            let now = self.current(&id)?;
            let fits = |value: OptionValue| {
                DeviceOption::new(id.clone(), self.layout.fields[index].kind.clone(), value).accepts(value)
            };
            match (now, last) {
                (Some(now), _) if fits(now) => last = Some(now),
                (_, Some(last)) => {
                    self.write_field(index, last)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Gives a button another job, for good, or its own (`None`).
    pub fn remap(&mut self, role: u8, to: Option<Remap>) -> Result<(), Error> {
        let image = self.read_image()?;
        let jobs = self.jobs(&image);
        let Self { link, layout } = self;
        let none = || Error::Refused("this device has no such button".to_owned());
        let buttons = layout.buttons.as_ref().ok_or_else(none)?;
        let button = buttons
            .list
            .iter()
            .find(|button| button.role == role)
            .ok_or_else(none)?;
        let to = to.unwrap_or(button.own);
        let other_left = jobs
            .iter()
            .any(|&(other, job)| other != role && job == Some(Remap::Mouse(1)));
        if to != Remap::Mouse(1) && !other_left {
            return Err(Error::Refused("one button must keep the left click".to_owned()));
        }
        let record = (buttons.encode)(to)
            .ok_or_else(|| Error::Refused("this device cannot do that with a button".to_owned()))?;
        let mut bytes = link.read(button.place, button.len)?;
        let there = bytes
            .get_mut(button.at..button.at + record.len())
            .ok_or(Error::Malformed("a button's record is too short"))?;
        if there == record {
            return Ok(());
        }
        there.copy_from_slice(&record);
        link.write(button.place, &bytes)?;
        let now = link.read(button.place, button.len)?;
        // The nearest it can: some do not tell the left Ctrl from the right one.
        if (buttons.decode)(&now[button.at..]) != (buttons.decode)(&record) {
            return Err(Error::NotKept(
                "the device did not keep the button's new job".to_owned(),
            ));
        }
        Ok(())
    }

    /// Writes back what differs from `image`; returns how many pieces did.
    pub fn put_back(&mut self, image: &Image) -> Result<usize, Error> {
        let known = self.read_image()?;
        let same_shape = known.pieces.len() == image.pieces.len()
            && known
                .pieces
                .iter()
                .all(|(place, bytes)| image.get(*place, bytes.len()).is_some());
        if !same_shape {
            return Err(Error::Refused("this backup is not from this model".to_owned()));
        }
        let mut changed = 0;
        // The profile first: the rest belongs to it.
        for (place, bytes) in &image.pieces {
            if self.link.read(*place, bytes.len())? == *bytes {
                continue;
            }
            self.link.write(*place, bytes)?;
            if self.link.read(*place, bytes.len())? != *bytes {
                return Err(Error::NotKept("the device did not keep what was put back".to_owned()));
            }
            changed += 1;
        }
        Ok(changed)
    }
}

/// A place Rigsapp does not know in this device: nothing is asked of it, nothing is written there.
fn unknown_place() -> Error {
    Error::Refused("not a place Rigsapp knows in this device".to_owned())
}

/// The number of a DPI step's setting.
fn step_of(id: &str) -> Option<i32> {
    id.strip_prefix(DPI_STEP)
        .or_else(|| id.strip_prefix(DPI_COLOUR))?
        .parse()
        .ok()
}

fn number_of(options: &[DeviceOption], id: &str) -> Option<i32> {
    options.iter().find(|option| option.id == id)?.value.number()
}

/// Whether the mouse only does not answer: asleep, switched off or out of range.
pub fn is_silence(error: &Error) -> bool {
    matches!(error, Error::Timeout { .. })
}

pub(crate) fn silence() -> Error {
    Error::Timeout {
        feature_index: 0,
        function: 0,
    }
}

#[cfg(test)]
mod tests;
