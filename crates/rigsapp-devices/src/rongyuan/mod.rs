//! Mice of the RongYuan platform (Attack Shark X3 Pro: `rigsapp_hid::rongyuan_mouse`): finding
//! them, and changing what they keep.
//!
//! Their USB IDs do not name the model: each mouse or receiver of the platform is asked what it
//! is, and the number that comes back is looked for in the device base (`runtime_ids`). One
//! that is not in the base is asked nothing more. A mouse asleep does not answer: what was
//! behind each receiver is kept in `%APPDATA%\Rigsapp\receivers.txt`, so that it stays listed.
//!
//! Every change is permanent (the mouse keeps all it is given): written through
//! [`Safeguards`], as any other mouse's.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_core::log;
use rigsapp_core::macros::Macro;
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::listing::{HidList, Wanted};
pub use rigsapp_hid::rongyuan_mouse::config::{MAX_DEBOUNCE, MAX_DELAY};
use rigsapp_hid::rongyuan_mouse::{self as protocol, macros as stored_macros};
pub use rigsapp_hid::rongyuan_mouse::{
    Action, Backup, BlockEndpoint, BlockMouse, Config, Delay, Link, MAX_STAGES, Model, RATES, Stage, VENDOR,
};
use rigsapp_hid::{Transport, color::Rgb};

use crate::battery::ask::{Answer, ask};
use crate::battery::{Sample, Via};
use crate::inventory::instance;
use crate::safeguards::{BackupFile, Safeguards};
use crate::{Error, backups};

mod macros;
pub mod report;

pub use macros::decode as decode_macro;

/// What the buttons do on a new mouse, by place: from documentation.
pub const DEFAULT_ACTIONS: [Action; 6] = [
    Action([1, 0, 0xF0, 0]),
    Action([1, 0, 0xF1, 0]),
    Action([1, 0, 0xF2, 0]),
    Action([1, 0, 0xF3, 0]),
    Action([1, 0, 0xF4, 0]),
    Action::DPI_CYCLE,
];

/// What a button of this mouse does when new: some have back and forward the other way round.
pub fn default_action(spec: &DeviceSpec, slot: usize) -> Option<Action> {
    let id = &spec.buttons.iter().find(|button| usize::from(button.index) == slot)?.id;
    let usual = ["left", "right", "middle", "back", "forward", "dpi"]
        .iter()
        .position(|one| one == id)?;
    DEFAULT_ACTIONS.get(usual).copied()
}

/// A mouse of the base, and where it is reached.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub spec: DeviceSpec,
    pub endpoint: BlockEndpoint,
    /// It answered just now.
    pub awake: bool,
}

/// A mouse, open.
pub struct OpenBlockMouse {
    pub spec: DeviceSpec,
    pub model: Model,
    pub mouse: BlockMouse<HidTransport>,
    /// Opaque key of the USB device it is reached through.
    pub unit: String,
}

fn unit(endpoint: &BlockEndpoint) -> String {
    instance(&format!("{VENDOR:04X}:{:04X}", endpoint.product_id), &endpoint.instance)
}

impl Place {
    /// The USB device's key in the inventory: never a path.
    pub fn instance(&self) -> String {
        unit(&self.endpoint)
    }

    pub fn behind_receiver(&self) -> bool {
        self.endpoint.link == Link::Receiver
    }

    /// Of its receiver or of its cable: "3151:503D".
    pub fn usb_id(&self) -> String {
        format!("{VENDOR:04X}:{:04X}", self.endpoint.product_id)
    }

    /// Opens it; what it is is asked again, as another mouse may be there now.
    pub fn open(self) -> Result<OpenBlockMouse, Error> {
        let mut mouse = self.endpoint.open()?;
        let model = check(mouse.identify(), &self.spec)?;
        Ok(OpenBlockMouse {
            unit: self.instance(),
            spec: self.spec,
            model,
            mouse,
        })
    }
}

fn check(model: Result<Model, protocol::Error>, spec: &DeviceSpec) -> Result<Model, Error> {
    match model {
        Ok(model) if spec.runtime_ids.contains(&model.id) => Ok(model),
        Ok(_) | Err(protocol::Error::UnknownModel(_)) => Err(format!("the {} is no longer there", spec.name).into()),
        Err(error) => Err(error.into()),
    }
}

/// Which model was last seen behind each receiver, by [`unit`].
type Seen = BTreeMap<String, u32>;

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

fn seen_file() -> Option<PathBuf> {
    Some(
        Path::new(&rigsapp_core::user_folders::var("APPDATA")?)
            .join("Rigsapp")
            .join("receivers.txt"),
    )
}

fn parse_seen(text: &str) -> Seen {
    text.lines()
        .filter_map(|line| line.split_once(' '))
        .filter_map(|(unit, id)| Some((unit.to_owned(), id.trim().parse().ok()?)))
        .collect()
}

/// `change` on what is remembered, kept in the file if it changed anything.
fn seen(change: impl FnOnce(&mut Seen)) -> Seen {
    let mut kept = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = kept.get_or_insert_with(|| {
        let text = seen_file().and_then(|file| fs::read_to_string(file).ok());
        parse_seen(&text.unwrap_or_default())
    });
    let before = kept.clone();
    change(kept);
    if *kept != before
        && let Some(file) = seen_file()
    {
        let text: String = kept.iter().map(|(unit, id)| format!("{unit} {id}\n")).collect();
        // Lost, a mouse asleep is only not listed until it wakes up.
        let _ = file.parent().map(fs::create_dir_all);
        let _ = fs::write(file, text);
    }
    kept.clone()
}

/// The mice of the base plugged in or behind a receiver, those asleep included when they were
/// seen awake once. One reached both ways is given by its cable.
pub fn find(db: &DeviceDb) -> Result<Vec<Place>, Error> {
    let list = HidList::of([Wanted::vendor(VENDOR)])?;
    let mut places = Vec::new();
    for endpoint in protocol::find_endpoints(&list) {
        let answer = endpoint.open().and_then(|mut mouse| mouse.identify());
        let heard = answer.as_ref().map(|model| model.id).map_err(ToString::to_string);
        let (key, product) = (unit(&endpoint), endpoint.product_id);
        let found = place(db, endpoint, answer);
        match (&found, heard) {
            (Some(place), Ok(model)) => {
                let by = if place.behind_receiver() { "receiver" } else { "cable" };
                note(key, product, format!("{}, model {model}, by its {by}", place.spec.name));
            }
            // Asleep: what was said of it holds.
            (Some(_), Err(_)) => {}
            (None, heard) => {
                let reason = heard.map_or_else(|trouble| trouble, |_| "its model has no file here".to_owned());
                note(key, product, format!("no mouse known here ({reason})"));
            }
        }
        places.extend(found);
    }
    Ok(one_each(places))
}

/// What the log last said of each endpoint, by [`unit`].
static NOTED: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// Says in the log what is at an endpoint, or why no mouse of the base is: once each time that
/// changes.
fn note(unit: String, product: u16, what: String) -> bool {
    let mut said = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
    if said.get(&unit) == Some(&what) {
        return false;
    }
    log::line(format_args!("{VENDOR:04X}:{product:04X}: {what}."));
    said.insert(unit, what);
    true
}

/// What is at `endpoint`, from what it answered.
fn place(db: &DeviceDb, endpoint: BlockEndpoint, answer: Result<Model, protocol::Error>) -> Option<Place> {
    let unit = unit(&endpoint);
    let (id, awake) = match answer {
        Ok(model) => {
            if endpoint.link == Link::Receiver {
                seen(|seen| {
                    seen.insert(unit, model.id);
                });
            }
            (model.id, true)
        }
        // Another mouse was paired to this receiver.
        Err(protocol::Error::UnknownModel(_)) => {
            seen(|seen| {
                seen.remove(&unit);
            });
            return None;
        }
        Err(_) => (*seen(|_| {}).get(&unit)?, false),
    };
    Some(Place {
        spec: db.find_runtime(id)?.clone(),
        endpoint,
        awake,
    })
}

/// One place for each model: by its cable, else where it answers. Two that answer are both
/// kept: they are two mice.
fn one_each(places: Vec<Place>) -> Vec<Place> {
    let rank = |place: &Place| (place.awake, !place.behind_receiver());
    let mut kept: Vec<Place> = Vec::new();
    for place in places {
        match kept.iter_mut().find(|other| other.spec.id == place.spec.id) {
            Some(other) if other.awake && place.awake && other.behind_receiver() == place.behind_receiver() => {
                kept.push(place);
            }
            Some(other) => {
                if rank(&place) > rank(other) {
                    *other = place;
                }
            }
            None => kept.push(place),
        }
    }
    kept
}

/// The one mouse of this model; `None`: nowhere.
pub fn locate(db: &DeviceDb, spec: &DeviceSpec) -> Result<Option<Place>, Error> {
    let mut found = find(db)?;
    found.retain(|place| place.spec.id == spec.id);
    if found.len() > 1 {
        return Err(format!("ambiguous device {}: several are plugged in, leave one", spec.id).into());
    }
    Ok(found.pop())
}

pub fn open_mouse(db: &DeviceDb, spec: &DeviceSpec) -> Result<OpenBlockMouse, Error> {
    locate(db, spec)?
        .ok_or_else(|| Error::Message(format!("no device \"{}\" is plugged in", spec.id)))?
        .open()
}

/// Whether these collections are a receiver of the platform (`Some(true)`) or a mouse by its
/// cable (`Some(false)`).
pub fn is_receiver(group: &HidList) -> Option<bool> {
    protocol::find_endpoints(group)
        .first()
        .map(|endpoint| endpoint.link == Link::Receiver)
}

/// The battery of the mice of the base behind a receiver. The receiver is asked: the mouse is
/// not woken up. By its cable, no command that says the level is known.
pub fn batteries() -> Vec<Sample> {
    let (Ok(db), Ok(list)) = (DeviceDb::builtin(), HidList::of([Wanted::vendor(VENDOR)])) else {
        return Vec::new();
    };
    protocol::find_endpoints(&list)
        .into_iter()
        .filter(|endpoint| endpoint.link == Link::Receiver)
        .filter_map(|endpoint| {
            let read = || {
                let mut mouse = endpoint.open()?;
                let relay = mouse.relay()?;
                Ok::<_, protocol::Error>(Some((mouse, relay)))
            };
            let is_silence = |error: &protocol::Error| matches!(error, protocol::Error::NoAnswer(..));
            let answer = ask(&endpoint.path, "a mouse behind its receiver", is_silence, read)?;
            let known = seen(|_| {}).get(&unit(&endpoint)).copied();
            // Asked once: afterwards, the receiver's word is enough.
            let (id, relay) = match (known, answer) {
                (Some(id), Answer::Told((_, relay))) => (id, Some(relay)),
                (Some(id), Answer::Silent) => (id, None),
                (None, Answer::Told((mut mouse, relay))) if relay.online => {
                    let answer = mouse.identify();
                    place(&db, endpoint.clone(), answer)?;
                    (*seen(|_| {}).get(&unit(&endpoint))?, Some(relay))
                }
                (None, _) => return None,
            };
            Some(Sample {
                key: instance("rongyuan", &endpoint.instance),
                name: db.find_runtime(id)?.name.clone(),
                status: relay.and_then(|relay| relay.battery).map(Sample::percent),
                via: Via::Rongyuan,
                connected: relay.is_some_and(|relay| relay.online),
                product_id: None,
            })
        })
        .collect()
}

/// A change to the profile in use. Each sets a value: made twice, it changes nothing more.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// One stage's DPI, or one more stage (the first unused).
    Dpi {
        slot: usize,
        dpi: u16,
    },
    /// All the stages, and the one in use.
    Stages {
        stages: Vec<Stage>,
        active: usize,
    },
    /// The colour the mouse shows for a stage.
    StageColour {
        slot: usize,
        colour: Rgb,
    },
    ActiveStage(usize),
    /// In Hz.
    Rate(u16),
    /// In ms.
    Debounce(u8),
    /// In mm.
    /// In tenths of a millimetre.
    LiftOff(u8),
    Snapping(bool),
    Ripple(bool),
    MotionSync(bool),
    Delay {
        delay: Delay,
        seconds: u16,
    },
    Button {
        slot: usize,
        action: Action,
    },
    /// The settings of this profile as they were ("undo my changes", a backup).
    Restore(Box<Config>),
}

impl fmt::Display for Edit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dpi { slot, dpi } => write!(f, "DPI stage {}: {dpi}", slot + 1),
            Self::Stages { stages, active } => write!(f, "{} DPI stages, {} in use", stages.len(), active + 1),
            Self::StageColour { slot, colour } => write!(f, "DPI stage {}: colour {colour}", slot + 1),
            Self::ActiveStage(slot) => write!(f, "DPI stage {} in use", slot + 1),
            Self::Rate(hertz) => write!(f, "{hertz} Hz"),
            Self::Debounce(ms) => write!(f, "click delay {ms} ms"),
            Self::LiftOff(tenths) => write!(f, "lift-off {}.{} mm", tenths / 10, tenths % 10),
            Self::Snapping(on) => write!(f, "angle snapping {on}"),
            Self::Ripple(on) => write!(f, "ripple control {on}"),
            Self::MotionSync(on) => write!(f, "motion sync {on}"),
            Self::Delay { delay, seconds } => write!(f, "{delay:?} after {seconds} s"),
            Self::Button { slot, action } => write!(f, "button {}: {:02X?}", slot + 1, action.0),
            Self::Restore(_) => f.write_str("the settings as they were"),
        }
    }
}

const LEFT: u8 = 0;

impl Edit {
    /// The change that removes a stage; the one in use keeps its DPI, or the next takes over.
    pub fn removing_stage(config: &Config, slot: usize) -> Result<Self, Error> {
        let mut stages = config.stages();
        if slot >= stages.len() || stages.len() == 1 {
            return Err("this DPI stage cannot be removed".into());
        }
        stages.remove(slot);
        let active = config.active_stage();
        let active = if active > slot { active - 1 } else { active };
        Ok(Self::Stages {
            active: active.min(stages.len() - 1),
            stages,
        })
    }

    /// The colour a new stage gets: the one the mouse has kept for it, unless it is off.
    fn new_colour(config: &Config, slot: usize) -> Rgb {
        let kept = config.stage_colour(slot).filter(|colour| *colour != Rgb::BLACK);
        kept.unwrap_or(Rgb::new(255, 255, 255))
    }

    /// Makes the change on `config`, or says why this mouse would not take it.
    pub fn apply(&self, config: &mut Config, model: &Model) -> Result<(), Error> {
        let check = |dpi: u16| {
            if (model.min_dpi..=model.max_dpi).contains(&dpi) && dpi % model.dpi_step == 0 {
                Ok(())
            } else {
                Err(Error::Message(format!(
                    "{dpi} DPI is not {} to {} in steps of {}",
                    model.min_dpi, model.max_dpi, model.dpi_step
                )))
            }
        };
        let mut stages = config.stages();
        let mut active = config.active_stage();
        match self {
            Self::Dpi { slot, dpi } => {
                check(*dpi)?;
                if *slot == stages.len() {
                    stages.push(Stage::new(*dpi, Self::new_colour(config, *slot)));
                } else {
                    let stage = stages.get_mut(*slot).ok_or("there is no such DPI stage")?;
                    if stage.dpi != *dpi {
                        stage.dpi = *dpi;
                        stage.vertical = None;
                    }
                }
                config.set_stages(&stages, active)?;
            }
            Self::Stages { stages, active } => {
                stages.iter().try_for_each(|stage| check(stage.dpi))?;
                config.set_stages(stages, *active)?;
            }
            Self::StageColour { slot, colour } => {
                stages.get_mut(*slot).ok_or("there is no such DPI stage")?.colour = *colour;
                config.set_stages(&stages, active)?;
            }
            Self::ActiveStage(slot) => {
                active = *slot;
                config.set_stages(&stages, active)?;
            }
            Self::Rate(hertz) => config.set_rate(*hertz)?,
            Self::Debounce(ms) => config.set_debounce(*ms)?,
            Self::LiftOff(tenths) => config.set_lift_off(*tenths)?,
            Self::Snapping(on) => config.set_snapping(*on),
            Self::Ripple(on) => config.set_ripple(*on),
            Self::MotionSync(on) => config.set_motion_sync(*on)?,
            Self::Delay { delay, seconds } => config.set_delay(*delay, *seconds)?,
            Self::Button { slot, action } => {
                let left = |config: &Config| {
                    let mut actions = config.actions().iter();
                    actions.any(|action| action.mouse_button() == Some(LEFT))
                };
                let had_left = left(config);
                let mut changed = config.clone();
                changed.set_action(*slot, *action)?;
                if had_left && !left(&changed) {
                    return Err("no button would be the left click any more: give it to another one first".into());
                }
                *config = changed;
            }
            Self::Restore(other) => config.take_settings(other),
        }
        Ok(())
    }
}

/// Everything the page shows of a mouse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockState {
    pub model: Model,
    /// See [`OpenBlockMouse::unit`].
    pub unit: String,
    pub config: Config,
    /// The macros its buttons play, by place.
    pub macros: Vec<(u8, Vec<u8>)>,
}

impl BlockState {
    pub fn read<T: Transport>(mouse: &mut BlockMouse<T>, unit: &str) -> Result<Self, Error> {
        let model = mouse.identify()?;
        let config = mouse.read()?;
        let mut macros = Vec::new();
        for index in config.actions().iter().filter_map(|action| action.macro_index()) {
            if macros.iter().all(|(known, _)| *known != index) {
                macros.push((index, mouse.read_macro(index)?));
            }
        }
        Ok(Self {
            model,
            unit: unit.to_owned(),
            config,
            macros,
        })
    }

    /// What this button's macro does, without a name.
    pub fn macro_of(&self, action: Action) -> Option<Macro> {
        let index = action.macro_index()?;
        let (_, bytes) = self.macros.iter().find(|(known, _)| *known == index)?;
        macros::decode(bytes, action.0[1])
    }
}

/// A mouse to write to.
pub struct Target<'a, T> {
    pub mouse: &'a mut BlockMouse<T>,
    pub spec: &'a DeviceSpec,
    pub unit: &'a str,
}

/// Makes `edits` on profile `profile` (from 0), which must be the one in use. `None`: the mouse
/// already had them.
pub fn write<T: Transport>(
    target: &mut Target<'_, T>,
    safeguards: &mut Safeguards,
    profile: u8,
    edits: &[Edit],
) -> Result<Option<BackupFile>, Error> {
    safeguards.refuse_if_vendor_app_runs(target.spec.vendor_id)?;
    let _lock = safeguards.lock()?;
    let model = target.mouse.identify()?;
    let before = target.mouse.read()?;
    if before.profile() != profile {
        return Err(format!("the mouse is no longer on its profile {}", profile + 1).into());
    }
    let mut after = before.clone();
    for edit in edits {
        edit.apply(&mut after, &model)?;
    }
    if after == before {
        return Ok(None);
    }
    let (file, backup) = safeguards.block_mouse_backup(target.mouse, target.spec, target.unit)?;
    target.mouse.write(&before, &after, &backup)?;
    Ok(Some(file))
}

/// Writes the user's macro in the mouse and has the button in place `slot` play it. `keep`:
/// macros other settings play, which must stay ("undo my changes").
pub fn assign_macro<T: Transport>(
    target: &mut Target<'_, T>,
    safeguards: &mut Safeguards,
    slot: usize,
    one: &Macro,
    keep: &[u8],
) -> Result<BackupFile, Error> {
    let bytes = macros::encode(one)?;
    safeguards.refuse_if_vendor_app_runs(target.spec.vendor_id)?;
    let _lock = safeguards.lock()?;
    let model = target.mouse.identify()?;
    let before = target.mouse.read()?;
    let (file, backup) = safeguards.block_mouse_backup(target.mouse, target.spec, target.unit)?;
    let mut taken = target.mouse.macros_played()?;
    taken.extend_from_slice(keep);
    let place = free_place(target.mouse, &taken, &bytes)?;
    // The button first on a copy: a refusal must not leave a macro behind.
    let mut after = before.clone();
    let action = Action::play_macro(place, macros::mode(one.play));
    Edit::Button { slot, action }.apply(&mut after, &model)?;
    target.mouse.write_macro(place, &bytes, &backup)?;
    target.mouse.write(&before, &after, &backup)?;
    Ok(file)
}

/// Where to put a macro: where it already is, else an empty place, else one no button plays.
fn free_place<T: Transport>(mouse: &mut BlockMouse<T>, taken: &[u8], bytes: &[u8]) -> Result<u8, Error> {
    let mut unused = None;
    for place in 0..stored_macros::PLACES {
        let stored = mouse.read_macro(place)?;
        let end = stored_macros::end(&stored).unwrap_or(stored.len());
        if stored[..end] == *bytes {
            return Ok(place);
        }
        if !taken.contains(&place) {
            if stored.iter().all(|byte| matches!(byte, 0 | 0xFF)) {
                return Ok(place);
            }
            unused = unused.or(Some(place));
        }
    }
    unused.ok_or_else(|| "no place is left for a macro in the mouse".into())
}

/// Puts another of the mouse's profiles in use (from 0). `false`: it already was.
pub fn use_profile<T: Transport>(
    target: &mut Target<'_, T>,
    safeguards: &mut Safeguards,
    profile: u8,
) -> Result<bool, Error> {
    let _lock = safeguards.lock()?;
    target.mouse.identify()?;
    if target.mouse.profile()? == profile {
        return Ok(false);
    }
    target.mouse.use_profile(profile)?;
    Ok(true)
}

/// Puts the profile that was in use back as the backup has it, and the macros. A backup of what
/// the mouse has now is taken before.
pub fn restore<T: Transport>(
    target: &mut Target<'_, T>,
    safeguards: &mut Safeguards,
    backup: &Backup,
) -> Result<PathBuf, Error> {
    safeguards.refuse_if_vendor_app_runs(target.spec.vendor_id)?;
    let _lock = safeguards.lock()?;
    let model = target.mouse.identify()?;
    let same_mouse = target.spec.runtime_ids.contains(&backup.model().id);
    if model.dialect != backup.dialect() || !same_mouse {
        return Err("this backup is of another mouse, or of the other version of this one".into());
    }
    let config = backup.config()?;
    let (path, now) = backups::take_block_mouse_backup(target.mouse, target.spec, safeguards.backup_dir())?;
    if target.mouse.profile()? != backup.profile() {
        target.mouse.use_profile(backup.profile())?;
    }
    for (place, bytes) in backup.macros() {
        let end = stored_macros::end(bytes).ok_or("a macro of this backup is damaged")?;
        target.mouse.write_macro(*place, &bytes[..end], &now)?;
    }
    let before = target.mouse.read()?;
    target.mouse.write(&before, &config, &now)?;
    Ok(path)
}

#[cfg(test)]
mod tests;
