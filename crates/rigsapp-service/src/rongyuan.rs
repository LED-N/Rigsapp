//! The mouse page for a mouse of the RongYuan platform (Attack Shark X3 Pro): what
//! [`crate::mouse::Mice`] does for the others, which hands it these.
//!
//! Simpler, as the mouse is: it keeps every setting it is given, so nothing is only shown in
//! RAM; only the settings of the profile in use can be read, so that is the one on the page,
//! and choosing another puts it in use. It says nothing by itself over USB: what its own
//! buttons changed is seen when the page is read again.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use rigsapp_core::actions::{Library, Trigger};
use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_core::macros::Macro;
use rigsapp_devices::open::{self, Opened};
use rigsapp_devices::rongyuan::{
    self as mouse, Action, BlockState, Config, Delay, Edit, MAX_STAGES, Model, OpenBlockMouse, Target,
};
use rigsapp_devices::safeguards::{BackupFile, Safeguards};
use rigsapp_hid::color::Rgb;
use rigsapp_ipc::protocol::{
    ButtonAction, DpiRange, MouseButton, MouseDetails, MouseEdit, MouseTuning, OnboardProfile, ReplyBody, SleepDelay,
};

use crate::app::{Notice, Wake};
use crate::devices::DeviceQueue;
use crate::log;
use crate::mouse::{Answer, Asker, button_slot, error, position, reply};
use crate::profiles::Reply;
use crate::words::pick;

const FUNCTIONS: [(&str, Action); 3] = [
    ("dpi-cycle", Action::DPI_CYCLE),
    ("dpi-up", Action::DPI_UP),
    ("profile-cycle", Action::PROFILE_CYCLE),
];

/// The delays as the local channel names them.
const DELAYS: [(&str, Delay); 4] = [
    ("radio", Delay::Radio),
    ("radio-deep", Delay::RadioOff),
    ("bluetooth", Delay::Bluetooth),
    ("bluetooth-deep", Delay::BluetoothOff),
];

struct Known {
    spec: DeviceSpec,
    /// As last read.
    state: BlockState,
    /// Changes not handed to the devices' thread yet.
    pending: Vec<Edit>,
    /// Changes handed to it, until its last write ends.
    writing: Vec<Edit>,
    writes: usize,
    /// The profile in use as the page shows it: as read, with the changes above made on it.
    ahead: Config,
    /// "Undo my changes" goes back to these, by profile: as each was when first shown.
    marks: BTreeMap<u8, Config>,
    marking: bool,
    /// Why the last write failed, until another change or a write that succeeds.
    not_written: Option<String>,
}

impl Known {
    fn new(spec: DeviceSpec, state: BlockState) -> Self {
        Self {
            ahead: state.config.clone(),
            spec,
            state,
            pending: Vec::new(),
            writing: Vec::new(),
            writes: 0,
            marks: BTreeMap::new(),
            marking: false,
            not_written: None,
        }
    }

    fn update(&mut self, state: BlockState) {
        let other_mouse = state.unit != self.state.unit || state.model != self.state.model;
        if other_mouse {
            self.marks.clear();
            self.not_written = None;
        }
        // Made for what the page showed then.
        if (other_mouse || state.config.profile() != self.state.config.profile()) && !self.pending.is_empty() {
            log::line(format_args!(
                "Mouse {}: it is no longer the same mouse or profile: changes not written yet are dropped.",
                self.spec.id
            ));
            self.pending.clear();
        }
        self.state = state;
        self.recompute();
    }

    fn recompute(&mut self) {
        self.ahead = self.state.config.clone();
        for edit in self.writing.iter().chain(&self.pending) {
            if let Err(error) = edit.apply(&mut self.ahead, &self.state.model) {
                log::line(format_args!(
                    "Mouse {}: a change no longer applies ({edit}: {error}).",
                    self.spec.id
                ));
            }
        }
        if self.marking {
            let profile = self.ahead.profile();
            self.marks.entry(profile).or_insert_with(|| self.ahead.clone());
        }
    }

    /// The profile as marked, if the page shows another.
    fn undo(&self) -> Option<Edit> {
        let marked = self.marks.get(&self.ahead.profile())?;
        let edit = Edit::Restore(Box::new(marked.clone()));
        let mut undone = self.ahead.clone();
        edit.apply(&mut undone, &self.state.model).ok()?;
        (undone != self.ahead).then_some(edit)
    }
}

/// Done on the mouse right away.
enum Change {
    UseProfile(u8),
    Macro {
        slot: usize,
        one: Box<Macro>,
        /// Macros the marks play.
        keep: Vec<u8>,
    },
}

enum Finished {
    Read {
        asker: Asker,
        device: String,
        result: Result<BlockState, String>,
    },
    Changed {
        asker: Asker,
        device: String,
        done: Result<String, String>,
        read: Result<BlockState, String>,
    },
    Written {
        device: String,
        written: Result<Option<BackupFile>, String>,
        read: Result<BlockState, String>,
    },
}

pub struct Blocks {
    queue: DeviceQueue,
    wake: Wake,
    done: Sender<Finished>,
    finished: Receiver<Finished>,
    safeguards: Option<Arc<Mutex<Safeguards>>>,
    mice: BTreeMap<String, Known>,
    revision: u64,
    /// The last reading failed (the mouse sleeps): worth reading again when one is back.
    unread: bool,
}

impl Blocks {
    pub fn new(queue: DeviceQueue, wake: Wake, safeguards: Option<Arc<Mutex<Safeguards>>>) -> Self {
        let (done, finished) = mpsc::channel();
        Self {
            queue,
            wake,
            done,
            finished,
            safeguards,
            mice: BTreeMap::new(),
            revision: 0,
            unread: false,
        }
    }

    /// A device was plugged in, or a wireless one woke up: whoever shows a mouse that did not
    /// answer reads it again.
    pub fn back(&mut self) {
        self.revision += u64::from(std::mem::take(&mut self.unread));
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn send(&self, job: impl FnOnce() -> Finished + Send + 'static) {
        let (done, wake) = (self.done.clone(), Arc::clone(&self.wake));
        self.queue.run(move || {
            if done.send(job()).is_ok() {
                wake();
            }
        });
    }

    pub fn read(&self, asker: Asker, spec: &DeviceSpec) -> Answer {
        let device = spec.id.clone();
        self.send(move || Finished::Read {
            result: with_mouse(&device, |opened| {
                BlockState::read(&mut opened.mouse, &opened.unit).map_err(|error| error.to_string())
            }),
            asker,
            device,
        });
        Answer::Later
    }

    /// A change asked by a client; the vendor's software was looked for by the caller.
    pub fn edit(
        &mut self,
        asker: Asker,
        spec: &DeviceSpec,
        profile: Option<u8>,
        edit: &MouseEdit,
        library: &Library,
    ) -> Answer {
        let Some(known) = self.mice.get_mut(&spec.id) else {
            return error(format!("{} is not read yet: ask for it first (`mouse`)", spec.name));
        };
        let in_use = known.ahead.profile() + 1;
        let last = known.ahead.model().profiles;
        let change = match edit {
            MouseEdit::ActivateProfile => match profile.unwrap_or(in_use) {
                number if (1..=last).contains(&number) => Change::UseProfile(number - 1),
                number => return error(format!("there is no profile {number} (profiles 1 to {last})")),
            },
            _ if profile.is_some_and(|number| number != in_use) => {
                return error("only the profile in use can be changed on this mouse".to_owned());
            }
            MouseEdit::Button {
                button,
                g_shift: false,
                action: ButtonAction::Macro { name: Some(name) },
            } => {
                let Some(one) = library.macro_named(name) else {
                    return error(format!("there is no macro \"{name}\""));
                };
                let slot = match button_slot(spec, button) {
                    Ok(slot) => slot,
                    Err(message) => return error(message),
                };
                Change::Macro {
                    slot,
                    one: Box::new(one.clone()),
                    keep: known
                        .marks
                        .values()
                        .flat_map(|config| config.actions())
                        .filter_map(|action| action.macro_index())
                        .collect(),
                }
            }
            edit => {
                let edit = match change(known, library, edit) {
                    Ok(edit) => edit,
                    Err(message) => return error(message),
                };
                return keep(known, library, edit);
            }
        };
        // What waits is for the profile and the buttons as they are now.
        self.queue_writes();
        let safeguards = self.safeguards.clone();
        let device = spec.id.clone();
        self.send(move || {
            let both = with_mouse(&device, |opened| {
                let done = perform(opened, safeguards.as_deref(), change);
                let read = BlockState::read(&mut opened.mouse, &opened.unit).map_err(|error| error.to_string());
                Ok((done, read))
            });
            let (done, read) = both.unwrap_or_else(|error| (Err(error.clone()), Err(error)));
            Finished::Changed {
                asker,
                device,
                done,
                read,
            }
        });
        Answer::Later
    }

    pub fn mark(&mut self, spec: &DeviceSpec) -> Result<(), String> {
        let known = self
            .mice
            .get_mut(&spec.id)
            .ok_or_else(|| format!("{} is not read yet: ask for it first (`mouse`)", spec.name))?;
        known.marking = true;
        known.marks = BTreeMap::from([(known.ahead.profile(), known.ahead.clone())]);
        Ok(())
    }

    pub fn undo(&mut self, spec: &DeviceSpec, library: &Library) -> Answer {
        let Some(known) = self.mice.get_mut(&spec.id) else {
            return error(format!("{} is not read yet: ask for it first (`mouse`)", spec.name));
        };
        match known.undo() {
            Some(edit) => {
                log::line(format_args!("Mouse {}: the changes are undone.", spec.id));
                keep(known, library, edit)
            }
            None => Answer::Now(ReplyBody::Mouse(details(known, library))),
        }
    }

    pub fn queue_writes(&mut self) {
        let mut jobs = Vec::new();
        for (device, known) in &mut self.mice {
            if known.pending.is_empty() {
                continue;
            }
            let edits = std::mem::take(&mut known.pending);
            known.writing.extend(edits.iter().cloned());
            known.writes += 1;
            jobs.push((
                device.clone(),
                known.state.unit.clone(),
                known.state.config.profile(),
                edits,
            ));
        }
        for (device, unit, profile, edits) in jobs {
            let safeguards = self.safeguards.clone();
            self.send(move || {
                let both = with_mouse(&device, |opened| {
                    let written = write(opened, safeguards.as_deref(), &unit, profile, &edits);
                    let read = BlockState::read(&mut opened.mouse, &opened.unit).map_err(|error| error.to_string());
                    Ok((written, read))
                });
                let (written, read) = both.unwrap_or_else(|error| (Err(error.clone()), Err(error)));
                Finished::Written { device, written, read }
            });
        }
    }

    /// Writes are under way.
    pub fn writing(&self) -> bool {
        self.mice.values().any(|known| known.writes > 0)
    }

    /// As [`crate::mouse::Mice::take_finished`].
    pub fn take_finished(&mut self, library: &Library) -> (Vec<Reply>, Vec<Notice>) {
        let (mut replies, mut notices) = (Vec::new(), Vec::new());
        while let Ok(finished) = self.finished.try_recv() {
            match finished {
                Finished::Read { asker, device, result } => {
                    self.unread = result.is_err();
                    let body = match result {
                        Ok(state) => self.updated(&device, state, library),
                        Err(message) => {
                            log::line(format_args!("Mouse {device} not read: {message}"));
                            ReplyBody::Error { message }
                        }
                    };
                    replies.push(reply(asker, body));
                }
                Finished::Changed {
                    asker,
                    device,
                    done,
                    read,
                } => {
                    self.revision += 1;
                    match &done {
                        Ok(what) => log::line(format_args!("Mouse {device}: {what}.")),
                        Err(error) => log::line(format_args!("Mouse {device}: not done ({error}).")),
                    }
                    let read = read.map(|state| self.updated(&device, state, library));
                    let body = match (done, read) {
                        (Err(message), _) | (_, Err(message)) => ReplyBody::Error { message },
                        (Ok(_), Ok(body)) => body,
                    };
                    replies.push(reply(asker, body));
                }
                Finished::Written { device, written, read } => {
                    self.revision += 1;
                    notices.extend(self.written(&device, written, read));
                }
            }
        }
        (replies, notices)
    }

    fn updated(&mut self, device: &str, state: BlockState, library: &Library) -> ReplyBody {
        if let Some(known) = self.mice.get_mut(device) {
            known.update(state);
        } else {
            let spec = DeviceDb::builtin().ok().and_then(|db| open::target_spec(&db, device));
            let Some(spec) = spec else {
                return ReplyBody::Error {
                    message: format!("\"{device}\" is not in the device base"),
                };
            };
            self.mice.insert(device.to_owned(), Known::new(spec, state));
        }
        ReplyBody::Mouse(details(&self.mice[device], library))
    }

    fn written(
        &mut self,
        device: &str,
        written: Result<Option<BackupFile>, String>,
        read: Result<BlockState, String>,
    ) -> Option<Notice> {
        let failed = match written {
            Ok(Some(backup)) => {
                log::line(format_args!(
                    "Mouse {device}: written and read back (backup {}: {}).",
                    if backup.fresh { "taken now" } else { "taken earlier" },
                    backup.path.display()
                ));
                None
            }
            Ok(None) => {
                log::line(format_args!("Mouse {device}: already had the changes."));
                None
            }
            Err(error) => {
                log::line(format_args!("Mouse {device}: not written: {error}"));
                Some(error)
            }
        };
        let known = self.mice.get_mut(device)?;
        known.writes = known.writes.saturating_sub(1);
        if known.writes == 0 {
            known.writing.clear();
        }
        match read {
            Ok(state) => known.update(state),
            Err(error) => {
                log::line(format_args!("Mouse {device}: not read again after writing ({error})."));
                known.recompute();
            }
        }
        if failed.is_some() || known.pending.is_empty() {
            known.not_written = failed.clone();
        }
        failed.map(|error| {
            Notice::failed(
                pick("Mouse settings not saved", "Réglages de la souris non enregistrés"),
                &error,
            )
        })
    }
}

/// Keeps `edit` to be written a second after the last one, if it changes anything.
fn keep(known: &mut Known, library: &Library, edit: Edit) -> Answer {
    let mut changed = known.ahead.clone();
    if let Err(refused) = edit.apply(&mut changed, &known.state.model) {
        return error(refused.to_string());
    }
    if changed == known.ahead {
        return Answer::Now(ReplyBody::Mouse(details(known, library)));
    }
    known.ahead = changed;
    known.not_written = None;
    known.pending.push(edit);
    Answer::NowAndWrite(ReplyBody::Mouse(details(known, library)))
}

/// On the devices' thread.
fn with_mouse<R>(device: &str, f: impl FnOnce(&mut OpenBlockMouse) -> Result<R, String>) -> Result<R, String> {
    let db = DeviceDb::builtin().map_err(|error| error.to_string())?;
    match open::by_id(&db, device).map_err(|error| error.to_string())? {
        Opened::Rongyuan(mut opened) => f(&mut opened),
        _ => Err(format!("\"{device}\" is another kind of device")),
    }
}

fn write(
    opened: &mut OpenBlockMouse,
    safeguards: Option<&Mutex<Safeguards>>,
    unit: &str,
    profile: u8,
    edits: &[Edit],
) -> Result<Option<BackupFile>, String> {
    if opened.unit != unit {
        return Err("another mouse is plugged in: these changes were made for the first one".to_owned());
    }
    let mut safeguards = locked(safeguards)?;
    mouse::write(&mut target(opened), &mut safeguards, profile, edits).map_err(|error| error.to_string())
}

fn target(opened: &mut OpenBlockMouse) -> Target<'_, rigsapp_hid::hid_transport::HidTransport> {
    Target {
        mouse: &mut opened.mouse,
        spec: &opened.spec,
        unit: &opened.unit,
    }
}

fn locked(safeguards: Option<&Mutex<Safeguards>>) -> Result<std::sync::MutexGuard<'_, Safeguards>, String> {
    let safeguards = safeguards.ok_or("no backup folder: nothing is written to the mouse")?;
    // A panic elsewhere left the value as it was: still usable.
    Ok(safeguards.lock().unwrap_or_else(PoisonError::into_inner))
}

fn perform(
    opened: &mut OpenBlockMouse,
    safeguards: Option<&Mutex<Safeguards>>,
    change: Change,
) -> Result<String, String> {
    let mut safeguards = locked(safeguards)?;
    let mut target = target(opened);
    match change {
        Change::UseProfile(profile) => mouse::use_profile(&mut target, &mut safeguards, profile).map(|changed| {
            format!(
                "profile {} {}",
                profile + 1,
                if changed { "in use" } else { "already in use" }
            )
        }),
        Change::Macro { slot, one, keep } => {
            mouse::assign_macro(&mut target, &mut safeguards, slot, &one, &keep).map(|backup| {
                format!(
                    "macro \"{}\" given to a button (backup: {})",
                    one.name,
                    backup.path.display()
                )
            })
        }
    }
    .map_err(|error| error.to_string())
}

/// A change of the page, as the change to the mouse's profile that makes it.
fn change(known: &Known, library: &Library, edit: &MouseEdit) -> Result<Edit, String> {
    let slot = |slot: u8| usize::from(slot);
    Ok(match edit {
        MouseEdit::Dpi { slot: at, dpi } => Edit::Dpi {
            slot: slot(*at),
            dpi: *dpi,
        },
        MouseEdit::RemoveDpiSlot { slot: at } => {
            Edit::removing_stage(&known.ahead, slot(*at)).map_err(|error| error.to_string())?
        }
        MouseEdit::SelectDpiSlot { slot: at } => Edit::ActiveStage(slot(*at)),
        MouseEdit::DpiColour { slot: at, color } => Edit::StageColour {
            slot: slot(*at),
            colour: color.parse::<Rgb>()?,
        },
        MouseEdit::ReportRateHz { hertz } => Edit::Rate(*hertz),
        MouseEdit::Debounce { ms } => Edit::Debounce(*ms),
        MouseEdit::LiftOff { tenths } => Edit::LiftOff(*tenths),
        MouseEdit::AngleSnapping { on } => Edit::Snapping(*on),
        MouseEdit::RippleControl { on } => Edit::Ripple(*on),
        MouseEdit::MotionSync { on } => Edit::MotionSync(*on),
        MouseEdit::SleepDelay(SleepDelay { delay, seconds }) => Edit::Delay {
            delay: DELAYS
                .iter()
                .find(|(name, _)| name == delay)
                .ok_or_else(|| format!("unknown delay \"{delay}\""))?
                .1,
            seconds: *seconds,
        },
        MouseEdit::Button {
            button,
            g_shift: false,
            action,
        } => Edit::Button {
            slot: button_slot(&known.spec, button)?,
            action: action_of(action, library)?,
        },
        MouseEdit::ButtonFactory { button, g_shift: false } => {
            let slot = button_slot(&known.spec, button)?;
            Edit::Button {
                slot,
                action: mouse::default_action(&known.spec, slot).ok_or("its first action is not known")?,
            }
        }
        _ => return Err(format!("the {} has no such setting", known.spec.name)),
    })
}

fn action_of(action: &ButtonAction, library: &Library) -> Result<Action, String> {
    Ok(match action {
        ButtonAction::Mouse { buttons } if buttons.count_ones() == 1 => {
            let button = u8::try_from(buttons.trailing_zeros()).unwrap_or(u8::MAX);
            Action::mouse(button).ok_or("this mouse has clicks 1 to 5 only")?
        }
        ButtonAction::Mouse { .. } => return Err("one mouse button at a time".to_owned()),
        ButtonAction::Key { usage: 0, .. } => return Err("no key chosen".to_owned()),
        ButtonAction::Key { usage, modifiers } => Action::key(*usage, *modifiers),
        ButtonAction::Media { usage: 0 } => return Err("no media key chosen".to_owned()),
        ButtonAction::Media { usage } => Action::media(*usage),
        ButtonAction::Special { name } => {
            FUNCTIONS
                .iter()
                .find(|(known, _)| known == name)
                .ok_or_else(|| format!("this mouse has no function \"{name}\""))?
                .1
        }
        ButtonAction::Disabled => Action::DISABLED,
        ButtonAction::Pc { name } => {
            let action = library.actions.iter().find(|known| known.name == *name);
            let trigger = action.ok_or_else(|| format!("there is no action \"{name}\""))?.trigger;
            Action::key(trigger.usage, trigger.modifiers)
        }
        ButtonAction::Macro { .. } | ButtonAction::Unknown => {
            return Err("this action cannot be given to a button".to_owned());
        }
    })
}

fn shown_action(action: Action, known: &Known, library: &Library) -> ButtonAction {
    if let Some((_, (name, _))) = FUNCTIONS.iter().map(|f| (f.1, f)).find(|(known, _)| *known == action) {
        return ButtonAction::Special {
            name: (*name).to_owned(),
        };
    }
    if action.is_disabled() {
        return ButtonAction::Disabled;
    }
    if let Some(button) = action.mouse_button() {
        return ButtonAction::Mouse { buttons: 1 << button };
    }
    if let Some((usage, modifiers)) = action.as_key() {
        return match library.action_of(Trigger { usage, modifiers }) {
            Some(assigned) => ButtonAction::Pc {
                name: assigned.name.clone(),
            },
            None => ButtonAction::Key { usage, modifiers },
        };
    }
    if let Some(usage) = action.as_media() {
        return ButtonAction::Media { usage };
    }
    if action.macro_index().is_some() {
        let stored = known.state.macro_of(action);
        let named = stored.and_then(|stored| library.macros.iter().find(|one| one.plays_like(&stored)));
        return ButtonAction::Macro {
            name: named.map(|one| one.name.clone()),
        };
    }
    ButtonAction::Unknown
}

fn details(known: &Known, library: &Library) -> MouseDetails {
    let config = &known.ahead;
    let Model {
        min_dpi,
        max_dpi,
        dpi_step,
        ..
    } = known.state.model;
    let stages = config.stages();
    let mut dpi_slots: Vec<Option<u16>> = stages.iter().map(|stage| Some(stage.dpi)).collect();
    dpi_slots.resize(stages.len().max(MAX_STAGES), None);
    let in_use = u8::try_from(config.active_stage()).unwrap_or(0);
    let rate = config.rate();
    let buttons = known
        .spec
        .buttons
        .iter()
        .filter_map(|button| {
            let slot = usize::from(button.index);
            Some(MouseButton {
                button: button.id.clone(),
                name: button.name.clone(),
                fr: button.fr.clone(),
                position: position(button.position.as_ref()),
                action: shown_action(*config.actions().get(slot)?, known, library),
                g_shift_action: None,
                factory: mouse::default_action(&known.spec, slot).map(|action| shown_action(action, known, library)),
                factory_g_shift: None,
            })
        })
        .collect();
    MouseDetails {
        device: known.spec.id.clone(),
        name: known.spec.name.clone(),
        onboard: true,
        profiles: (1..=config.model().profiles)
            .map(|number| OnboardProfile {
                number,
                enabled: true,
                active: number == config.profile() + 1,
                name: None,
                valid: true,
            })
            .collect(),
        profile: config.profile() + 1,
        dpi_ranges: vec![DpiRange {
            min: min_dpi,
            max: max_dpi,
            step: dpi_step,
        }],
        dpi_in_use: stages.get(config.active_stage()).map(|stage| stage.dpi),
        dpi_slots,
        default_dpi_slot: in_use,
        shift_dpi_slot: None,
        dpi_slot_in_use: Some(in_use),
        report_interval_ms: rate.map_or(0, |hertz| u8::try_from(1000 / hertz).unwrap_or(0)),
        report_intervals_ms: Vec::new(),
        g_shift: false,
        macros: config.model().macros,
        angle_snapping: Some(config.snapping()),
        sleep: None,
        settings: Vec::new(),
        untested: known.spec.untested,
        tuning: Some(MouseTuning {
            report_rate_hz: rate.unwrap_or(0),
            report_rates_hz: mouse::RATES.to_vec(),
            debounce_ms: config.debounce(),
            min_debounce_ms: config.min_debounce(),
            max_debounce_ms: mouse::MAX_DEBOUNCE,
            lift_off_tenths: config.lift_off(),
            lift_offs_tenths: config.lift_offs().to_vec(),
            ripple_control: config.ripple(),
            motion_sync: config.motion_sync(),
            delays: DELAYS
                .iter()
                .filter_map(|(name, delay)| {
                    Some(SleepDelay {
                        delay: (*name).to_owned(),
                        seconds: config.delay(*delay)?,
                    })
                })
                .collect(),
            max_delay_s: mouse::MAX_DELAY,
            dpi_colours: stages.iter().map(|stage| stage.colour.to_string()).collect(),
            functions: FUNCTIONS.iter().map(|(name, _)| (*name).to_owned()).collect(),
        }),
        zones: Vec::new(),
        buttons,
        pending: !known.pending.is_empty() || known.writes > 0,
        can_undo: known.undo().is_some(),
        not_written: known.not_written.clone(),
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_devices::rongyuan::{BlockMouse, Link};
    use rigsapp_hid::fake::SimulatedX3Pro;
    use rigsapp_ipc::pipe::ClientId;

    use super::*;
    use crate::devices::DeviceThread;

    const ASKER: Asker = Asker {
        client: ClientId(3),
        id: 7,
    };

    fn spec() -> DeviceSpec {
        DeviceDb::builtin().unwrap().find_id("x3pro").unwrap().clone()
    }

    fn state(simulated: &SimulatedX3Pro) -> BlockState {
        let mut mouse = BlockMouse::new_without_pauses(simulated.clone(), Link::Cable);
        BlockState::read(&mut mouse, "unit").unwrap()
    }

    /// Mice whose jobs are all dropped: the results are handed in as the devices' thread would.
    fn blocks() -> Blocks {
        let mut thread = DeviceThread::start().unwrap();
        thread.stop();
        Blocks::new(thread.queue(), Arc::new(|| {}), None)
    }

    fn read(blocks: &mut Blocks, simulated: &SimulatedX3Pro) -> MouseDetails {
        assert_eq!(blocks.read(ASKER, &spec()), Answer::Later);
        let result = Ok(state(simulated));
        let device = "x3pro".to_owned();
        blocks
            .done
            .send(Finished::Read {
                asker: ASKER,
                device,
                result,
            })
            .unwrap();
        let (replies, _) = blocks.take_finished(&Library::default());
        body(&replies[0].body)
    }

    fn body(body: &ReplyBody) -> MouseDetails {
        match body {
            ReplyBody::Mouse(details) => details.clone(),
            other => panic!("mouse details: {other:?}"),
        }
    }

    fn edit(blocks: &mut Blocks, edit: &MouseEdit) -> Answer {
        blocks.edit(ASKER, &spec(), None, edit, &Library::default())
    }

    fn kept(answer: &Answer) -> MouseDetails {
        match answer {
            Answer::NowAndWrite(reply) => body(reply),
            other => panic!("a change to write: {other:?}"),
        }
    }

    #[test]
    fn shows_the_mouse_and_only_what_it_has() {
        let details = read(&mut blocks(), &SimulatedX3Pro::older());
        assert_eq!((details.profile, details.profiles.len()), (1, 5));
        assert_eq!(details.dpi_slots[5], Some(26_000));
        assert_eq!(details.dpi_in_use, Some(2400));
        assert_eq!(details.buttons.len(), 6);
        assert_eq!(
            details.buttons[5].action,
            ButtonAction::Special {
                name: "dpi-cycle".to_owned()
            }
        );
        assert_eq!(details.buttons[4].factory, Some(ButtonAction::Mouse { buttons: 16 }));
        let tuning = details.tuning.unwrap();
        assert_eq!(
            (tuning.report_rate_hz, tuning.motion_sync, tuning.delays.len()),
            (1000, None, 4)
        );
        assert_eq!(tuning.dpi_colours[0], "FF0000");
        let newer = read(&mut blocks(), &SimulatedX3Pro::newer()).tuning.unwrap();
        assert_eq!(
            (newer.motion_sync, newer.delays.len(), newer.min_debounce_ms),
            (Some(true), 2, 1)
        );
    }

    #[test]
    fn keeps_changes_ahead_until_written_and_undoes_them() {
        let simulated = SimulatedX3Pro::older();
        let mut blocks = blocks();
        assert!(matches!(
            edit(&mut blocks, &MouseEdit::LiftOff { tenths: 20 }),
            Answer::Now(ReplyBody::Error { .. })
        ));
        read(&mut blocks, &simulated);
        blocks.mark(&spec()).unwrap();
        kept(&edit(&mut blocks, &MouseEdit::ReportRateHz { hertz: 8000 }));
        let removed = kept(&edit(&mut blocks, &MouseEdit::RemoveDpiSlot { slot: 0 }));
        assert_eq!((removed.dpi_slots[4], removed.dpi_slots[5]), (Some(26_000), None));
        assert!(removed.can_undo && removed.pending);
        assert_eq!(removed.dpi_in_use, Some(2400));
        for refused in [
            MouseEdit::Dpi { slot: 0, dpi: 26_050 },
            MouseEdit::DefaultDpiSlot { slot: 1 },
            MouseEdit::MotionSync { on: true },
            MouseEdit::ProfileName { name: "x".to_owned() },
        ] {
            assert!(
                matches!(edit(&mut blocks, &refused), Answer::Now(ReplyBody::Error { .. })),
                "{refused:?}"
            );
        }

        // The timer; the write fails: the page shows the mouse again, and says why.
        blocks.queue_writes();
        assert!(blocks.writing());
        let failed = Finished::Written {
            device: "x3pro".to_owned(),
            written: Err("asleep".to_owned()),
            read: Ok(state(&simulated)),
        };
        blocks.done.send(failed).unwrap();
        let (_, notices) = blocks.take_finished(&Library::default());
        assert_eq!((notices.len(), blocks.writing(), blocks.revision()), (1, false, 1));
        let details = read(&mut blocks, &simulated);
        assert_eq!(details.not_written.as_deref(), Some("asleep"));
        assert!(!details.can_undo && details.tuning.unwrap().report_rate_hz == 1000);

        // Written this time, then undone.
        kept(&edit(&mut blocks, &MouseEdit::ReportRateHz { hertz: 500 }));
        blocks.queue_writes();
        simulated.state().options[9] = 2;
        let written = Finished::Written {
            device: "x3pro".to_owned(),
            written: Ok(None),
            read: Ok(state(&simulated)),
        };
        blocks.done.send(written).unwrap();
        blocks.take_finished(&Library::default());
        let undone = kept(&blocks.undo(&spec(), &Library::default()));
        assert_eq!((undone.tuning.unwrap().report_rate_hz, undone.can_undo), (1000, false));

        // The mouse was put on another profile meanwhile: what waits was not for it.
        simulated.state().profile = 2;
        let details = read(&mut blocks, &simulated);
        assert_eq!((details.profile, details.pending, details.can_undo), (3, false, false));
    }

    #[test]
    fn gives_keys_and_functions_to_buttons() {
        let mut blocks = blocks();
        read(&mut blocks, &SimulatedX3Pro::newer());
        let give = |blocks: &mut Blocks, button: &str, action: ButtonAction| {
            let button = button.to_owned();
            edit(
                blocks,
                &MouseEdit::Button {
                    button,
                    g_shift: false,
                    action,
                },
            )
        };
        for action in [
            ButtonAction::Key { usage: 6, modifiers: 1 },
            ButtonAction::Key {
                usage: 0xE1,
                modifiers: 2,
            },
            ButtonAction::Media { usage: 0xCD },
            ButtonAction::Special {
                name: "profile-cycle".to_owned(),
            },
            ButtonAction::Disabled,
        ] {
            let details = kept(&give(&mut blocks, "forward", action.clone()));
            assert_eq!(details.buttons[4].action, action);
        }
        for action in [
            ButtonAction::Mouse { buttons: 3 },
            ButtonAction::Special {
                name: "g-shift".to_owned(),
            },
            ButtonAction::Macro {
                name: Some("unknown".to_owned()),
            },
        ] {
            assert!(matches!(
                give(&mut blocks, "forward", action),
                Answer::Now(ReplyBody::Error { .. })
            ));
        }
        assert!(matches!(
            give(&mut blocks, "left", ButtonAction::Disabled),
            Answer::Now(_)
        ));
    }
}
