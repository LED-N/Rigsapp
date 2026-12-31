use std::collections::{BTreeMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::actions::{Library, Trigger};
use rigsapp_core::device_db::{DeviceDb, DeviceKind, DeviceSpec, LedZoneSpec, Position, View};
use rigsapp_core::light_sync::{Follower, Follows, Look, Pattern, Plays, Sync};
use rigsapp_core::macros::Macro;
use rigsapp_devices::light_sync;
use rigsapp_devices::mouse::{self, Edit, Layer, Live, LiveChange, MouseNotice, MouseState, ProfileWritten};
use rigsapp_devices::onboard::{self as onboard_profiles, EnableOutcome, OnboardState, Switch};
use rigsapp_devices::open::Family;
use rigsapp_devices::safeguards::{BackupPolicy, Safeguards, VendorCheck};
use rigsapp_hid::Transport;
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::logitech_hidpp20::onboard::{
    Brightness, ButtonBinding, KeyModifiers, LedEffect, MouseButtons, Profile, Rgb, SleepDelays, SpecialAction,
};
use rigsapp_hid::logitech_hidpp20::{DpiSegment, Hidpp20Device, format_rate};
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::protocol::{
    ButtonAction, DpiRange, DrawingPosition, LightingEffect, MouseButton, MouseDetails, MouseEdit, MouseSleep,
    MouseZone, OnboardProfile, ReplyBody,
};

use crate::app::{Notice, Wake};
use crate::battery::hex;
use crate::device_settings;
use crate::devices::DeviceQueue;
use crate::log;
use crate::profiles::Reply;
use crate::rongyuan::Blocks;
use crate::words::pick;

/// What the mouse says by itself is logged this many times (raw, for a mouse not tried yet),
/// then counted only.
const LOGGED_EVENTS: usize = 20;

const SETTLE: Duration = Duration::from_millis(500);

/// A read that fails is tried once more, this long after.
const READ_RETRY: Duration = Duration::from_millis(500);

/// Until when the devices' thread leaves the mice alone ([`SETTLE`]). Set by the listeners as
/// soon as they hear something, read by each job as it starts.
type Quiet = Arc<Mutex<Option<Instant>>>;

/// What the service answers a request with.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Now(ReplyBody),
    /// A change kept to be written: the write timer (re)starts.
    NowAndWrite(ReplyBody),
    /// Answered once the devices' thread is done ([`Mice::take_finished`]).
    Later,
}

/// Set in its own way: see [`crate::rongyuan`].
fn is_block(spec: &DeviceSpec) -> bool {
    Family::of(spec.protocol) == Family::Rongyuan
}

/// Who waits for a reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Asker {
    pub client: ClientId,
    pub id: u32,
}

/// The user's changes to one profile that are not in the mouse yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Pending {
    /// Start from this profile instead of the mouse's ("undo my changes").
    base: Option<Profile>,
    edits: Vec<Edit>,
}

impl Pending {
    /// `later`, made after these.
    fn then(&mut self, later: Self) {
        if later.base.is_some() {
            *self = later;
        } else {
            self.edits.extend(later.edits);
        }
    }
}

/// The latest profile to show in RAM, for the job that shows it.
struct Preview {
    number: u8,
    stored: Profile,
    shown: Profile,
    /// The DPI slots (0-based) removed since the last job, in this order: the slot in use
    /// follows its DPI.
    removed: Vec<usize>,
}

/// What the mouse is made to show in RAM, shared with the devices' thread.
#[derive(Default)]
struct Shown {
    wanted: Option<Preview>,
    /// The profile (number, as the page had it) the mouse was last made to show, until that
    /// profile is written: the next change starts from it, not from the mouse's memory.
    /// Without it, a change taken back before it is written (shown = stored again) would
    /// stay in the mouse's RAM.
    live: Option<(u8, Profile)>,
}

impl Shown {
    /// The profile to show, and what the mouse shows of it now.
    fn take(&mut self) -> Option<(Preview, Profile)> {
        let preview = self.wanted.take()?;
        let before = match &self.live {
            Some((number, profile)) if *number == preview.number => profile.clone(),
            _ => preview.stored.clone(),
        };
        Some((preview, before))
    }
}

/// What the service knows of a mouse.
struct Known {
    spec: DeviceSpec,
    /// As last read.
    state: MouseState,
    /// The factory version of each profile, read once.
    factory: Vec<Option<Profile>>,
    /// Changes not handed to the devices' thread yet, by profile number.
    pending: BTreeMap<u8, Pending>,
    /// Changes handed to it, until its last write ends.
    writing: BTreeMap<u8, Pending>,
    writes: usize,
    /// The profiles as the page shows them: as read, with the changes above made on them.
    ahead: Vec<Profile>,
    /// "Undo my changes" goes back to these.
    mark: Option<Vec<Profile>>,
    /// A job showing `shown.wanted` is queued.
    preview_queued: bool,
    shown: Arc<Mutex<Shown>>,
    /// Why the last write failed, until another change or a write that succeeds.
    not_written: Option<String>,
}

impl Known {
    fn new(read: Read) -> Self {
        let mut known = Self {
            spec: read.spec,
            state: read.state,
            factory: read.factory.unwrap_or_default(),
            pending: BTreeMap::new(),
            writing: BTreeMap::new(),
            writes: 0,
            ahead: Vec::new(),
            mark: None,
            preview_queued: false,
            shown: Arc::new(Mutex::new(Shown::default())),
            not_written: None,
        };
        known.place_buttons();
        known.recompute();
        known
    }

    fn update(&mut self, read: Read) {
        // Another mouse of the same model took its place: the changes waiting and the mark
        // were made for the other one's profiles.
        if read.state.unit_id != self.state.unit_id {
            log::line(format_args!(
                "Mouse {}: another unit ({} instead of {}): changes not written yet and the undo mark are dropped.",
                read.spec.id,
                read.state.unit_id.as_deref().unwrap_or("no serial"),
                self.state.unit_id.as_deref().unwrap_or("no serial"),
            ));
            self.pending.clear();
            self.mark = None;
            self.not_written = None;
            *lock(&self.shown) = Shown::default();
        }
        self.spec = read.spec;
        self.state = read.state;
        if let Some(factory) = read.factory {
            self.factory = factory;
        }
        self.place_buttons();
        self.recompute();
    }

    /// The order of the buttons of a model nobody has tried is only a guess in the device base:
    /// its own factory profile knows better.
    fn place_buttons(&mut self) {
        if self.spec.untested
            && let Some(factory) = self.factory.iter().flatten().next()
        {
            mouse::order_buttons(&mut self.spec, factory);
        }
    }

    /// The profiles as read, with the changes being written and those still waiting made on
    /// them. Making a change twice gives the same profile (each sets a value), so the changes
    /// a write has put in the mouse may be made again until all its writes are over.
    fn recompute(&mut self) {
        let device = self.spec.id.clone();
        self.ahead = (1..=self.state.profiles.len())
            .zip(&self.state.profiles)
            .map(|(number, stored)| {
                let number = u8::try_from(number).unwrap_or(u8::MAX);
                let layers: Vec<&Pending> = self
                    .writing
                    .get(&number)
                    .into_iter()
                    .chain(self.pending.get(&number))
                    .collect();
                let start = layers.iter().rposition(|layer| layer.base.is_some());
                let (mut profile, layers) = match start {
                    Some(at) => (layers[at].base.clone().unwrap_or_else(|| stored.clone()), &layers[at..]),
                    None => (stored.clone(), &layers[..]),
                };
                for edit in layers.iter().flat_map(|layer| &layer.edits) {
                    if let Err(error) = edit.apply(&mut profile, &self.state.limits) {
                        log::line(format_args!(
                            "Mouse {device}: a change to profile {number} no longer applies ({error})."
                        ));
                    }
                }
                profile
            })
            .collect();
    }

    /// `requested`, or the active profile.
    fn resolve(&self, requested: Option<u8>) -> Result<u8, String> {
        match requested.or(self.state.onboard.active) {
            Some(number) if self.state.profile(number).is_some() => Ok(number),
            Some(number) => Err(format!(
                "there is no profile {number} (profiles 1 to {})",
                self.state.profiles.len()
            )),
            None => Err("no onboard profile is active (a program drives the mouse): choose one".to_owned()),
        }
    }

    fn is_active(&self, number: u8) -> bool {
        self.state.onboard_mode && self.state.onboard.active == Some(number)
    }

    fn can_undo(&self) -> bool {
        self.mark.as_ref().is_some_and(|mark| *mark != self.ahead)
    }
}

/// A mouse as the devices' thread read it.
struct Read {
    spec: DeviceSpec,
    state: MouseState,
    /// Read the first time only.
    factory: Option<Vec<Option<Profile>>>,
}

/// What a change made right away lets the service know again.
enum Refresh {
    /// The whole mouse.
    Whole(Box<Read>),
    /// Only what the mouse uses now: its profiles did not change.
    Live(LiveRead),
}

/// What the mouse uses now ([`MouseState::read_live`]).
struct LiveRead {
    onboard_mode: bool,
    active: Option<u8>,
    dpi_slot: Option<usize>,
    dpi: Option<u16>,
}

/// One profile written by a write job.
struct WriteResult {
    number: u8,
    written: Result<Option<ProfileWritten>, String>,
    /// What the mouse uses now, after a write.
    live: Option<Result<Live, String>>,
}

/// Something done on the mouse right away (not a change to a profile).
#[derive(Debug, Clone)]
enum Change {
    Enable(bool),
    Activate,
    SelectDpiSlot(usize),
    LiveDpi(u16),
    LiveLighting(LedZoneSpec, LedEffect),
    /// A macro of the user's written in the mouse, and a button made to play it.
    Macro {
        slot: usize,
        layer: Layer,
        one: Box<Macro>,
        /// Versions of the profiles whose macros must stay ("undo my changes").
        keep: Vec<Profile>,
    },
}

enum Finished {
    Read {
        asker: Asker,
        device: String,
        profile: Option<u8>,
        result: Result<Read, String>,
    },
    Changed {
        asker: Asker,
        device: String,
        profile: Option<u8>,
        /// What was done, for the log; or why not.
        done: Result<String, String>,
        read: Result<Refresh, String>,
    },
    Previewed {
        device: String,
        result: Result<Live, String>,
    },
    Written {
        device: String,
        results: Vec<WriteResult>,
        read: Result<Read, String>,
    },
    /// The light of every device, or the end of it (`Ok(None)`).
    Lit {
        device: String,
        result: Result<Option<Follows>, String>,
    },
    Listening {
        device: String,
        result: Result<(), String>,
    },
    Heard {
        device: String,
        notice: MouseNotice,
    },
}

pub struct Mice {
    queue: DeviceQueue,
    wake: Wake,
    done: Sender<Finished>,
    finished: Receiver<Finished>,
    db: Option<DeviceDb>,
    /// `None`: the backup folder is not reachable, and nothing is written.
    safeguards: Option<Arc<Mutex<Safeguards>>>,
    /// Checked as soon as a permanent change comes (the write checks again).
    vendor_app: VendorCheck,
    mice: BTreeMap<String, Known>,
    /// The mice listened to.
    listening: HashSet<String>,
    /// Those that could not be, or left their receiver (asleep): not tried again until a
    /// device comes back ([`Mice::listen_again`]), as each try waits for an answer.
    away: HashSet<String>,
    /// Events heard so far.
    heard: usize,
    quiet: Quiet,
    revision: u64,
    /// The user's actions and macros, to name what the buttons do.
    library: Library,
    /// The mice of the RongYuan platform.
    blocks: Blocks,
    /// The mice of the base plugged in that have lights in their profiles.
    lit: BTreeMap<String, DeviceSpec>,
    /// Those found to take their light from their memory only.
    unlit: HashSet<String>,
    /// The light every device shows together.
    sync: Sync,
}

impl Mice {
    pub fn start(queue: DeviceQueue, wake: Wake) -> Self {
        let safeguards = match Safeguards::for_user() {
            Ok(safeguards) => Some(safeguards.with_policy(BackupPolicy::OncePerUnit)),
            Err(error) => {
                log::line(format_args!(
                    "Mouse: no backup folder ({error}): no change will be written to a mouse."
                ));
                None
            }
        };
        Self::new(queue, wake, safeguards, rigsapp_devices::vendor::running_vendor_app)
    }

    fn new(queue: DeviceQueue, wake: Wake, safeguards: Option<Safeguards>, vendor_app: VendorCheck) -> Self {
        let (done, finished) = mpsc::channel();
        let db = match DeviceDb::builtin() {
            Ok(db) => Some(db),
            Err(error) => {
                log::line(format_args!("Mouse: device database not readable ({error})."));
                None
            }
        };
        let safeguards = safeguards.map(|safeguards| Arc::new(Mutex::new(safeguards)));
        Self {
            blocks: Blocks::new(queue.clone(), Arc::clone(&wake), safeguards.clone()),
            queue,
            wake,
            done,
            finished,
            db,
            safeguards,
            vendor_app,
            mice: BTreeMap::new(),
            listening: HashSet::new(),
            away: HashSet::new(),
            heard: 0,
            quiet: Arc::new(Mutex::new(None)),
            revision: 0,
            library: Library::default(),
            lit: BTreeMap::new(),
            unlit: HashSet::new(),
            sync: Sync::default(),
        }
    }

    /// Changes each time a mouse's profiles may have changed: a client showing a mouse reads
    /// it again.
    pub fn revision(&self) -> u64 {
        self.revision + self.blocks.revision()
    }

    /// The user's actions and macros changed: the page may name a button's otherwise.
    pub fn set_library(&mut self, library: Library) {
        self.library = library;
        self.revision += 1;
    }

    /// The change that gives a button the user's macro `name`.
    fn give_macro(&mut self, spec: &DeviceSpec, button: &str, g_shift: bool, name: &str) -> Result<Change, String> {
        let one = self
            .library
            .macro_named(name)
            .ok_or_else(|| format!("there is no macro \"{name}\""))?
            .clone();
        let slot = button_slot(spec, button)?;
        // What waits is written first: the macro's profile is read from the mouse.
        self.queue_writes();
        let known = self
            .mice
            .get(&spec.id)
            .ok_or_else(|| format!("{} is not read yet: ask for it first (`mouse`)", spec.name))?;
        Ok(Change::Macro {
            slot,
            layer: layer(g_shift),
            one: Box::new(one),
            keep: known.ahead.iter().chain(known.mark.iter().flatten()).cloned().collect(),
        })
    }

    fn send(&self, job: impl FnOnce() -> Finished + Send + 'static) {
        send(&self.queue, &self.quiet, &self.done, &self.wake, job);
    }

    fn spec(&self, device: &str) -> Result<DeviceSpec, String> {
        self.db
            .as_ref()
            .and_then(|db| rigsapp_devices::open::target_spec(db, device))
            .filter(|spec| spec.kind == DeviceKind::Mouse)
            // Once read, its buttons may be in another order than in the base.
            .map(|spec| self.mice.get(&spec.id).map_or(spec, |known| known.spec.clone()))
            .ok_or_else(|| format!("\"{device}\" is not a mouse of Rigsapp's device base"))
    }

    /// Reads mouse `device` again (all its profiles), for the page; answered once read.
    pub fn read(&mut self, client: ClientId, id: u32, device: &str, profile: Option<u8>) -> Answer {
        let spec = match self.spec(device) {
            Ok(spec) => spec,
            Err(message) => return Answer::Now(ReplyBody::Error { message }),
        };
        if is_block(&spec) {
            return self.blocks.read(Asker { client, id }, &spec);
        }
        // Until they are read: the first thing known of a mouse may be something else than a
        // read (a change's result).
        let factory = self.mice.get(&spec.id).is_none_or(|known| known.factory.is_empty());
        let asker = Asker { client, id };
        self.send(move || Finished::Read {
            asker,
            device: spec.id.clone(),
            profile,
            result: read_mouse(&spec.id, factory),
        });
        Answer::Later
    }

    /// A change asked by a client.
    pub fn edit(
        &mut self,
        client: ClientId,
        id: u32,
        device: &str,
        profile: Option<u8>,
        ram: bool,
        edit: MouseEdit,
    ) -> Answer {
        let spec = match self.spec(device) {
            Ok(spec) => spec,
            Err(message) => return Answer::Now(ReplyBody::Error { message }),
        };
        let asker = Asker { client, id };
        if is_block(&spec) {
            if ram {
                return error(format!("the {} keeps every change: nothing in RAM only", spec.name));
            }
            return match self.refuse_permanent(&spec) {
                Some(refused) => refused,
                None => self.blocks.edit(asker, &spec, profile, &edit, &self.library),
            };
        }
        let change = match edit {
            MouseEdit::Unknown => {
                return error(format!(
                    "unknown change: this service (version {}) speaks protocol {}",
                    env!("CARGO_PKG_VERSION"),
                    rigsapp_ipc::protocol::PROTOCOL
                ));
            }
            MouseEdit::ProfileEnabled { enabled } => Change::Enable(enabled),
            MouseEdit::ActivateProfile => Change::Activate,
            MouseEdit::SelectDpiSlot { slot } => Change::SelectDpiSlot(usize::from(slot)),
            MouseEdit::Dpi { dpi, .. } if ram => Change::LiveDpi(dpi),
            MouseEdit::Lighting { zone, effect } if ram => {
                let Some(zone) = spec.leds.iter().find(|led| led.id.eq_ignore_ascii_case(&zone)) else {
                    return error(format!("{} has no lighting zone \"{zone}\"", spec.name));
                };
                match led_effect(&effect) {
                    Ok(effect) => Change::LiveLighting(zone.clone(), effect),
                    Err(message) => return error(message),
                }
            }
            MouseEdit::Button {
                button,
                g_shift,
                action: ButtonAction::Macro { name: Some(name) },
            } if !ram => match self.give_macro(&spec, &button, g_shift, &name) {
                Ok(change) => change,
                Err(message) => return error(message),
            },
            _ if ram => {
                return error(
                    "only the DPI, the lighting and the DPI slot in use change in RAM only: \
                     the rest is written to the mouse's profiles"
                        .to_owned(),
                );
            }
            edit => return self.permanent(&spec, profile, &edit),
        };
        if matches!(change, Change::Enable(_) | Change::Macro { .. }) && self.safeguards.is_none() {
            return error("no backup folder: nothing is written to the mouse (the log says why)".to_owned());
        }
        let safeguards = self.safeguards.clone();
        // What only changes what the mouse uses now (a slider moved in "RAM only" sends many):
        // the profiles are not read again, and no client is told to.
        let tried = matches!(change, Change::LiveDpi(_) | Change::LiveLighting(..));
        let state = self
            .mice
            .get(&spec.id)
            .filter(|_| tried)
            .map(|known| known.state.clone());
        self.send(move || {
            let (done, read) = match mouse::open_mouse(&spec.id) {
                Ok(mut opened) => {
                    let done = perform(&mut opened.hidpp, &opened.spec, safeguards.as_deref(), profile, change);
                    let read = match state {
                        Some(state) => read_live(&mut opened.hidpp, state),
                        None => {
                            read_open(&mut opened.hidpp, &opened.spec, false).map(|read| Refresh::Whole(Box::new(read)))
                        }
                    };
                    (done, read)
                }
                Err(error) => (Err(error.to_string()), Err(error.to_string())),
            };
            Finished::Changed {
                asker,
                device: spec.id,
                profile,
                done,
                read,
            }
        });
        Answer::Later
    }

    /// Why nothing may be written now, if so.
    fn refuse_permanent(&self, spec: &DeviceSpec) -> Option<Answer> {
        if self.safeguards.is_none() {
            return Some(error(
                "no backup folder: nothing is written to the mouse (the log says why)".to_owned(),
            ));
        }
        match (self.vendor_app)(spec.vendor_id) {
            Ok(Some(name)) => {
                return Some(error(format!(
                    "{name} is running: quit it before a permanent change (it may write its own settings back)"
                )));
            }
            Ok(None) => {}
            Err(error) => log::line(format_args!(
                "Mouse: the vendor's software could not be looked for ({error})."
            )),
        }
        None
    }

    /// A change to a profile: checked, kept ahead of the mouse, written a second after the
    /// last one.
    fn permanent(&mut self, spec: &DeviceSpec, profile: Option<u8>, edit: &MouseEdit) -> Answer {
        if let Some(refused) = self.refuse_permanent(spec) {
            return refused;
        }
        let Some(known) = self.mice.get_mut(&spec.id) else {
            return error(format!("{} is not read yet: ask for it first (`mouse`)", spec.name));
        };
        let number = match known.resolve(profile) {
            Ok(number) => number,
            Err(message) => return error(message),
        };
        let index = usize::from(number - 1);
        if !known.ahead[index].crc_ok() {
            return error(format!(
                "profile {number} is empty or damaged in the mouse: Rigsapp will not build on it"
            ));
        }
        let edits = match profile_edits(known, &self.library, number, edit) {
            Ok(edits) => edits,
            Err(message) => return error(message),
        };
        let mut changed = known.ahead[index].clone();
        for edit in &edits {
            if let Err(refused) = edit.apply(&mut changed, &known.state.limits) {
                return error(refused.to_string());
            }
        }
        if changed == known.ahead[index] {
            return Answer::Now(details_reply(known, &self.library, number));
        }
        let shown_live = edits.iter().any(|edit| {
            matches!(
                edit,
                Edit::Dpi { .. }
                    | Edit::DpiSlots(_)
                    | Edit::DpiVertical { .. }
                    | Edit::LiftOff(_)
                    | Edit::Lighting { .. }
            )
        });
        let removed = match edit {
            MouseEdit::RemoveDpiSlot { slot } => Some(usize::from(*slot)),
            _ => None,
        };
        known.pending.entry(number).or_default().edits.extend(edits);
        // The page follows the slot in use as the mouse will be made to (`show_live`).
        if let (Some(removed), Some(current)) = (removed, known.state.dpi_slot.filter(|_| known.is_active(number))) {
            let now = mouse::dpi_slot_after(&changed, current, &[removed]);
            known.state.dpi_slot = Some(now);
            known.state.dpi = changed.dpi_slots().get(now).copied().flatten();
        }
        known.ahead[index] = changed;
        known.not_written = None;
        if shown_live && known.is_active(number) {
            preview(&self.queue, &self.quiet, &self.done, &self.wake, known, number, removed);
        }
        Answer::NowAndWrite(details_reply(known, &self.library, number))
    }

    /// What "undo my changes" goes back to, from now on: the profiles as the page shows them.
    pub fn mark(&mut self, device: &str) -> Result<(), String> {
        let spec = self.spec(device)?;
        if is_block(&spec) {
            return self.blocks.mark(&spec);
        }
        let known = self
            .mice
            .get_mut(&spec.id)
            .ok_or_else(|| format!("{} is not read yet: ask for it first (`mouse`)", spec.name))?;
        known.mark = Some(known.ahead.clone());
        Ok(())
    }

    /// The profiles back to the mark, written a second later.
    pub fn undo(&mut self, device: &str, profile: Option<u8>) -> Answer {
        let spec = match self.spec(device) {
            Ok(spec) => spec,
            Err(message) => return error(message),
        };
        if is_block(&spec) {
            return self.blocks.undo(&spec, &self.library);
        }
        let Some(known) = self.mice.get_mut(&spec.id) else {
            return error(format!("{} is not read yet: ask for it first (`mouse`)", spec.name));
        };
        let number = match known.resolve(profile) {
            Ok(number) => number,
            Err(message) => return error(message),
        };
        let Some(mark) = known.mark.clone() else {
            return Answer::Now(details_reply(known, &self.library, number));
        };
        let mut undone = false;
        for (index, marked) in mark.into_iter().enumerate() {
            let Ok(each) = u8::try_from(index + 1) else { break };
            if known.ahead.get(index).is_none_or(|shown| *shown == marked) {
                continue;
            }
            known.pending.insert(
                each,
                Pending {
                    base: Some(marked.clone()),
                    edits: Vec::new(),
                },
            );
            known.ahead[index] = marked;
            undone = true;
            if known.is_active(each) {
                preview(&self.queue, &self.quiet, &self.done, &self.wake, known, each, None);
            }
        }
        if undone {
            known.not_written = None;
            log::line(format_args!("Mouse {}: the changes are undone.", spec.id));
            Answer::NowAndWrite(details_reply(known, &self.library, number))
        } else {
            Answer::Now(details_reply(known, &self.library, number))
        }
    }

    /// The write timer fired: the changes waiting are handed to the devices' thread.
    pub fn write_pending(&mut self) {
        self.queue_writes();
        self.blocks.queue_writes();
    }

    /// Before the service stops: the changes waiting are written now. Returns what to wait on
    /// (one message, once every write handed to the devices' thread is over: those handed
    /// earlier too, which stopping the thread would drop), or `None` when nothing waits.
    pub fn flush(&mut self) -> Option<Receiver<()>> {
        self.write_pending();
        // Nobody would end the light of every device any more.
        let lit = self.end_sync();
        if !lit && self.mice.values().all(|known| known.writes == 0) && !self.blocks.writing() {
            return None;
        }
        let (flushed, receiver) = mpsc::channel();
        // The jobs run in the order they were queued: this one after every write.
        self.queue.run(move || {
            let _ = flushed.send(());
        });
        Some(receiver)
    }

    fn queue_writes(&mut self) {
        for (device, known) in &mut self.mice {
            if known.pending.is_empty() {
                continue;
            }
            let batch = std::mem::take(&mut known.pending);
            let Some(safeguards) = self.safeguards.clone() else {
                log::line(format_args!("Mouse {device}: changes dropped, no backup folder."));
                known.recompute();
                continue;
            };
            for (number, pending) in &batch {
                known.writing.entry(*number).or_default().then(pending.clone());
            }
            known.writes += 1;
            let device = device.clone();
            let done = self.done.clone();
            let wake = Arc::clone(&self.wake);
            let quiet = Arc::clone(&self.quiet);
            let unit = known.state.unit_id.clone();
            let shown = Arc::clone(&known.shown);
            self.queue.run(move || {
                wait_quiet(&quiet);
                let (results, read) = match mouse::open_mouse(&device) {
                    Ok(mut opened) => write_batch(
                        &mut opened.hidpp,
                        &opened.spec,
                        &safeguards,
                        unit.as_deref(),
                        &shown,
                        batch,
                    ),
                    Err(error) => (not_written(batch, &error.to_string()), Err(error.to_string())),
                };
                if done.send(Finished::Written { device, results, read }).is_ok() {
                    wake();
                }
            });
        }
    }

    /// A device was plugged in or unplugged, or a wireless one is back: the mice that were away
    /// are listened to again, once listed ([`Mice::plugged`]).
    pub fn listen_again(&mut self) {
        self.away.clear();
        self.blocks.back();
    }

    /// The devices of the base plugged in, as last listed: each mouse not listened to yet is.
    pub fn plugged(&mut self, devices: &[rigsapp_ipc::protocol::Device]) {
        let specs = devices.iter().filter_map(|device| self.spec(&device.id).ok());
        let lit = specs.filter(|spec| !spec.leds.is_empty() && !is_block(spec));
        let lit = lit.map(|spec| (spec.id.clone(), spec)).collect();
        let before = std::mem::replace(&mut self.lit, lit);
        let came: Vec<String> = self
            .lit
            .keys()
            .filter(|id| !before.contains_key(*id))
            .cloned()
            .collect();
        for device in came {
            self.light(&device);
        }
        for device in devices {
            let Ok(spec) = self.spec(&device.id) else { continue };
            // It says nothing by itself.
            if is_block(&spec) {
                continue;
            }
            if self.away.contains(&spec.id) || !self.listening.insert(spec.id.clone()) {
                continue;
            }
            let done = self.done.clone();
            let wake = Arc::clone(&self.wake);
            let quiet = Arc::clone(&self.quiet);
            self.send(move || {
                let id = spec.id.clone();
                let result = mouse::listen(&spec.id, move |notice| {
                    if matches!(notice, MouseNotice::Event(_)) {
                        *lock(&quiet) = Some(Instant::now() + SETTLE);
                    }
                    if done
                        .send(Finished::Heard {
                            device: id.clone(),
                            notice,
                        })
                        .is_ok()
                    {
                        wake();
                    }
                });
                Finished::Listening {
                    device: spec.id,
                    result: result.map_err(|error| error.to_string()),
                }
            });
        }
    }

    /// The light every device shows together: from now on over the light of each mouse's
    /// profile, which comes back when it no longer follows.
    pub fn set_sync(&mut self, sync: &Sync) {
        let before = std::mem::replace(&mut self.sync, sync.clone());
        for device in self.lit.keys().cloned().collect::<Vec<_>>() {
            let look = self.sync.look_of(&device);
            if look == before.look_of(&device) {
                continue;
            }
            if look.is_some() {
                self.light(&device);
            } else {
                self.light_as_profile(&device);
            }
        }
    }

    /// Every mouse shows its profile's light again. `false`: none showed another.
    fn end_sync(&mut self) -> bool {
        let sync = std::mem::take(&mut self.sync);
        let lit: Vec<String> = (self.lit.keys())
            .filter(|device| sync.look_of(device).is_some())
            .cloned()
            .collect();
        for device in &lit {
            self.light_as_profile(device);
        }
        !lit.is_empty()
    }

    /// Has a mouse that follows show the light of every device: again after anything that
    /// brings its profile's back.
    fn light(&self, device: &str) {
        let Some(look) = self.sync.look_of(device).filter(|_| self.lit.contains_key(device)) else {
            return;
        };
        if self.unlit.contains(device) {
            return;
        }
        self.send_lit(device, move |hidpp, spec| {
            light_sync::show_on_mouse(hidpp, spec, &look).map(Some)
        });
    }

    /// A profile was applied: their own lights may be back.
    pub fn light_again(&mut self) {
        for device in self.lit.keys() {
            self.light(device);
        }
    }

    fn light_as_profile(&self, device: &str) {
        if !self.unlit.contains(device) {
            self.send_lit(device, |hidpp, spec| {
                light_sync::show_mouse_profile(hidpp, spec).map(|()| None)
            });
        }
    }

    fn send_lit(
        &self,
        device: &str,
        job: impl FnOnce(&mut Hidpp20Device<HidTransport>, &DeviceSpec) -> Result<Option<Follows>, rigsapp_devices::Error>
        + Send
        + 'static,
    ) {
        let device = device.to_owned();
        self.send(move || Finished::Lit {
            result: mouse::open_mouse(&device)
                .and_then(|mut opened| job(&mut opened.hidpp, &opened.spec))
                .map_err(|error| error.to_string()),
            device,
        });
    }

    /// The mice plugged in, as the light of every device sees them.
    pub fn followers(&self, look: &Look) -> Vec<Follower> {
        self.lit
            .values()
            .map(|spec| Follower {
                id: spec.id.clone(),
                name: spec.name.clone(),
                kind: Some("mouse".to_owned()),
                follows: match look.pattern {
                    _ if self.unlit.contains(&spec.id) => Follows::Not,
                    // None of their lights has a wave.
                    Pattern::Wave => Follows::Nearly(Pattern::Cycle),
                    _ => Follows::Exactly,
                },
                plays: Plays::Breathes,
                keeps_last: false,
            })
            .collect()
    }

    /// What the devices' thread finished since the last call: the replies to send, and what the
    /// user should know. The log says the rest.
    pub fn take_finished(&mut self) -> (Vec<Reply>, Vec<Notice>) {
        let (mut replies, mut notices) = self.blocks.take_finished(&self.library);
        while let Ok(finished) = self.finished.try_recv() {
            match finished {
                Finished::Read {
                    asker,
                    device,
                    profile,
                    result,
                } => {
                    let body = match result {
                        Ok(read) => {
                            self.update(&device, read);
                            self.details(&device, profile)
                        }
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
                    profile,
                    done,
                    read,
                } => {
                    match &done {
                        Ok(what) => log::line(format_args!("Mouse {device}: {what}.")),
                        Err(error) => log::line(format_args!("Mouse {device}: not done ({error}).")),
                    }
                    let read = match read {
                        Ok(Refresh::Whole(read)) => {
                            self.revision += 1;
                            self.update(&device, *read);
                            Ok(())
                        }
                        Ok(Refresh::Live(live)) => {
                            if let Some(known) = self.mice.get_mut(&device) {
                                let state = &mut known.state;
                                state.onboard_mode = live.onboard_mode;
                                state.onboard.active = live.active;
                                state.dpi_slot = live.dpi_slot;
                                state.dpi = live.dpi;
                            }
                            Ok(())
                        }
                        Err(error) => {
                            self.revision += 1;
                            Err(error)
                        }
                    };
                    let body = match (done, read) {
                        (Err(message), _) | (Ok(_), Err(message)) => ReplyBody::Error { message },
                        (Ok(_), Ok(())) => self.details(&device, profile),
                    };
                    replies.push(reply(asker, body));
                    self.light(&device);
                }
                Finished::Previewed { device, result } => self.previewed(&device, result),
                Finished::Written { device, results, read } => {
                    self.revision += 1;
                    notices.extend(self.written(&device, results, read));
                    // The mouse loaded its profile again.
                    self.light(&device);
                }
                Finished::Lit { device, result } => match result {
                    Ok(Some(Follows::Not)) => {
                        log::line(format_args!(
                            "Mouse {device}: its light is in its memory only, it does not follow the others."
                        ));
                        self.unlit.insert(device);
                    }
                    Ok(_) => {}
                    Err(error) => log::line(format_args!(
                        "Mouse {device}: the light of every device is not shown ({error})."
                    )),
                },
                Finished::Listening { device, result } => match result {
                    Ok(()) => {
                        log::line(format_args!(
                            "Mouse {device}: listening to its profile and DPI buttons."
                        ));
                        // It is there (again): a client that could not read it can now.
                        self.revision += 1;
                        self.light(&device);
                    }
                    Err(error) => {
                        log::line(format_args!("Mouse {device}: not listened to ({error})."));
                        self.listening.remove(&device);
                        self.away.insert(device);
                    }
                },
                Finished::Heard { device, notice } => match notice {
                    MouseNotice::Event(message) => {
                        self.revision += 1;
                        self.heard += 1;
                        if self.heard <= LOGGED_EVENTS {
                            log::line(format_args!("Mouse {device} says: {}", hex(&message)));
                        }
                        self.light(&device);
                    }
                    MouseNotice::Away => {
                        log::line(format_args!(
                            "Mouse {device}: left its receiver (asleep, switched off or on its cable)."
                        ));
                        self.listening.remove(&device);
                        self.away.insert(device);
                    }
                    MouseNotice::Stopped(reason) => {
                        log::line(format_args!("Mouse {device}: no longer listened to ({reason})."));
                        self.listening.remove(&device);
                    }
                },
            }
        }
        (replies, notices)
    }

    fn update(&mut self, device: &str, read: Read) {
        match self.mice.get_mut(device) {
            Some(known) => known.update(read),
            None => {
                self.mice.insert(device.to_owned(), Known::new(read));
            }
        }
    }

    fn details(&self, device: &str, profile: Option<u8>) -> ReplyBody {
        let Some(known) = self.mice.get(device) else {
            return ReplyBody::Error {
                message: format!("mouse \"{device}\" is not read"),
            };
        };
        match known.resolve(profile) {
            Ok(number) => details_reply(known, &self.library, number),
            // Host mode and no profile asked: the first one.
            Err(_) if profile.is_none() && !known.state.profiles.is_empty() => details_reply(known, &self.library, 1),
            Err(message) => ReplyBody::Error { message },
        }
    }

    fn previewed(&mut self, device: &str, result: Result<Live, String>) {
        if let Err(error) = result {
            log::line(format_args!(
                "Mouse {device}: the change could not be shown at once ({error})."
            ));
        }
        let Some(known) = self.mice.get_mut(device) else { return };
        known.preview_queued = false;
        if lock(&known.shown).wanted.is_some() {
            queue_preview(&self.queue, &self.quiet, &self.done, &self.wake, known);
        }
    }

    fn written(&mut self, device: &str, results: Vec<WriteResult>, read: Result<Read, String>) -> Vec<Notice> {
        let mut notices = Vec::new();
        let mut failed = None;
        for result in results {
            let number = result.number;
            match result.written {
                Ok(Some(written)) => {
                    let backup = if written.backup.fresh {
                        "backup taken now"
                    } else {
                        "backup taken earlier"
                    };
                    log::line(format_args!(
                        "Mouse {device}: profile {number} written ({}; {backup}: {}).",
                        written.changes(),
                        written.backup.path.display()
                    ));
                }
                Ok(None) => log::line(format_args!(
                    "Mouse {device}: profile {number} already had the changes."
                )),
                Err(error) => {
                    log::line(format_args!("Mouse {device}: profile {number} not written: {error}"));
                    notices.push(Notice::failed(
                        pick("Mouse settings not saved", "Réglages de la souris non enregistrés"),
                        &error,
                    ));
                    failed = Some(error);
                }
            }
            match result.live {
                Some(Ok(Live::Active(changes))) => {
                    for change in changes {
                        log::line(format_args!("Mouse {device}: now {}.", describe_live(&change)));
                    }
                }
                Some(Ok(Live::NotActive)) | None => {}
                Some(Err(error)) => log::line(format_args!(
                    "Mouse {device}: profile {number} written, but not shown at once ({error})."
                )),
            }
        }
        let Some(known) = self.mice.get_mut(device) else {
            return notices;
        };
        known.writes = known.writes.saturating_sub(1);
        if known.writes == 0 {
            known.writing.clear();
        }
        match read {
            Ok(read) => known.update(read),
            Err(error) => {
                log::line(format_args!("Mouse {device}: not read again after writing ({error})."));
                known.recompute();
            }
        }
        // Told to the clients until another change, or a write that succeeds.
        if failed.is_some() || known.pending.is_empty() {
            known.not_written = failed.clone();
        }
        // What was shown at once and then not written is still in the mouse's RAM: the mouse
        // is made to show the page again, as it is now.
        if failed.is_some()
            && let Some(active) = known.state.onboard.active.filter(|number| known.is_active(*number))
        {
            preview(&self.queue, &self.quiet, &self.done, &self.wake, known, active, None);
        }
        notices
    }
}

/// Queues `job` and sends its result back to the tray. The job waits until the mice are
/// quiet ([`SETTLE`]).
fn send(
    queue: &DeviceQueue,
    quiet: &Quiet,
    done: &Sender<Finished>,
    wake: &Wake,
    job: impl FnOnce() -> Finished + Send + 'static,
) {
    let done = done.clone();
    let wake = Arc::clone(wake);
    let quiet = Arc::clone(quiet);
    queue.run(move || {
        wait_quiet(&quiet);
        if done.send(job()).is_ok() {
            wake();
        }
    });
}

/// Shows profile `number` as the page has it (DPI and lighting, in RAM), with the latest
/// changes: a job already queued shows them, and only one is queued at a time (a slider
/// moved sends many changes).
///
/// `removed`: the DPI slot (0-based) this change removed, if any.
fn preview(
    queue: &DeviceQueue,
    quiet: &Quiet,
    done: &Sender<Finished>,
    wake: &Wake,
    known: &mut Known,
    number: u8,
    removed: Option<usize>,
) {
    let (Some(stored), Some(shown)) = (
        known.state.profile(number).cloned(),
        known.ahead.get(usize::from(number) - 1).cloned(),
    ) else {
        return;
    };
    {
        let mut live = lock(&known.shown);
        // The slots removed since the last job, which did not see them.
        let mut slots = match live.wanted.take() {
            Some(waiting) if waiting.number == number => waiting.removed,
            _ => Vec::new(),
        };
        slots.extend(removed);
        live.wanted = Some(Preview {
            number,
            stored,
            shown,
            removed: slots,
        });
    }
    queue_preview(queue, quiet, done, wake, known);
}

/// Queues the job that shows `known.shown.wanted`, unless one is queued already.
fn queue_preview(queue: &DeviceQueue, quiet: &Quiet, done: &Sender<Finished>, wake: &Wake, known: &mut Known) {
    if known.preview_queued {
        return;
    }
    known.preview_queued = true;
    let shown = Arc::clone(&known.shown);
    let device = known.spec.id.clone();
    send(queue, quiet, done, wake, move || {
        // Taken before the mouse is opened: a mouse that cannot be is not tried in a loop.
        let taken = lock(&shown).take();
        let result = match taken {
            Some((preview, before)) => match mouse::open_mouse(&device) {
                Ok(mut opened) => show(&mut opened.hidpp, &opened.spec, &shown, &preview, &before),
                Err(error) => {
                    lock(&shown).live = None;
                    Err(error.to_string())
                }
            },
            None => Ok(Live::NotActive),
        };
        Finished::Previewed { device, result }
    });
}

/// On the devices' thread: makes the mouse show `preview` (DPI and lighting, in RAM), from
/// `before`, what it shows now; and remembers what it shows.
fn show<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    shown: &Mutex<Shown>,
    preview: &Preview,
    before: &Profile,
) -> Result<Live, String> {
    let result = mouse::show_live(hidpp, spec, preview.number, before, &preview.shown, &preview.removed);
    lock(shown).live = match &result {
        Ok(Live::Active(_)) => Some((preview.number, preview.shown.clone())),
        // Not the profile in use, or stopped half-way: the next change starts from the
        // mouse's memory.
        Ok(Live::NotActive) | Err(_) => None,
    };
    result.map_err(|error| error.to_string())
}

/// On the devices' thread: sleeps until the mice are quiet ([`SETTLE`]).
fn wait_quiet(quiet: &Quiet) {
    let until = *lock(quiet);
    if let Some(left) = until.and_then(|until| until.checked_duration_since(Instant::now())) {
        thread::sleep(left);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic elsewhere left the value as it was: still usable.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn error(message: String) -> Answer {
    Answer::Now(ReplyBody::Error { message })
}

pub(crate) fn reply(asker: Asker, body: ReplyBody) -> Reply {
    Reply {
        client: asker.client,
        id: asker.id,
        body,
    }
}

/// On the devices' thread: opens mouse `device` and reads it, twice if the first read fails
/// (a mouse busy loading a profile rejects requests for a moment).
fn read_mouse(device: &str, factory: bool) -> Result<Read, String> {
    retried(device, READ_RETRY, || {
        let mut opened = mouse::open_mouse(device).map_err(|error| error.to_string())?;
        read_open(&mut opened.hidpp, &opened.spec, factory)
    })
}

/// `attempt`, and once more `delay` after a failure (logged).
fn retried<T>(device: &str, delay: Duration, mut attempt: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    attempt().or_else(|error| {
        log::line(format_args!(
            "Mouse {device}: read again in {} ms ({error}).",
            delay.as_millis()
        ));
        thread::sleep(delay);
        attempt()
    })
}

fn read_open<T: Transport>(hidpp: &mut Hidpp20Device<T>, spec: &DeviceSpec, factory: bool) -> Result<Read, String> {
    let state = MouseState::read(hidpp, spec).map_err(|error| error.to_string())?;
    let factory = factory.then(|| mouse::factory_profiles(hidpp, &state.limits.description, state.profiles.len()));
    Ok(Read {
        spec: spec.clone(),
        state,
        factory,
    })
}

/// On the devices' thread: reads again what the mouse uses now, on a copy of what is known of
/// it.
fn read_live<T: Transport>(hidpp: &mut Hidpp20Device<T>, mut state: MouseState) -> Result<Refresh, String> {
    state.read_live(hidpp).map_err(|error| error.to_string())?;
    Ok(Refresh::Live(LiveRead {
        onboard_mode: state.onboard_mode,
        active: state.onboard.active,
        dpi_slot: state.dpi_slot,
        dpi: state.dpi,
    }))
}

/// On the devices' thread: does `change`, and says what it did.
fn perform<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    safeguards: Option<&Mutex<Safeguards>>,
    profile: Option<u8>,
    change: Change,
) -> Result<String, String> {
    let text = |error: rigsapp_devices::Error| error.to_string();
    match change {
        Change::Enable(enabled) => {
            let number = OnboardState::read(hidpp).map_err(text)?.resolve(profile)?;
            let safeguards = safeguards.ok_or("no backup folder")?;
            let outcome = onboard_profiles::set_profile_enabled(hidpp, spec, &mut lock(safeguards), number, enabled)
                .map_err(text)?;
            let word = if enabled { "enabled" } else { "disabled" };
            Ok(match outcome {
                EnableOutcome::Unchanged => format!("profile {number} already {word}"),
                EnableOutcome::Written { backup } => format!(
                    "profile {number} {word} (directory written; backup {}: {})",
                    if backup.fresh { "taken now" } else { "taken earlier" },
                    backup.path.display()
                ),
            })
        }
        Change::Activate => {
            let number = OnboardState::read(hidpp).map_err(text)?.resolve(profile)?;
            Ok(match onboard_profiles::switch_to(hidpp, number).map_err(text)? {
                Switch::AlreadyActive => format!("profile {number} already active"),
                Switch::Switched { from: Some(from) } => format!("profile {number} active (was {from})"),
                Switch::Switched { from: None } => format!("profile {number} active"),
            })
        }
        Change::Macro { slot, layer, one, keep } => {
            let profile = OnboardState::read(hidpp).map_err(text)?.resolve(profile)?;
            let button = mouse::Button { profile, slot, layer };
            assign_macro(hidpp, spec, safeguards, button, &one, &keep)
        }
        Change::SelectDpiSlot(slot) => {
            let selected = mouse::select_dpi_slot(hidpp, slot).map_err(text)?;
            Ok(format!(
                "DPI slot {} of profile {} in use ({} DPI)",
                selected.slot + 1,
                selected.profile,
                selected.dpi
            ))
        }
        Change::LiveDpi(dpi) => {
            let shown = mouse::set_live_dpi(hidpp, dpi).map_err(text)?;
            Ok(format!("{shown} DPI until a replug or a profile switch (RAM only)"))
        }
        Change::LiveLighting(zone, effect) => {
            mouse::set_live_lighting(hidpp, std::slice::from_ref(&zone), &effect).map_err(text)?;
            Ok(format!(
                "{}: {effect} until a replug or a profile switch (RAM only)",
                zone.id
            ))
        }
    }
}

/// On the devices' thread: writes the user's macro and has a button play it.
fn assign_macro<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    safeguards: Option<&Mutex<Safeguards>>,
    button: mouse::Button,
    one: &Macro,
    keep: &[Profile],
) -> Result<String, String> {
    let text = |error: rigsapp_devices::Error| error.to_string();
    let safeguards = safeguards.ok_or("no backup folder")?;
    let number = button.profile;
    let written = mouse::assign_macro(hidpp, spec, &mut lock(safeguards), button, one, keep).map_err(text)?;
    let Some(written) = written else {
        return Ok(format!("a button of profile {number} already plays \"{}\"", one.name));
    };
    // The mouse loaded the profile again: its DPI slot stays the one in use.
    if let Err(error) = mouse::apply_live(hidpp, spec, number, &written.before, &written.after) {
        log::line(format_args!(
            "Mouse {}: profile {number} written, but not shown at once ({error}).",
            spec.id
        ));
    }
    Ok(format!(
        "macro \"{}\" given to a button of profile {number} ({}; backup: {})",
        one.name,
        written.changes(),
        written.backup.path.display()
    ))
}

/// No profile of `batch` written, because of `error`.
fn not_written(batch: BTreeMap<u8, Pending>, error: &str) -> Vec<WriteResult> {
    batch
        .into_keys()
        .map(|number| WriteResult {
            number,
            written: Err(error.to_owned()),
            live: None,
        })
        .collect()
}

/// On the devices' thread: writes each profile of `batch`, shows it if it is the active one,
/// then reads the mouse again. `unit`: the mouse the changes were made for; another unit of
/// the same model is not written.
fn write_batch<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    safeguards: &Mutex<Safeguards>,
    unit: Option<&str>,
    shown: &Mutex<Shown>,
    batch: BTreeMap<u8, Pending>,
) -> (Vec<WriteResult>, Result<Read, String>) {
    match hidpp.unit_id() {
        Ok(found) if found.as_deref() == unit => {}
        Ok(_) => {
            let results = not_written(
                batch,
                "another mouse of this model is plugged in: these changes were made for the first one",
            );
            return (results, read_open(hidpp, spec, false));
        }
        // A mouse that does not tell its unit has none to compare.
        Err(_) if unit.is_none() => {}
        Err(error) => return (not_written(batch, &error.to_string()), Err(error.to_string())),
    }
    let mut results = Vec::new();
    {
        let mut safeguards = lock(safeguards);
        for (number, pending) in batch {
            let written = mouse::write_profile_from(
                hidpp,
                spec,
                &mut safeguards,
                number,
                pending.base.as_ref(),
                &pending.edits,
            )
            .map_err(|error| error.to_string());
            let live = match &written {
                Ok(Some(written)) => {
                    let live = mouse::apply_live(hidpp, spec, number, &written.before, &written.after)
                        .map_err(|error| error.to_string());
                    // The mouse reloaded the profile it uses: it shows its memory again.
                    let mut shown = lock(shown);
                    if shown.live.as_ref().is_some_and(|(live, _)| *live == number) {
                        shown.live = None;
                    }
                    Some(live)
                }
                _ => None,
            };
            results.push(WriteResult { number, written, live });
        }
    }
    let read = read_open(hidpp, spec, false);
    (results, read)
}

/// A change of the page, as the changes to profile `number` that make it (one, but for a
/// DPI slot removed: see [`Edit::removing_dpi_slot`]).
fn profile_edits(known: &Known, library: &Library, number: u8, edit: &MouseEdit) -> Result<Vec<Edit>, String> {
    if let MouseEdit::RemoveDpiSlot { slot } = edit {
        let profile = known
            .ahead
            .get(usize::from(number) - 1)
            .ok_or_else(|| format!("there is no profile {number}"))?;
        return Edit::removing_dpi_slot(profile, &known.state.limits, usize::from(*slot))
            .map_err(|error| error.to_string());
    }
    profile_edit(known, library, number, edit).map(|edit| vec![edit])
}

/// Button `id`'s place in a profile.
pub(crate) fn button_slot(spec: &DeviceSpec, id: &str) -> Result<usize, String> {
    spec.buttons
        .iter()
        .find(|button| button.id.eq_ignore_ascii_case(id))
        .map(|button| usize::from(button.index))
        .ok_or_else(|| format!("{} has no button \"{id}\"", spec.name))
}

fn layer(g_shift: bool) -> Layer {
    if g_shift { Layer::GShift } else { Layer::Normal }
}

/// A change of the page that is one change to profile `number`.
fn profile_edit(known: &Known, library: &Library, number: u8, edit: &MouseEdit) -> Result<Edit, String> {
    let spec = &known.spec;
    let button = |id: &str| button_slot(spec, id);
    Ok(match edit {
        MouseEdit::Dpi { slot, dpi } => Edit::Dpi {
            slot: usize::from(*slot),
            dpi: *dpi,
        },
        MouseEdit::DpiSlots { values } => Edit::DpiSlots(values.clone()),
        MouseEdit::DefaultDpiSlot { slot } => Edit::DefaultDpiSlot(usize::from(*slot)),
        MouseEdit::ShiftDpiSlot { slot } => Edit::ShiftDpiSlot(usize::from(*slot)),
        MouseEdit::ReportRate { interval_ms } => Edit::ReportInterval(*interval_ms),
        MouseEdit::Lighting { zone, effect } => {
            let slot = spec
                .leds
                .iter()
                .find(|led| led.id.eq_ignore_ascii_case(zone))
                .ok_or_else(|| format!("{} has no lighting zone \"{zone}\"", spec.name))?
                .profile_slot
                .ok_or_else(|| format!("lighting zone \"{zone}\" is not in the profiles"))?;
            Edit::Lighting {
                slot: usize::from(slot),
                effect: led_effect(effect)?,
            }
        }
        MouseEdit::Button {
            button: id,
            g_shift,
            action,
        } => Edit::Button {
            slot: button(id)?,
            layer: layer(*g_shift),
            binding: binding(action, library)?,
        },
        MouseEdit::ButtonFactory { button: id, g_shift } => {
            let slot = button(id)?;
            let factory = known
                .factory
                .get(usize::from(number) - 1)
                .cloned()
                .flatten()
                .and_then(|factory| {
                    if *g_shift {
                        factory.shift_binding(slot)
                    } else {
                        factory.binding(slot)
                    }
                })
                .filter(|binding| !matches!(binding, ButtonBinding::Unknown(_) | ButtonBinding::Macro { .. }))
                .ok_or_else(|| format!("the factory profile gives no usable action to button \"{id}\""))?;
            Edit::Button {
                slot,
                layer: layer(*g_shift),
                binding: factory,
            }
        }
        MouseEdit::AngleSnapping { on } => Edit::AngleSnapping(*on),
        MouseEdit::Sleep(sleep) => Edit::Sleep(SleepDelays {
            save_power: sleep.save_power_s,
            switch_off: sleep.switch_off_s,
        }),
        MouseEdit::ProfileName { name } => Edit::Name(name.trim().to_owned()),
        MouseEdit::Setting { setting, value } => {
            mouse::setting_edit(&known.state.limits, setting, *value).map_err(|error| error.to_string())?
        }
        MouseEdit::RemoveDpiSlot { .. }
        | MouseEdit::ProfileEnabled { .. }
        | MouseEdit::ActivateProfile
        | MouseEdit::SelectDpiSlot { .. } => {
            return Err("not a change to a profile".to_owned());
        }
        MouseEdit::ReportRateHz { .. }
        | MouseEdit::Debounce { .. }
        | MouseEdit::LiftOff { .. }
        | MouseEdit::RippleControl { .. }
        | MouseEdit::MotionSync { .. }
        | MouseEdit::SleepDelay(_)
        | MouseEdit::DpiColour { .. } => return Err(format!("the {} has no such setting", spec.name)),
        MouseEdit::Unknown => return Err("unknown change".to_owned()),
    })
}

fn binding(action: &ButtonAction, library: &Library) -> Result<ButtonBinding, String> {
    Ok(match action {
        ButtonAction::Mouse { buttons: 0 } => return Err("no mouse button chosen".to_owned()),
        ButtonAction::Mouse { buttons } => ButtonBinding::Mouse(MouseButtons(*buttons)),
        ButtonAction::Key { usage: 0, .. } => return Err("no key chosen".to_owned()),
        ButtonAction::Key { usage, modifiers } => ButtonBinding::key(*usage, KeyModifiers(*modifiers)),
        ButtonAction::Media { usage: 0 } => return Err("no media key chosen".to_owned()),
        ButtonAction::Media { usage } => ButtonBinding::Consumer(*usage),
        ButtonAction::Special { name } => ButtonBinding::Special(
            SpecialAction::from_name(name).ok_or_else(|| format!("unknown function of the mouse \"{name}\""))?,
        ),
        ButtonAction::Disabled => ButtonBinding::Disabled,
        ButtonAction::Pc { name } => {
            let action = library.actions.iter().find(|known| known.name == *name);
            let trigger = action.ok_or_else(|| format!("there is no action \"{name}\""))?.trigger;
            ButtonBinding::key(trigger.usage, KeyModifiers(trigger.modifiers))
        }
        // One of the user's is written apart (`Mice::give_macro`).
        ButtonAction::Macro { .. } | ButtonAction::Unknown => {
            return Err("this action cannot be given to a button from Rigsapp yet".to_owned());
        }
    })
}

/// What a button does, with the names of the user's actions and macros.
fn action(binding: Option<ButtonBinding>, known: &Known, library: &Library) -> ButtonAction {
    if let Some(ButtonBinding::Key { modifiers, usage }) = binding
        && let Some(assigned) = library.action_of(Trigger {
            usage,
            modifiers: modifiers.0,
        })
    {
        return ButtonAction::Pc {
            name: assigned.name.clone(),
        };
    }
    match binding {
        Some(ButtonBinding::Mouse(buttons)) => ButtonAction::Mouse { buttons: buttons.0 },
        Some(ButtonBinding::Key { modifiers, usage }) => ButtonAction::Key {
            usage,
            modifiers: modifiers.0,
        },
        Some(ButtonBinding::Consumer(usage)) => ButtonAction::Media { usage },
        Some(ButtonBinding::Special(SpecialAction::Other(_))) => ButtonAction::Unknown,
        Some(ButtonBinding::Special(special)) => SpecialAction::names()
            .find(|name| SpecialAction::from_name(name) == Some(special))
            .map_or(ButtonAction::Unknown, |name| ButtonAction::Special {
                name: name.to_owned(),
            }),
        Some(ButtonBinding::Macro { sector, offset }) => {
            let stored = known
                .state
                .macros
                .iter()
                .find(|stored| (stored.sector, stored.offset) == (sector, offset))
                .and_then(|stored| stored.content.as_ref());
            ButtonAction::Macro {
                name: stored.and_then(|stored| {
                    let same = library.macros.iter().find(|one| one.plays_like(stored));
                    same.map(|one| one.name.clone())
                }),
            }
        }
        Some(ButtonBinding::Disabled) => ButtonAction::Disabled,
        Some(ButtonBinding::Unknown(_)) | None => ButtonAction::Unknown,
    }
}

pub(crate) fn led_effect(effect: &LightingEffect) -> Result<LedEffect, String> {
    let brightness =
        |value: u8| Brightness::percent(value).ok_or_else(|| format!("brightness {value} % is not 1 to 100"));
    let period = |period_ms: u16| {
        if period_ms == 0 {
            Err("the period of an effect cannot be 0 ms".to_owned())
        } else {
            Ok(period_ms)
        }
    };
    Ok(match effect {
        LightingEffect::Off => LedEffect::Off,
        LightingEffect::Fixed { color } => LedEffect::Fixed {
            color: color.parse::<Rgb>()?,
        },
        LightingEffect::Breathing {
            color,
            period_ms,
            brightness: value,
        } => LedEffect::Breathing {
            color: color.parse::<Rgb>()?,
            period_ms: period(*period_ms)?,
            brightness: brightness(*value)?,
        },
        LightingEffect::Cycle {
            period_ms,
            brightness: value,
        } => LedEffect::Cycle {
            period_ms: period(*period_ms)?,
            brightness: brightness(*value)?,
        },
        LightingEffect::Unknown => return Err("an effect Rigsapp does not understand cannot be set".to_owned()),
    })
}

pub(crate) fn lighting(effect: Option<LedEffect>) -> LightingEffect {
    match effect {
        Some(LedEffect::Off) => LightingEffect::Off,
        Some(LedEffect::Fixed { color }) => LightingEffect::Fixed {
            color: color.to_string(),
        },
        Some(LedEffect::Breathing {
            color,
            period_ms,
            brightness,
        }) => LightingEffect::Breathing {
            color: color.to_string(),
            period_ms,
            brightness: brightness.value(),
        },
        Some(LedEffect::Cycle { period_ms, brightness }) => LightingEffect::Cycle {
            period_ms,
            brightness: brightness.value(),
        },
        Some(LedEffect::Unknown(_)) | None => LightingEffect::Unknown,
    }
}

/// The kinds of effect a zone lists (all those Rigsapp knows when the mouse does not say).
pub(crate) fn effect_kinds(ids: Option<&[u16]>) -> Vec<String> {
    const KINDS: [(u16, &str); 4] = [(0x00, "off"), (0x01, "fixed"), (0x0A, "breathing"), (0x03, "cycle")];
    KINDS
        .iter()
        .filter(|(id, _)| ids.is_none_or(|ids| ids.contains(id)))
        .map(|(_, kind)| (*kind).to_owned())
        .collect()
}

pub(crate) fn position(position: Option<&Position>) -> Option<DrawingPosition> {
    position.map(|position| DrawingPosition {
        view: match position.view {
            View::Top => "top",
            View::Left => "left",
        }
        .to_owned(),
        x: position.x,
        y: position.y,
    })
}

fn details_reply(known: &Known, library: &Library, number: u8) -> ReplyBody {
    match details(known, library, number) {
        Some(details) => ReplyBody::Mouse(details),
        None => ReplyBody::Error {
            message: format!("there is no profile {number}"),
        },
    }
}

/// The page of profile `number`, as the page shows it.
fn details(known: &Known, library: &Library, number: u8) -> Option<MouseDetails> {
    let profile = known.ahead.get(usize::from(number).checked_sub(1)?)?;
    let state = &known.state;
    let limits = &state.limits;
    let description = &limits.description;
    let factory = known.factory.get(usize::from(number) - 1).cloned().flatten();
    let in_use = known.is_active(number);
    let profiles = known
        .ahead
        .iter()
        .zip(&state.onboard.directory)
        .enumerate()
        .map(|(index, (shown, entry))| {
            let each = u8::try_from(index + 1).unwrap_or(u8::MAX);
            OnboardProfile {
                number: each,
                enabled: entry.enabled,
                active: state.onboard.active == Some(each),
                name: shown.name(),
                valid: shown.crc_ok(),
            }
        })
        .collect();
    let dpi_ranges = limits
        .dpi
        .segments()
        .iter()
        .map(|segment| match *segment {
            DpiSegment::Value(value) => DpiRange {
                min: value,
                max: value,
                step: 0,
            },
            DpiSegment::Range { min, max, step } => DpiRange { min, max, step },
        })
        .collect();
    let zones = known
        .spec
        .leds
        .iter()
        .filter_map(|led| {
            let slot = usize::from(led.profile_slot?);
            Some(MouseZone {
                zone: led.id.clone(),
                name: led.name.clone(),
                fr: led.fr.clone(),
                position: position(led.position.as_ref()),
                effect: lighting(profile.led(slot)),
                effects: effect_kinds(
                    limits
                        .lighting
                        .iter()
                        .find(|zone| zone.slot == slot)
                        .and_then(|zone| zone.effect_ids.as_deref()),
                ),
            })
        })
        .collect();
    let g_shift = description.has_g_shift();
    let buttons = known
        .spec
        .buttons
        .iter()
        .filter(|button| button.index < description.button_count)
        .map(|button| {
            let slot = usize::from(button.index);
            let action = |binding| action(binding, known, library);
            MouseButton {
                button: button.id.clone(),
                name: button.name.clone(),
                fr: button.fr.clone(),
                position: position(button.position.as_ref()),
                action: action(profile.binding(slot)),
                g_shift_action: g_shift.then(|| action(profile.shift_binding(slot))),
                factory: factory.as_ref().map(|factory| action(factory.binding(slot))),
                factory_g_shift: factory
                    .as_ref()
                    .filter(|_| g_shift)
                    .map(|factory| action(factory.shift_binding(slot))),
            }
        })
        .collect();
    Some(MouseDetails {
        device: known.spec.id.clone(),
        name: known.spec.name.clone(),
        onboard: state.onboard_mode,
        profiles,
        profile: number,
        dpi_ranges,
        dpi_slots: profile.dpi_slots().to_vec(),
        default_dpi_slot: profile.default_dpi_slot(),
        shift_dpi_slot: description.has_dpi_shift().then(|| profile.shift_dpi_slot()),
        dpi_slot_in_use: state
            .dpi_slot
            .filter(|_| in_use)
            .and_then(|slot| u8::try_from(slot).ok()),
        dpi_in_use: state.dpi.filter(|_| in_use),
        report_interval_ms: profile.report_interval_ms(),
        report_intervals_ms: limits
            .report_intervals
            .map(|intervals| intervals.iter().collect())
            .unwrap_or_default(),
        g_shift,
        macros: mouse::has_macro_memory(description),
        angle_snapping: profile.angle_snapping(),
        sleep: profile.sleep().map(|delays| MouseSleep {
            save_power_s: delays.save_power,
            switch_off_s: delays.switch_off,
        }),
        tuning: None,
        settings: mouse::profile_settings(profile, limits)
            .iter()
            .map(device_settings::shown)
            .collect(),
        untested: known.spec.untested,
        zones,
        buttons,
        pending: !known.pending.is_empty() || known.writes > 0,
        can_undo: known.can_undo(),
        not_written: known.not_written.clone(),
    })
}

/// "DPI 1200 (slot 2), set", for the log.
fn describe_live(change: &LiveChange) -> String {
    let set = |applied: bool| if applied { "set" } else { "already so" };
    match change {
        LiveChange::Dpi { slot, dpi, applied } => format!("DPI {dpi} (slot {}), {}", slot + 1, set(*applied)),
        LiveChange::Lighting { zone, applied } => format!("lighting {zone}, {}", set(*applied)),
        LiveChange::ReportRate { interval, in_use: true } => format!("{}, in use", format_rate(*interval)),
        LiveChange::ReportRate {
            interval,
            in_use: false,
        } => {
            format!("{}, used after a replug", format_rate(*interval))
        }
        LiveChange::ReportRateHz(Some(hertz)) => format!("{hertz} Hz, in use"),
        LiveChange::ReportRateHz(None) => "report rate, as the mouse reloaded the profile".to_owned(),
        LiveChange::Buttons => "the buttons, as the mouse reloaded the profile".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_core::actions::Action;
    use rigsapp_core::macros::{Play, Step};
    use rigsapp_hid::fake::SimulatedMouse;
    use rigsapp_ipc::protocol::Device;

    use super::*;
    use crate::devices::DeviceThread;

    const ACTIVE: u8 = 2;

    fn no_vendor_app(_: u16) -> Result<Option<&'static str>, rigsapp_devices::Error> {
        Ok(None)
    }

    fn g_hub_runs(_: u16) -> Result<Option<&'static str>, rigsapp_devices::Error> {
        Ok(Some("G HUB"))
    }

    /// Mice whose jobs are all dropped (the devices' thread is stopped): nothing ever reaches a
    /// real mouse. The results are handed in as the devices' thread would.
    fn mice(vendor_app: VendorCheck) -> Mice {
        let mut thread = DeviceThread::start().unwrap();
        thread.stop();
        let safeguards = Safeguards::new(
            std::env::temp_dir().join(format!("rigsapp-service-mouse-test-{}", std::process::id())),
            no_vendor_app,
            format!(r"Local\Rigsapp.Test-{}-service-mouse", std::process::id()),
        );
        Mice::new(thread.queue(), Arc::new(|| {}), Some(safeguards), vendor_app)
    }

    fn simulated_read(factory: bool) -> Read {
        read_of(SimulatedMouse::g502(), factory)
    }

    fn read_of(mouse: SimulatedMouse, factory: bool) -> Read {
        let mut hidpp = Hidpp20Device::new(mouse, 0xFF);
        let spec = DeviceDb::builtin().unwrap().find_id("g502").unwrap().clone();
        read_open(&mut hidpp, &spec, factory).unwrap()
    }

    const CLIENT: ClientId = ClientId(4);

    /// Reads the simulated G502 HERO into `mice`, as a client's `mouse` request does.
    fn read(mice: &mut Mice) -> MouseDetails {
        read_mouse_into(mice, SimulatedMouse::g502())
    }

    fn read_mouse_into(mice: &mut Mice, mouse: SimulatedMouse) -> MouseDetails {
        assert_eq!(mice.read(CLIENT, 1, "G502", None), Answer::Later);
        mice.done
            .send(Finished::Read {
                asker: Asker { client: CLIENT, id: 1 },
                device: "g502".to_owned(),
                profile: None,
                result: Ok(read_of(mouse, true)),
            })
            .unwrap();
        let (replies, notices) = mice.take_finished();
        assert!(notices.is_empty());
        assert_eq!((replies.len(), replies[0].client, replies[0].id), (1, CLIENT, 1));
        mouse_details(&replies[0].body)
    }

    fn mouse_details(body: &ReplyBody) -> MouseDetails {
        match body {
            ReplyBody::Mouse(details) => details.clone(),
            other => panic!("mouse details: {other:?}"),
        }
    }

    fn edit(mice: &mut Mice, edit: MouseEdit) -> Answer {
        mice.edit(CLIENT, 2, "g502", None, false, edit)
    }

    fn written(answer: Answer) -> MouseDetails {
        match answer {
            Answer::NowAndWrite(body) => mouse_details(&body),
            other => panic!("a change to write: {other:?}"),
        }
    }

    fn refused(answer: Answer) -> String {
        match answer {
            Answer::Now(ReplyBody::Error { message }) => message,
            other => panic!("refused: {other:?}"),
        }
    }

    #[test]
    fn shows_the_mouse_as_read() {
        let mut mice = mice(no_vendor_app);
        let details = read(&mut mice);
        assert_eq!((details.device.as_str(), details.profile), ("g502", ACTIVE));
        assert!(details.onboard && details.g_shift);
        assert_eq!(details.profiles.len(), 5);
        assert!(details.profiles[1].active && details.profiles[1].enabled);
        assert!(!details.profiles[2].enabled);
        assert_eq!(
            details.dpi_ranges,
            [DpiRange {
                min: 100,
                max: 25600,
                step: 50
            }]
        );
        assert_eq!(details.dpi_slots.len(), 5);
        assert_eq!((details.dpi_slot_in_use, details.dpi_in_use), (Some(2), Some(1600)));
        assert!(details.shift_dpi_slot.is_some());
        assert_eq!(details.report_intervals_ms, [1, 2, 4, 8]);
        assert_eq!(details.buttons.len(), 11);
        let left = &details.buttons[0];
        assert_eq!(
            (left.button.as_str(), left.fr.as_deref()),
            ("left", Some("Bouton gauche"))
        );
        assert_eq!(left.action, ButtonAction::Mouse { buttons: 1 });
        assert_eq!(left.factory, Some(ButtonAction::Mouse { buttons: 1 }));
        assert!(left.position.as_ref().is_some_and(|position| position.view == "top"));
        let g9 = details.buttons.iter().find(|button| button.button == "g9").unwrap();
        assert!(matches!(&g9.action, ButtonAction::Special { name } if name.starts_with("profile")));
        let logo = details.zones.iter().find(|zone| zone.zone == "logo").unwrap();
        assert_eq!(logo.effects, ["off", "fixed", "breathing", "cycle"]);
        let indicator = details.zones.iter().find(|zone| zone.zone == "dpi").unwrap();
        assert_eq!(indicator.effects, ["off", "fixed", "breathing", "cycle"]);
        assert!(!details.pending && !details.can_undo);
        assert_eq!(mice.revision(), 0, "reading changes nothing");

        // Another profile, and one that does not exist.
        assert_eq!(mouse_details(&mice.details("g502", Some(3))).profile, 3);
        assert!(matches!(mice.details("g502", Some(9)), ReplyBody::Error { .. }));
        assert!(matches!(
            mice.read(CLIENT, 1, "k70", None),
            Answer::Now(ReplyBody::Error { .. })
        ));
    }

    #[test]
    fn keeps_changes_ahead_until_written() {
        let mut mice = mice(no_vendor_app);
        assert!(refused(edit(&mut mice, MouseEdit::ReportRate { interval_ms: 2 })).contains("not read yet"));
        let before = read(&mut mice);

        let details = written(edit(&mut mice, MouseEdit::Dpi { slot: 0, dpi: 3200 }));
        assert_eq!(details.dpi_slots[0], Some(3200));
        assert!(details.pending);
        let details = written(edit(&mut mice, MouseEdit::ReportRate { interval_ms: 2 }));
        assert_eq!((details.dpi_slots[0], details.report_interval_ms), (Some(3200), 2));
        // The same change again: nothing more to write.
        assert!(matches!(
            edit(&mut mice, MouseEdit::ReportRate { interval_ms: 2 }),
            Answer::Now(ReplyBody::Mouse(_))
        ));
        assert!(refused(edit(&mut mice, MouseEdit::Dpi { slot: 0, dpi: 3210 })).contains("not supported"));
        assert!(refused(edit(&mut mice, MouseEdit::ReportRate { interval_ms: 3 })).contains("not supported"));

        // Read again meanwhile (the mouse unchanged): the changes stay on top.
        mice.done
            .send(Finished::Read {
                asker: Asker { client: CLIENT, id: 3 },
                device: "g502".to_owned(),
                profile: None,
                result: Ok(simulated_read(false)),
            })
            .unwrap();
        let (replies, _) = mice.take_finished();
        let details = mouse_details(&replies[0].body);
        assert_eq!((details.dpi_slots[0], details.report_interval_ms), (Some(3200), 2));
        assert_eq!(
            details.buttons[0].factory, before.buttons[0].factory,
            "the factory is kept"
        );

        // The timer: handed to the devices' thread (dropped here), still shown.
        mice.write_pending();
        let known = &mice.mice["g502"];
        assert!(known.pending.is_empty() && known.writes == 1);
        let details = mouse_details(&mice.details("g502", None));
        assert!(details.pending);
        assert_eq!(details.dpi_slots[0], Some(3200));

        // Written: the mouse read again has the changes.
        let mut after = simulated_read(false);
        let index = usize::from(ACTIVE - 1);
        let limits = after.state.limits.clone();
        Edit::Dpi { slot: 0, dpi: 3200 }
            .apply(&mut after.state.profiles[index], &limits)
            .unwrap();
        Edit::ReportInterval(2)
            .apply(&mut after.state.profiles[index], &limits)
            .unwrap();
        mice.done
            .send(Finished::Written {
                device: "g502".to_owned(),
                results: vec![WriteResult {
                    number: ACTIVE,
                    written: Ok(None),
                    live: None,
                }],
                read: Ok(after),
            })
            .unwrap();
        let (replies, notices) = mice.take_finished();
        assert!(replies.is_empty() && notices.is_empty());
        assert_eq!(mice.revision(), 1);
        let details = mouse_details(&mice.details("g502", None));
        assert!(!details.pending);
        assert_eq!((details.dpi_slots[0], details.report_interval_ms), (Some(3200), 2));
    }

    #[test]
    fn a_write_that_fails_is_told() {
        let mut mice = mice(no_vendor_app);
        read(&mut mice);
        written(edit(&mut mice, MouseEdit::ReportRate { interval_ms: 4 }));
        mice.write_pending();
        mice.done
            .send(Finished::Written {
                device: "g502".to_owned(),
                results: vec![WriteResult {
                    number: ACTIVE,
                    written: Err("G HUB is running".to_owned()),
                    live: None,
                }],
                read: Ok(simulated_read(false)),
            })
            .unwrap();
        let (_, notices) = mice.take_finished();
        assert_eq!(notices.len(), 1);
        let details = mouse_details(&mice.details("g502", None));
        assert!(!details.pending);
        assert_ne!(details.report_interval_ms, 4, "the page shows the mouse as it is");
        assert_eq!(details.not_written.as_deref(), Some("G HUB is running"));
        // The mouse is made to show the page again (the job is dropped here).
        assert!(lock(&mice.mice["g502"].shown).wanted.is_some());

        // Another change: the failure is no longer told.
        let details = written(edit(&mut mice, MouseEdit::ReportRate { interval_ms: 2 }));
        assert_eq!(details.not_written, None);
    }

    #[test]
    fn removes_a_dpi_slot_without_moving_the_default_and_shift_values() {
        let mut mice = mice(no_vendor_app);
        let before = read(&mut mice);
        assert!(before.dpi_slots.iter().flatten().count() >= 3);
        let _ = edit(&mut mice, MouseEdit::DefaultDpiSlot { slot: 2 });
        let _ = edit(&mut mice, MouseEdit::ShiftDpiSlot { slot: 1 });

        let details = written(edit(&mut mice, MouseEdit::RemoveDpiSlot { slot: 0 }));
        let mut left = before.dpi_slots[1..].to_vec();
        left.push(None);
        assert_eq!(details.dpi_slots, left);
        assert_eq!((details.default_dpi_slot, details.shift_dpi_slot), (1, Some(0)));
        // The job that shows it is told which slot went: the slot in use follows its DPI.
        let known = &mice.mice["g502"];
        assert_eq!(lock(&known.shown).wanted.as_ref().unwrap().removed, [0]);
        // Changes that each set a value: made again on the profile as read, the same result.
        let edits = &known.pending[&ACTIVE].edits;
        let mut again = known.ahead[usize::from(ACTIVE - 1)].clone();
        for edit in edits {
            edit.apply(&mut again, &known.state.limits).unwrap();
        }
        assert_eq!(again, known.ahead[usize::from(ACTIVE - 1)]);

        assert!(refused(edit(&mut mice, MouseEdit::RemoveDpiSlot { slot: 4 })).contains("not in use"));
    }

    #[test]
    fn a_change_taken_back_before_it_is_written_leaves_the_mouse_as_it_was() {
        let mut mice = mice(no_vendor_app);
        let before = read(&mut mice);
        let (slot, was) = (before.dpi_slot_in_use.unwrap(), before.dpi_in_use.unwrap());
        let spec = mice.mice["g502"].spec.clone();
        let shown = Arc::clone(&mice.mice["g502"].shown);
        let mut hidpp = Hidpp20Device::new(SimulatedMouse::g502(), 0xFF);
        // What the devices' thread does with the job queued (dropped here).
        let run = |hidpp: &mut Hidpp20Device<SimulatedMouse>| {
            let (preview, before) = lock(&shown).take().unwrap();
            show(hidpp, &spec, &shown, &preview, &before).unwrap();
        };

        written(edit(&mut mice, MouseEdit::Dpi { slot, dpi: 3200 }));
        run(&mut hidpp);
        assert_eq!(hidpp.sensor_dpi(0).unwrap().current, 3200);
        // Back to the stored value: the page shows the profile as the mouse holds it, and the
        // mouse still shows 3200 until told.
        written(edit(&mut mice, MouseEdit::Dpi { slot, dpi: was }));
        run(&mut hidpp);
        assert_eq!(hidpp.sensor_dpi(0).unwrap().current, was);

        // "Undo my changes" within the second, too.
        mice.mark("g502").unwrap();
        written(edit(&mut mice, MouseEdit::Dpi { slot, dpi: 2400 }));
        run(&mut hidpp);
        assert_eq!(hidpp.sensor_dpi(0).unwrap().current, 2400);
        assert!(matches!(mice.undo("g502", None), Answer::NowAndWrite(_)));
        run(&mut hidpp);
        assert_eq!(hidpp.sensor_dpi(0).unwrap().current, was);
    }

    #[test]
    fn stopping_waits_for_the_writes_already_handed_over() {
        let mut mice = mice(no_vendor_app);
        read(&mut mice);
        assert!(mice.flush().is_none(), "nothing to write");
        written(edit(&mut mice, MouseEdit::ReportRate { interval_ms: 4 }));
        // The timer fired just before Quit: the write is queued, not done.
        mice.write_pending();
        assert!(mice.mice["g502"].pending.is_empty());
        assert!(mice.flush().is_some());
    }

    #[test]
    fn changes_made_for_another_unit_are_never_written() {
        let mut mice = mice(no_vendor_app);
        read(&mut mice);
        mice.mark("g502").unwrap();
        written(edit(&mut mice, MouseEdit::ReportRate { interval_ms: 4 }));
        assert!(mouse_details(&mice.details("g502", None)).can_undo);

        // Another G502 HERO takes its place before the write.
        let other = || {
            let mut other = SimulatedMouse::g502();
            other.unit_id = [0xAB, 0xCD, 0xEF, 0x01];
            other
        };
        let details = read_mouse_into(&mut mice, other());
        assert!(!details.pending && !details.can_undo);
        assert_ne!(details.report_interval_ms, 4);
        assert!(matches!(mice.undo("g502", None), Answer::Now(_)), "no mark left");

        // And a write already handed over is refused on the devices' thread.
        let spec = mice.mice["g502"].spec.clone();
        let mut hidpp = Hidpp20Device::new(other(), 0xFF);
        let safeguards = Mutex::new(Safeguards::new(
            std::env::temp_dir().join(format!("rigsapp-service-mouse-unit-{}", std::process::id())),
            no_vendor_app,
            format!(r"Local\Rigsapp.Test-{}-service-mouse-unit", std::process::id()),
        ));
        let batch = BTreeMap::from([(
            ACTIVE,
            Pending {
                base: None,
                edits: vec![Edit::ReportInterval(4)],
            },
        )]);
        let (results, read) = write_batch(
            &mut hidpp,
            &spec,
            &safeguards,
            Some("12345678"),
            &Mutex::new(Shown::default()),
            batch,
        );
        assert!(results[0].written.as_ref().unwrap_err().contains("another mouse"));
        assert_eq!(read.unwrap().state.profiles, simulated_read(false).state.profiles);
    }

    #[test]
    fn checks_buttons_and_lighting() {
        let mut mice = mice(no_vendor_app);
        read(&mut mice);
        let key = ButtonAction::Key { usage: 4, modifiers: 1 };
        let details = written(edit(
            &mut mice,
            MouseEdit::Button {
                button: "g7".to_owned(),
                g_shift: false,
                action: key.clone(),
            },
        ));
        let g7 = details.buttons.iter().find(|button| button.button == "g7").unwrap();
        assert_eq!(g7.action, key);
        // Back to the factory's.
        let details = written(edit(
            &mut mice,
            MouseEdit::ButtonFactory {
                button: "g7".to_owned(),
                g_shift: false,
            },
        ));
        let g7 = details.buttons.iter().find(|button| button.button == "g7").unwrap();
        assert_eq!(Some(&g7.action), g7.factory.as_ref());

        let left = |action| MouseEdit::Button {
            button: "left".to_owned(),
            g_shift: false,
            action,
        };
        assert!(refused(edit(&mut mice, left(ButtonAction::Disabled))).contains("left click"));
        assert!(refused(edit(&mut mice, left(ButtonAction::Macro { name: None }))).contains("cannot be given"));
        assert!(
            refused(edit(&mut mice, left(ButtonAction::Special { name: "fly".to_owned() })))
                .contains("unknown function")
        );
        assert!(
            refused(edit(
                &mut mice,
                MouseEdit::Button {
                    button: "g12".to_owned(),
                    g_shift: false,
                    action: ButtonAction::Disabled,
                }
            ))
            .contains("no button")
        );

        let details = written(edit(
            &mut mice,
            MouseEdit::Lighting {
                zone: "logo".to_owned(),
                effect: LightingEffect::Breathing {
                    color: "00DCFF".to_owned(),
                    period_ms: 4000,
                    brightness: 60,
                },
            },
        ));
        let logo = details.zones.iter().find(|zone| zone.zone == "logo").unwrap();
        assert_eq!(
            logo.effect,
            LightingEffect::Breathing {
                color: "00DCFF".to_owned(),
                period_ms: 4000,
                brightness: 60
            }
        );
        let refusal = refused(edit(
            &mut mice,
            MouseEdit::Lighting {
                zone: "logo".to_owned(),
                effect: LightingEffect::Fixed {
                    color: "blue".to_owned(),
                },
            },
        ));
        assert!(refusal.contains("invalid colour"), "{refusal}");
    }

    #[test]
    fn refuses_an_effect_the_zone_does_not_list() {
        let mut mice = mice(no_vendor_app);
        // A mouse whose DPI indicator only lists off and fixed.
        let mut mouse = SimulatedMouse::g502();
        mouse.zones[0].effect_ids = vec![0x00, 0x01];
        let details = read_mouse_into(&mut mice, mouse);
        let indicator = details.zones.iter().find(|zone| zone.zone == "dpi").unwrap();
        assert_eq!(indicator.effects, ["off", "fixed"]);
        let breathing = LightingEffect::Breathing {
            color: "FF0000".to_owned(),
            period_ms: 2000,
            brightness: 100,
        };
        let refusal = refused(edit(
            &mut mice,
            MouseEdit::Lighting {
                zone: "dpi".to_owned(),
                effect: breathing,
            },
        ));
        assert!(refusal.contains("does not support"), "{refusal}");
    }

    #[test]
    fn undoes_back_to_the_mark() {
        let mut mice = mice(no_vendor_app);
        assert!(mice.mark("g502").is_err(), "not read yet");
        let before = read(&mut mice);
        mice.mark("g502").unwrap();
        let details = written(edit(&mut mice, MouseEdit::Dpi { slot: 1, dpi: 2400 }));
        assert!(details.can_undo);
        let other = mice.edit(
            CLIENT,
            2,
            "g502",
            Some(1),
            false,
            MouseEdit::ReportRate { interval_ms: 8 },
        );
        assert!(written(other).can_undo);

        let details = written(mice.undo("g502", None));
        assert_eq!(details.dpi_slots, before.dpi_slots);
        assert!(!details.can_undo && details.pending);
        let known = &mice.mice["g502"];
        assert_eq!(known.ahead, known.state.profiles);
        assert!(known.pending.values().all(|pending| pending.base.is_some()));
        assert_eq!(known.pending.len(), 2, "profiles 1 and 2");
        // Nothing more to undo.
        assert!(matches!(mice.undo("g502", None), Answer::Now(ReplyBody::Mouse(_))));
    }

    #[test]
    fn refuses_while_the_vendor_app_runs_and_in_ram_only() {
        let mut mice = mice(g_hub_runs);
        read(&mut mice);
        assert!(refused(edit(&mut mice, MouseEdit::Dpi { slot: 0, dpi: 800 })).contains("G HUB is running"));
        // In RAM only: allowed (the job is dropped here), but not every change.
        assert_eq!(
            mice.edit(CLIENT, 2, "g502", None, true, MouseEdit::Dpi { slot: 0, dpi: 800 }),
            Answer::Later
        );
        assert!(
            refused(mice.edit(CLIENT, 2, "g502", None, true, MouseEdit::ReportRate { interval_ms: 2 }))
                .contains("RAM only")
        );
        assert!(refused(edit(&mut mice, MouseEdit::Unknown)).contains("unknown change"));
        assert_eq!(edit(&mut mice, MouseEdit::ActivateProfile), Answer::Later);
    }

    #[test]
    fn listens_to_each_mouse_once() {
        let mut mice = mice(no_vendor_app);
        let g502 = Device {
            id: "g502".to_owned(),
            name: "Logitech G502 HERO".to_owned(),
            kind: "mouse".to_owned(),
        };
        let k70 = Device {
            id: "k70".to_owned(),
            name: "Corsair K70 LUX RGB".to_owned(),
            kind: "keyboard".to_owned(),
        };
        mice.plugged(&[g502.clone(), k70]);
        mice.plugged(&[g502]);
        assert_eq!(mice.listening.iter().collect::<Vec<_>>(), ["g502"]);
        mice.done
            .send(Finished::Heard {
                device: "g502".to_owned(),
                notice: MouseNotice::Stopped("unplugged".to_owned()),
            })
            .unwrap();
        mice.take_finished();
        assert!(mice.listening.is_empty(), "listened to again when plugged back");
    }

    #[test]
    fn a_mouse_asleep_is_listened_to_once_it_is_back() {
        let mut mice = mice(no_vendor_app);
        let g502x = Device {
            id: "g502x".to_owned(),
            name: "Logitech G502 X LIGHTSPEED".to_owned(),
            kind: "mouse".to_owned(),
        };
        let devices = [g502x];
        mice.plugged(&devices);
        assert!(mice.listening.contains("g502x"));
        mice.done
            .send(Finished::Heard {
                device: "g502x".to_owned(),
                notice: MouseNotice::Away,
            })
            .unwrap();
        mice.take_finished();
        // Still listed, but not asked again and again while it sleeps.
        mice.plugged(&devices);
        assert!(mice.listening.is_empty());
        mice.listen_again();
        mice.plugged(&devices);
        assert!(mice.listening.contains("g502x"));
        let before = mice.revision();
        mice.done
            .send(Finished::Listening {
                device: "g502x".to_owned(),
                result: Ok(()),
            })
            .unwrap();
        mice.take_finished();
        assert!(mice.revision() > before, "the clients read it again");
    }

    #[test]
    fn a_button_does_an_action_of_the_pc_or_plays_a_macro() {
        let mut mice = mice(no_vendor_app);
        read(&mut mice);
        let give = |action| MouseEdit::Button {
            button: "g4".to_owned(),
            g_shift: false,
            action,
        };
        let site = ButtonAction::Pc {
            name: "My site".to_owned(),
        };
        assert!(refused(edit(&mut mice, give(site.clone()))).contains("My site"));
        let mut library = Library::default();
        let open = Action::Open {
            target: "https://example.com".to_owned(),
            arguments: String::new(),
        };
        library.set_action("My site", open).unwrap();
        library
            .set_macro(Macro {
                name: "Salute".to_owned(),
                play: Play::Once,
                steps: vec![
                    Step::Key {
                        usage: 0x04,
                        down: true,
                    },
                    Step::Wait { ms: 20 },
                ],
                release: Vec::new(),
            })
            .unwrap();
        let revision = mice.revision();
        mice.set_library(library);
        assert!(mice.revision() > revision, "the page reads the names again");
        let g4 = |details: &MouseDetails| {
            let g4 = details.buttons.iter().find(|button| button.button == "g4");
            g4.unwrap().action.clone()
        };
        let details = written(edit(&mut mice, give(site.clone())));
        assert_eq!(g4(&details), site);

        // A macro is written at once, after what waits.
        let salute = |name: &str| {
            give(ButtonAction::Macro {
                name: Some(name.to_owned()),
            })
        };
        assert!(refused(edit(&mut mice, salute("Nope"))).contains("no macro"));
        assert_eq!(edit(&mut mice, salute("Salute")), Answer::Later);
        assert!(mice.mice["g502"].pending.is_empty());
        let ram = mice.edit(CLIENT, 2, "g502", None, true, salute("Salute"));
        assert!(refused(ram).contains("RAM"));

        // In the mouse: written, read back, and named as in the library.
        let mut hidpp = Hidpp20Device::new(SimulatedMouse::g502(), 0xFF);
        let spec = mice.mice["g502"].spec.clone();
        let one = mice.library.macros[0].clone();
        let folder = std::env::temp_dir().join(format!("rigsapp-service-macro-test-{}", std::process::id()));
        let guards = Mutex::new(Safeguards::new(
            folder.clone(),
            no_vendor_app,
            format!(r"Local\Rigsapp.Test-{}-service-macro", std::process::id()),
        ));
        let button = mouse::Button {
            profile: ACTIVE,
            slot: button_slot(&spec, "g4").unwrap(),
            layer: Layer::Normal,
        };
        assign_macro(&mut hidpp, &spec, Some(&guards), button, &one, &[]).unwrap();
        let read = read_open(&mut hidpp, &spec, true).unwrap();
        let known = mice.mice.get_mut("g502").unwrap();
        let after = &read.state.profiles[usize::from(ACTIVE - 1)];
        let binding = after.binding(button.slot).unwrap();
        known.state = read.state.clone();
        assert_eq!(
            action(Some(binding), known, &mice.library),
            ButtonAction::Macro {
                name: Some("Salute".to_owned())
            }
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn names_a_profile_and_offers_only_what_the_mouse_keeps() {
        let mut mice = mice(no_vendor_app);
        let before = read(&mut mice);
        let name = |name: &str| MouseEdit::ProfileName { name: name.to_owned() };
        let details = written(edit(&mut mice, name(" Jeux ")));
        assert_eq!(details.profiles[usize::from(ACTIVE - 1)].name.as_deref(), Some("Jeux"));
        assert!(details.macros);
        for (offered, change) in [
            (before.angle_snapping.is_some(), MouseEdit::AngleSnapping { on: true }),
            (
                before.sleep.is_some(),
                MouseEdit::Sleep(MouseSleep {
                    save_power_s: 60,
                    switch_off_s: 600,
                }),
            ),
        ] {
            assert_eq!(matches!(edit(&mut mice, change), Answer::NowAndWrite(_)), offered);
        }
    }

    #[test]
    fn converts_actions_both_ways() {
        let mut mice = mice(no_vendor_app);
        read(&mut mice);
        let (known, library) = (&mice.mice["g502"], &mice.library);
        let action = |binding| action(binding, known, library);
        for binding in [
            ButtonBinding::Mouse(MouseButtons(2)),
            ButtonBinding::Key {
                modifiers: KeyModifiers(1),
                usage: 0x04,
            },
            ButtonBinding::Consumer(0xE9),
            ButtonBinding::Special(SpecialAction::DpiUp),
            ButtonBinding::Disabled,
        ] {
            assert_eq!(super::binding(&action(Some(binding)), library), Ok(binding));
        }
        assert_eq!(
            action(Some(ButtonBinding::Special(SpecialAction::Other(0x42)))),
            ButtonAction::Unknown
        );
        for effect in [
            LedEffect::Off,
            LedEffect::Fixed {
                color: Rgb::new(1, 2, 3),
            },
            LedEffect::Cycle {
                period_ms: 10_000,
                brightness: Brightness::FULL,
            },
        ] {
            assert_eq!(led_effect(&lighting(Some(effect))), Ok(effect));
        }
        assert_eq!(effect_kinds(None).len(), 4);
    }

    #[test]
    fn jobs_wait_until_the_mouse_is_quiet() {
        let quiet: Quiet = Arc::new(Mutex::new(None));
        let start = Instant::now();
        wait_quiet(&quiet);
        assert!(start.elapsed() < Duration::from_millis(50), "nothing heard: no wait");
        *lock(&quiet) = Some(Instant::now() + Duration::from_millis(60));
        wait_quiet(&quiet);
        assert!(start.elapsed() >= Duration::from_millis(60));
        let again = Instant::now();
        wait_quiet(&quiet);
        assert!(again.elapsed() < Duration::from_millis(50), "already quiet: no wait");
    }

    #[test]
    fn a_failed_read_is_tried_once_more() {
        let mut attempts = 0;
        let read = retried("g502", Duration::ZERO, || {
            attempts += 1;
            if attempts == 1 {
                Err("hid_write failed".to_owned())
            } else {
                Ok(attempts)
            }
        });
        assert_eq!(read, Ok(2));
        let mut attempts = 0;
        let read: Result<(), String> = retried("g502", Duration::ZERO, || {
            attempts += 1;
            Err(format!("failure {attempts}"))
        });
        assert_eq!(read, Err("failure 2".to_owned()));
    }

    #[test]
    fn a_mouse_that_only_lights_itself_is_said_not_to_follow() {
        let mut mice = mice(no_vendor_app);
        let sync = Sync {
            on: true,
            ..Sync::default()
        };
        mice.set_sync(&sync);
        let device = |id: &str| rigsapp_ipc::protocol::Device {
            id: id.to_owned(),
            name: id.to_owned(),
            kind: "mouse".to_owned(),
        };
        // The second has no light at all.
        mice.plugged(&[device("g502"), device("g502x")]);
        let follows =
            |mice: &Mice| -> Vec<Follows> { mice.followers(&sync.look).iter().map(|one| one.follows).collect() };
        assert_eq!(follows(&mice), [Follows::Nearly(Pattern::Cycle)]);
        let tell = |mice: &mut Mice, result| {
            let device = "g502".to_owned();
            mice.done.send(Finished::Lit { device, result }).unwrap();
            mice.take_finished();
        };
        tell(&mut mice, Err("asleep".to_owned()));
        assert_eq!(follows(&mice), [Follows::Nearly(Pattern::Cycle)]);
        tell(&mut mice, Ok(Some(Follows::Not)));
        assert_eq!(follows(&mice), [Follows::Not]);
        assert!(mice.end_sync(), "its profile's light comes back when the service stops");
        assert!(!mice.end_sync());
    }
}
