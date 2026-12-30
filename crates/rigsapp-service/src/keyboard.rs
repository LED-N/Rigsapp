use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rigsapp_core::device_db::{DeviceDb, DeviceKind, DeviceSpec};
use rigsapp_core::game_reports;
use rigsapp_core::light_show::{Light, MAX_BRIGHTNESS, Show};
use rigsapp_core::light_sync::{Follower, Follows, Look as SharedLook, Pattern, Sync};
use rigsapp_core::matches::{Game, Look as MatchLook, Looks, Match};
use rigsapp_devices::keyboard::{self, Board, ColoursStored, KeyboardState, Look, Remembered, stage};
use rigsapp_devices::keys;
use rigsapp_devices::open::Family;
use rigsapp_devices::safeguards::{BackupPolicy, Safeguards, VendorCheck};
use rigsapp_devices::tuned::KeyTable;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::corsair_nxp as nxp;
use rigsapp_hid::key_colours::KeyColours;
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::protocol::{KeyPlace, KeyboardAbilities, KeyboardDetails, KeyboardEdit, KeyboardKey, ReplyBody};

use crate::app::{Notice, Wake};
use crate::devices::DeviceQueue;
use crate::light_player::Scene;
use crate::lights::{Lights, plays, synced_scene};
use crate::log;
use crate::matches::Choices;
use crate::mouse::Answer;
use crate::profiles::Reply;
use crate::words::pick;

/// Who waits for a reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Asker {
    client: ClientId,
    id: u32,
}

/// Colours and a brightness (`None`: Rigsapp never set it).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Picture {
    colours: KeyColours,
    brightness: Option<u8>,
    /// The keyboard's own lighting, which Rigsapp cannot read: `colours` are then all black.
    own: bool,
    /// The effects over the colours.
    show: Show,
}

impl Picture {
    /// The same on the keys of `spec` (the other LEDs are not the user's business).
    fn same(&self, other: &Self, spec: &DeviceSpec) -> bool {
        self.own == other.own
            && self.brightness == other.brightness
            && self.show == other.show
            && keys::same_on_keys(spec, &self.colours, &other.colours)
    }
}

/// What the service knows of a keyboard.
struct Known {
    spec: DeviceSpec,
    /// Its USB serial number, as Windows knows it.
    unit_id: Option<String>,
    firmware: String,
    /// The active profile, when it sets this keyboard's colours.
    profile: Option<String>,
    /// What the keyboard keeps showing: as read (the profile's colours or the stored ones, the
    /// remembered brightness), with the user's changes.
    kept: Picture,
    /// What is tried in RAM only, shown instead of `kept`.
    trial: Option<Picture>,
    /// Changes to `kept` not handed to the devices' thread yet.
    dirty: bool,
    /// Writes handed to it and not over.
    writes: usize,
    /// "Undo my changes" goes back to this.
    mark: Option<Picture>,
    /// A job showing `wanted` is queued.
    preview_queued: bool,
    /// The latest frame to show, for the job that shows it.
    wanted: Arc<Mutex<Option<Scene>>>,
    /// Why the last write failed, until another change or a write that succeeds.
    not_written: Option<String>,
    /// A profile was applied while a write was under way: what is known here is what the
    /// keyboard showed before. Nothing is changed on it any more, and it is forgotten once
    /// the write is over (a client then reads the keyboard again).
    stale: bool,
    /// The light it shows together with the other devices, instead of all this.
    synced: Option<SharedLook>,
    /// How it shows the matches of each game, over all this.
    matches: Looks,
    /// The games not found on this PC.
    missing_games: Vec<Game>,
}

/// The same on the keys of `spec`.
fn same_scene(one: &Scene, other: &Scene, spec: &DeviceSpec) -> bool {
    one.brightness == other.brightness
        && one.show == other.show
        && keys::same_on_keys(spec, &one.colours, &other.colours)
}

impl Known {
    fn new(read: Read) -> Self {
        let kept = read.picture();
        Self {
            spec: read.spec,
            unit_id: read.unit_id,
            firmware: read.state.firmware,
            profile: read.look.profile,
            kept,
            trial: None,
            dirty: false,
            writes: 0,
            mark: None,
            preview_queued: false,
            wanted: Arc::new(Mutex::new(None)),
            not_written: None,
            stale: false,
            synced: None,
            matches: Looks::default(),
            missing_games: missing_games(),
        }
    }

    fn update(&mut self, read: Read) {
        // "Undo my changes" stays offered to a page that asked for it, from what it shows now.
        let mut mark_again = false;
        // Another keyboard of the same model took its place: the changes waiting and the mark
        // were made for the other one.
        if read.unit_id != self.unit_id {
            log::line(format_args!(
                "Keyboard {}: another unit ({} instead of {}): changes not stored yet and the undo mark are dropped.",
                read.spec.id,
                read.unit_id.as_deref().unwrap_or("no serial"),
                self.unit_id.as_deref().unwrap_or("no serial"),
            ));
            self.dirty = false;
            self.trial = None;
            mark_again |= self.mark.take().is_some();
            self.not_written = None;
        }
        // The mark was what another profile (or none) showed.
        if read.look.profile != self.profile {
            mark_again |= self.mark.take().is_some();
        }
        // Changes on their way stay on top of what was read.
        if !self.pending() {
            self.kept = read.picture();
        }
        if mark_again {
            self.mark = Some(self.kept.clone());
        }
        self.spec = read.spec;
        self.unit_id = read.unit_id;
        self.firmware = read.state.firmware;
        self.profile = read.look.profile;
    }

    /// Changes wait to be stored, or are being stored.
    fn pending(&self) -> bool {
        self.dirty || self.writes > 0
    }

    fn plays_alone(&self) -> bool {
        Family::of(self.spec.protocol).plays_alone(&self.firmware)
    }

    /// The keyboard keeps its colours in its own memory.
    fn stores(&self) -> bool {
        Family::of(self.spec.protocol).stores_colours()
    }

    /// What the page shows.
    fn shown(&self) -> &Picture {
        self.trial.as_ref().unwrap_or(&self.kept)
    }

    fn can_undo(&self) -> bool {
        self.mark
            .as_ref()
            .is_some_and(|mark| !mark.same(&self.kept, &self.spec))
    }

    fn frame(&self) -> Scene {
        if let Some(look) = &self.synced {
            return synced_scene(&self.spec, look);
        }
        let shown = self.shown();
        Scene {
            colours: shown.colours.clone(),
            // Rigsapp must give one with a frame: full, as a keyboard left alone.
            brightness: shown.brightness.unwrap_or(nxp::MAX_BRIGHTNESS),
            own: shown.own,
            show: shown.show.clone(),
            in_step: false,
        }
    }
}

/// A keyboard as the devices' thread read it.
struct Read {
    spec: DeviceSpec,
    unit_id: Option<String>,
    state: KeyboardState,
    look: Look,
}

impl Read {
    /// What the keyboard keeps showing.
    fn picture(&self) -> Picture {
        let stored = self.state.stored.as_ref().map(|stored| &stored.colours);
        let colours = self.look.colours.as_ref().or(stored);
        Picture {
            colours: colours.cloned().unwrap_or_default(),
            brightness: self.look.brightness,
            own: colours.is_none(),
            show: if colours.is_none() {
                Show::default()
            } else {
                self.look.show.clone()
            },
        }
    }
}

/// What a write job did.
struct Written {
    /// `None`: the keyboard already stored these colours.
    stored: Result<Option<ColoursStored>, String>,
    /// The profile that took the colours and brightness, if one did; not tried when the
    /// colours could not be stored.
    remembered: Option<Result<Option<String>, String>>,
}

/// The results the devices' thread sends back. What was read is boxed (on the heap, as behind
/// a `std::unique_ptr`): it holds the colours of every LED twice, and an enum is as large as
/// its largest variant.
enum Finished {
    Read {
        asker: Asker,
        device: String,
        result: Result<Box<Read>, String>,
    },
    Previewed {
        device: String,
        result: Result<(), String>,
    },
    /// The light of every device, or the end of it.
    ShownOnce {
        device: String,
        result: Result<(), String>,
    },
    Written {
        device: String,
        written: Box<Written>,
        read: Result<Box<Read>, String>,
    },
}

/// The lighting of a keyboard while a program is in front, from the keyboard's own setup for
/// that program or else from the profile made for it.
#[derive(Debug, Default, PartialEq)]
struct InGame {
    setup: Option<Light>,
    profile: Option<Light>,
}

pub struct Keyboards {
    queue: DeviceQueue,
    wake: Wake,
    done: Sender<Finished>,
    finished: Receiver<Finished>,
    db: Option<DeviceDb>,
    /// `None`: the backup folder is not reachable, and nothing is stored.
    safeguards: Option<Arc<Mutex<Safeguards>>>,
    /// `None`: no place to remember (no `%APPDATA%`): nothing is stored either.
    remembered: Option<Remembered>,
    /// Checked as soon as a permanent change comes (the write checks again).
    vendor_app: VendorCheck,
    keyboards: BTreeMap<String, Known>,
    /// The keyboards of the base plugged in, as last listed.
    present: BTreeSet<String>,
    /// The keyboards forgotten while a page could undo its changes: marked again when read.
    marked: BTreeSet<String>,
    /// The keyboards with effects.
    lights: Lights,
    /// What the program in front has them show instead.
    in_game: BTreeMap<String, InGame>,
    /// The light every device shows together.
    sync: Sync,
    /// How each one shows matches.
    choices: Choices,
    /// The one being played, if any.
    match_played: Option<Match>,
    revision: u64,
}

impl Keyboards {
    pub fn start(queue: DeviceQueue, wake: Wake) -> Self {
        let safeguards = match Safeguards::for_user() {
            Ok(safeguards) => Some(safeguards.with_policy(BackupPolicy::OncePerUnit)),
            Err(error) => {
                log::line(format_args!(
                    "Keyboard: no backup folder ({error}): no colour will be stored in a keyboard."
                ));
                None
            }
        };
        let remembered = match Remembered::for_user() {
            Ok(remembered) => Some(remembered),
            Err(error) => {
                log::line(format_args!(
                    "Keyboard: {error}: no colour will be stored in a keyboard."
                ));
                None
            }
        };
        let mut keyboards = Self::new(
            queue,
            wake,
            safeguards,
            remembered,
            rigsapp_devices::vendor::running_vendor_app,
            Lights::new(),
        );
        keyboards.choices = Choices::load();
        keyboards
    }

    fn new(
        queue: DeviceQueue,
        wake: Wake,
        safeguards: Option<Safeguards>,
        remembered: Option<Remembered>,
        vendor_app: VendorCheck,
        lights: Lights,
    ) -> Self {
        let (done, finished) = mpsc::channel();
        let db = match DeviceDb::builtin() {
            Ok(db) => Some(db),
            Err(error) => {
                log::line(format_args!("Keyboard: device database not readable ({error})."));
                None
            }
        };
        Self {
            queue,
            wake,
            done,
            finished,
            db,
            safeguards: safeguards.map(|safeguards| Arc::new(Mutex::new(safeguards))),
            remembered,
            vendor_app,
            keyboards: BTreeMap::new(),
            present: BTreeSet::new(),
            marked: BTreeSet::new(),
            lights,
            in_game: BTreeMap::new(),
            sync: Sync::default(),
            choices: Choices::default(),
            match_played: None,
            revision: 0,
        }
    }

    /// Changes each time what a keyboard shows may have changed without a client asking: a
    /// client showing a keyboard reads it again.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn send(&self, job: impl FnOnce() -> Finished + Send + 'static) {
        send(&self.queue, &self.done, &self.wake, job);
    }

    fn spec(&self, device: &str) -> Result<DeviceSpec, String> {
        self.db
            .as_ref()
            .and_then(|db| rigsapp_devices::open::target_spec(db, device))
            .filter(|spec| spec.kind == DeviceKind::Keyboard)
            .ok_or_else(|| format!("\"{device}\" is not a keyboard of Rigsapp's device base"))
    }

    /// The vendor's program that runs, if any (a failure to look is no program).
    fn vendor_app_running(&self, spec: &DeviceSpec) -> Option<&'static str> {
        (self.vendor_app)(spec.vendor_id).ok().flatten()
    }

    /// Reads keyboard `device` again, for the page; answered once read.
    pub fn read(&mut self, client: ClientId, id: u32, device: &str) -> Answer {
        let spec = match self.spec(device) {
            Ok(spec) => spec,
            Err(message) => return error(message),
        };
        let Some(remembered) = self.remembered.clone() else {
            return error("%APPDATA% is not set: Rigsapp cannot tell what the keyboard should show".to_owned());
        };
        let asker = Asker { client, id };
        self.send(move || Finished::Read {
            asker,
            device: spec.id.clone(),
            result: read_keyboard(&spec.id, &remembered),
        });
        Answer::Later
    }

    /// A change asked by a client.
    pub fn edit(&mut self, device: &str, ram: bool, edit: &KeyboardEdit) -> Answer {
        let spec = match self.spec(device) {
            Ok(spec) => spec,
            Err(message) => return error(message),
        };
        if let KeyboardEdit::Match { game, look } = edit {
            return self.edit_match(&spec, *game, look.clone());
        }
        let vendor_app = self.vendor_app_running(&spec);
        let can_store = self.safeguards.is_some() && self.remembered.is_some();
        let Some(known) = self.keyboards.get_mut(&spec.id).filter(|known| !known.stale) else {
            return error(format!("{} is not read yet: ask for it first (`keyboard`)", spec.name));
        };
        // What the change is made on, and what it gives.
        let from = if ram { known.shown() } else { &known.kept };
        let mut next = from.clone();
        match edit {
            KeyboardEdit::Colour { keys: ids, color } => {
                let change = color
                    .parse::<Rgb>()
                    .and_then(|colour| keys::change_for_keys(&spec, ids, colour));
                match change {
                    Ok(change) => {
                        next.colours = keys::with_changes(&next.colours, &[change]);
                        next.own = false;
                        next.show.set_effect(ids, None);
                    }
                    Err(message) => return error(message),
                }
            }
            KeyboardEdit::Brightness { level } => {
                if *level > nxp::MAX_BRIGHTNESS {
                    return error(format!("brightness {level}: 0 to {}", nxp::MAX_BRIGHTNESS));
                }
                // The other keys would all go dark.
                if next.own {
                    return error(format!(
                        "the {} shows its own lighting: choose colours first",
                        spec.name
                    ));
                }
                next.brightness = Some(*level);
            }
            KeyboardEdit::OwnLighting => {
                if known.stores() {
                    return error(format!("no command gives the {} its lighting back", spec.name));
                }
                if let Some(profile) = &known.profile {
                    return error(format!("profile \"{profile}\" sets the colours of the {}", spec.name));
                }
                next = Picture {
                    colours: KeyColours::default(),
                    brightness: None,
                    own: true,
                    show: Show::default(),
                };
            }
            KeyboardEdit::Effect { .. } | KeyboardEdit::Reaction { .. } | KeyboardEdit::Idle { .. } => {
                if !plays(&spec) {
                    return error(format!("the {} shows still colours only", spec.name));
                }
                match edit {
                    KeyboardEdit::Effect { keys, .. } if keys.is_empty() => {
                        return error("no key chosen for the effect".to_owned());
                    }
                    KeyboardEdit::Effect { keys, effect } => next.show.set_effect(keys, effect.clone()),
                    KeyboardEdit::Reaction { reaction } => next.show.reaction = *reaction,
                    KeyboardEdit::Idle { idle } => next.show.idle = idle.clone(),
                    _ => {}
                }
                if let Err(message) = next.show.check(|key| spec.key(key).is_some()) {
                    return error(message);
                }
                // Its own lighting cannot be mixed with ours: the other keys go dark.
                next.own &= next.show.is_empty();
            }
            // Done above: it is no colour of the keyboard's.
            KeyboardEdit::Match { .. } => {}
            KeyboardEdit::EndTrial => {
                if known.trial.take().is_some() {
                    log::line(format_args!(
                        "Keyboard {}: what was tried in RAM only is dropped.",
                        spec.id
                    ));
                    preview(&self.queue, &self.done, &self.wake, &mut self.lights, known);
                }
                return Answer::Now(details_reply(known, vendor_app));
            }
            KeyboardEdit::Unknown => {
                return error("this version of the service does not know this change: restart the service".to_owned());
            }
        }
        if ram {
            if known.trial.is_none() {
                log::line(format_args!(
                    "Keyboard {}: changes tried in RAM only from now on.",
                    spec.id
                ));
            }
            if known.trial.as_ref() != Some(&next) {
                known.trial = Some(next);
                preview(&self.queue, &self.done, &self.wake, &mut self.lights, known);
            }
            return Answer::Now(details_reply(known, vendor_app));
        }
        if !can_store {
            return error(
                "Rigsapp has no folder for its backups or its settings: nothing can be stored (RAM only still works)"
                    .to_owned(),
            );
        }
        // The write checks again; refusing now tells the user at once.
        if let Some(app) = vendor_app {
            return error(format!(
                "{app} is running and may write its own colours: quit it first (RAM only still works)"
            ));
        }
        // A change to keep ends what was only tried.
        let tried = known.trial.take().is_some();
        if next == known.kept {
            if tried {
                preview(&self.queue, &self.done, &self.wake, &mut self.lights, known);
            }
            return Answer::Now(details_reply(known, vendor_app));
        }
        known.kept = next;
        known.dirty = true;
        known.not_written = None;
        preview(&self.queue, &self.done, &self.wake, &mut self.lights, known);
        Answer::NowAndWrite(details_reply(known, vendor_app))
    }

    /// What "undo my changes" goes back to, from now on: what the keyboard keeps showing.
    pub fn mark(&mut self, device: &str) -> Result<(), String> {
        let spec = self.spec(device)?;
        let known = self
            .keyboards
            .get_mut(&spec.id)
            .filter(|known| !known.stale)
            .ok_or_else(|| format!("{} is not read yet: ask for it first (`keyboard`)", spec.name))?;
        known.mark = Some(known.kept.clone());
        self.marked.remove(&spec.id);
        Ok(())
    }

    /// The colours and brightness back to the mark, stored a second later; what was tried in
    /// RAM only is dropped.
    pub fn undo(&mut self, device: &str) -> Answer {
        let spec = match self.spec(device) {
            Ok(spec) => spec,
            Err(message) => return error(message),
        };
        let vendor_app = self.vendor_app_running(&spec);
        let Some(known) = self.keyboards.get_mut(&spec.id).filter(|known| !known.stale) else {
            return error(format!("{} is not read yet: ask for it first (`keyboard`)", spec.name));
        };
        let tried = known.trial.take().is_some();
        let undone = match known.mark.clone() {
            Some(mark) if !mark.same(&known.kept, &spec) => {
                if let Some(app) = vendor_app {
                    return error(format!("{app} is running and may write its own colours: quit it first"));
                }
                known.kept = mark;
                known.dirty = true;
                known.not_written = None;
                log::line(format_args!("Keyboard {}: the changes are undone.", spec.id));
                true
            }
            _ => false,
        };
        if tried || undone {
            preview(&self.queue, &self.done, &self.wake, &mut self.lights, known);
        }
        let body = details_reply(known, vendor_app);
        if undone {
            Answer::NowAndWrite(body)
        } else {
            Answer::Now(body)
        }
    }

    /// The write timer fired: the changes waiting are handed to the devices' thread.
    pub fn write_pending(&mut self) {
        self.queue_writes();
    }

    /// Before the service stops: the changes waiting are stored now. Returns what to wait on
    /// (one message, once every write handed to the devices' thread is over), or `None` when
    /// nothing waits.
    pub fn flush(&mut self) -> Option<Receiver<()>> {
        self.queue_writes();
        // One without a thread keeps the last picture it was given: its own, then.
        let synced = std::mem::take(&mut self.sync);
        self.keyboards.values_mut().for_each(|known| known.synced = None);
        let mut lit = false;
        for device in self.present.clone() {
            if synced.look_of(&device).is_some()
                && let Ok(spec) = self.spec(&device)
                && !plays(&spec)
            {
                self.show_own_again(&spec);
                lit = true;
            }
        }
        if !lit && self.keyboards.values().all(|known| known.writes == 0) {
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
        for (device, known) in &mut self.keyboards {
            if !known.dirty {
                continue;
            }
            known.dirty = false;
            let (Some(safeguards), Some(remembered)) = (self.safeguards.clone(), self.remembered.clone()) else {
                log::line(format_args!(
                    "Keyboard {device}: changes dropped, no folder for the backups or the settings."
                ));
                continue;
            };
            known.writes += 1;
            let device = device.clone();
            let done = self.done.clone();
            let wake = Arc::clone(&self.wake);
            let unit = known.unit_id.clone();
            let kept = known.kept.clone();
            self.queue.run(move || {
                let (written, read) = match keyboard::open_keyboard(&device) {
                    Ok(mut opened) => {
                        let written = write(
                            opened.board.as_mut(),
                            &opened.spec,
                            unit.as_deref(),
                            &safeguards,
                            &remembered,
                            &kept,
                        );
                        let read = read_open(opened.board.as_mut(), &opened.spec, opened.unit_id.clone(), &remembered);
                        (Box::new(written), read)
                    }
                    Err(error) => (
                        Box::new(Written {
                            stored: Err(error.to_string()),
                            remembered: None,
                        }),
                        Err(error.to_string()),
                    ),
                };
                if done.send(Finished::Written { device, written, read }).is_ok() {
                    wake();
                }
            });
        }
    }

    /// The devices of the base plugged in, as last listed. A keyboard that left lost what it
    /// showed; one that came (back) shows its stored colours, or what the service shows again:
    /// the clients read it again.
    pub fn plugged(&mut self, devices: &[rigsapp_ipc::protocol::Device]) {
        let present: BTreeSet<String> = devices
            .iter()
            .filter_map(|device| self.spec(&device.id).ok())
            .map(|spec| spec.id)
            .collect();
        if present == self.present {
            return;
        }
        for gone in self.present.difference(&present) {
            if let Some(known) = self.keyboards.get_mut(gone)
                && known.trial.take().is_some()
            {
                log::line(format_args!(
                    "Keyboard {gone}: unplugged, what was tried in RAM only is gone."
                ));
            }
        }
        let came: Vec<String> = present.difference(&self.present).cloned().collect();
        for gone in self.present.difference(&present) {
            self.lights.gone(gone);
        }
        self.present = present;
        self.revision += 1;
        for device in came {
            self.follow(&device, true);
            self.show_match(&device);
        }
    }

    /// Has the thread of `device` show what is known or remembered of it, once it has an effect.
    /// `again`: something else was shown on the keyboard since.
    fn follow(&mut self, device: &str, again: bool) {
        let Ok(spec) = self.spec(device) else { return };
        if let Some(look) = self.sync.look_of(device) {
            return self.show_synced(&spec, &look, again);
        }
        if !plays(&spec) {
            return;
        }
        let known = self.keyboards.get(device).filter(|known| !known.stale);
        let scene = match (known, &self.remembered) {
            (Some(known), _) => known.frame(),
            (None, Some(remembered)) => match remembered.look(&spec) {
                Ok(look) => remembered_scene(look),
                Err(error) => {
                    log::line(format_args!(
                        "Keyboard {device}: what it showed is not known ({error})."
                    ));
                    return;
                }
            },
            (None, None) => return,
        };
        self.lights.everyday(&spec, scene);
        if again {
            self.lights.again(device);
        }
    }

    fn show_synced(&mut self, spec: &DeviceSpec, look: &SharedLook, again: bool) {
        let scene = synced_scene(spec, look);
        if plays(spec) {
            self.lights.start(spec);
            self.lights.everyday(spec, scene);
            if again {
                self.lights.again(&spec.id);
            }
            return;
        }
        self.show_once(spec, move |board, _| {
            show(board, &scene).map_err(|error| error.to_string())
        });
    }

    /// Has `job` light a keyboard without a thread of its own; it only reports a failure.
    fn show_once(
        &self,
        spec: &DeviceSpec,
        job: impl FnOnce(&mut dyn Board, Option<String>) -> Result<(), String> + Send + 'static,
    ) {
        let device = spec.id.clone();
        self.send(move || Finished::ShownOnce {
            result: keyboard::open_keyboard(&device)
                .map_err(|error| error.to_string())
                .and_then(|mut opened| job(opened.board.as_mut(), opened.unit_id.clone())),
            device,
        });
    }

    /// The light every device shows together: from now on over what each keyboard had, which
    /// comes back when it no longer follows. A game's own colours still come first.
    pub fn set_sync(&mut self, sync: &Sync) {
        let before = std::mem::replace(&mut self.sync, sync.clone());
        for (device, known) in &mut self.keyboards {
            known.synced = self.sync.look_of(device);
        }
        for device in self.present.clone() {
            let look = self.sync.look_of(&device);
            if look == before.look_of(&device) {
                continue;
            }
            match self.spec(&device) {
                Ok(spec) if look.is_none() && !plays(&spec) => self.show_own_again(&spec),
                _ => self.follow(&device, false),
            }
        }
    }

    /// Shows what is known of a keyboard without a thread of its own, or what it stores.
    fn show_own_again(&mut self, spec: &DeviceSpec) {
        if let Some(known) = self.keyboards.get_mut(&spec.id).filter(|known| !known.stale) {
            return preview(&self.queue, &self.done, &self.wake, &mut self.lights, known);
        }
        let Some(remembered) = self.remembered.clone() else {
            return;
        };
        let of = spec.clone();
        self.show_once(spec, move |board, unit| {
            let read = read_open(board, &of, unit, &remembered)?;
            show(board, &Known::new(*read).frame()).map_err(|error| error.to_string())
        });
    }

    /// The keyboards plugged in, as the light of every device sees them.
    pub fn followers(&self, look: &SharedLook) -> Vec<Follower> {
        let present = self.present.iter().filter_map(|device| self.spec(device).ok());
        present
            .map(|spec| Follower {
                follows: match self.keyboards.get(&spec.id) {
                    // One that only moves what it can by itself: something like it, or a still
                    // picture with the colour of each key.
                    Some(known) if known.plays_alone() && (look.scene.is_some() || look.pattern.moves()) => {
                        let show = stage::without_presses(&synced_scene(&spec, look).show);
                        match stage::own_effect(&spec, &show, false, MAX_BRIGHTNESS) {
                            None => Follows::Nearly(Pattern::Fixed),
                            Some(_) if look.scene.is_some() => Follows::Nearly(Pattern::Wave),
                            Some(_) => Follows::Exactly,
                        }
                    }
                    _ if look.scene.is_some() && !plays(&spec) => Follows::Nearly(Pattern::Fixed),
                    _ if plays(&spec) || !look.pattern.moves() => Follows::Exactly,
                    _ => Follows::Nearly(Pattern::Fixed),
                },
                id: spec.id,
                name: spec.name,
                kind: Some("keyboard".to_owned()),
                keeps_last: false,
            })
            .collect()
    }

    /// The colours were shown again from the files (the service starts, a keyboard came back):
    /// the effects go on over them.
    pub fn shown_again(&mut self) {
        for device in self.present.clone() {
            self.follow(&device, true);
        }
    }

    /// A keyboard plugged in can start an action of the user's from its own memory.
    pub fn play_by_themselves(&self) -> bool {
        let mut present = self.present.iter().filter_map(|device| self.spec(device).ok());
        present.any(|spec| Family::of(spec.protocol).onboard_profiles() > 0)
    }

    /// Keyboard `device` shows a profile of its own memory now: what Rigsapp shows on it, if
    /// anything, is shown again.
    pub fn show_again(&mut self, device: &str) {
        self.follow(device, true);
    }

    /// The keyboard's setup for the program in front has colours of its own, or (`None`) no
    /// longer.
    pub fn game_light(&mut self, device: &str, light: Option<&Light>) {
        self.in_game.entry(device.to_owned()).or_default().setup = light.cloned();
        self.show_game(device);
    }

    /// The same from the profile in use for the program in front, by keyboard.
    pub fn profile_lights(&mut self, lights: &BTreeMap<String, Light>) {
        for device in lights.keys() {
            self.in_game.entry(device.clone()).or_default();
        }
        let mut changed = Vec::new();
        for (device, game) in &mut self.in_game {
            let light = lights.get(device);
            if game.profile.as_ref() != light {
                game.profile = light.cloned();
                changed.push(device.clone());
            }
        }
        for device in changed {
            self.show_game(&device);
        }
    }

    fn show_game(&mut self, device: &str) {
        let light = self
            .in_game
            .get(device)
            .and_then(|game| game.setup.as_ref().or(game.profile.as_ref()))
            .cloned();
        let light = light.as_ref();
        let Some(spec) = self.spec(device).ok().filter(plays) else {
            return;
        };
        if light.is_some() && !self.lights.has(device) {
            // What comes back after the game.
            self.lights.start(&spec);
            self.follow(device, false);
        }
        self.lights.game(&spec, light);
    }

    /// How the keyboard shows the matches of a game: kept at once, whatever its profile and what is tried
    /// on it.
    fn edit_match(&mut self, spec: &DeviceSpec, game: Game, look: MatchLook) -> Answer {
        if !shows_matches(spec) {
            return error(format!("the {} cannot show a match", spec.name));
        }
        let Some(known) = self.keyboards.get_mut(&spec.id) else {
            return error(format!("{} is not read yet: ask for it first (`keyboard`)", spec.name));
        };
        if look.on && !self.choices.of(&spec.id).of(game).on {
            match game_reports::connect(game) {
                Ok(true) => log::line(format_args!(
                    "{} will tell its matches from its next start on: its file was written.",
                    game.name()
                )),
                Ok(false) => {}
                Err(message) => return error(message),
            }
        }
        if let Err(message) = self.choices.set(&spec.id, game, look) {
            return error(message);
        }
        self.revision += 1;
        known.matches = self.choices.of(&spec.id);
        self.show_match(&spec.id);
        Answer::Now(self.details(&spec.id))
    }

    /// The games whose matches a keyboard plugged in shows.
    pub fn wanted_matches(&self) -> BTreeSet<Game> {
        let looks = self.present.iter().map(|device| self.choices.of(device));
        looks.flat_map(|looks| looks.on().collect::<Vec<_>>()).collect()
    }

    /// The match now, or `None`: over.
    pub fn play_match(&mut self, game: Option<&Match>) {
        self.match_played = game.cloned();
        for device in self.present.clone() {
            self.show_match(&device);
        }
    }

    fn show_match(&mut self, device: &str) {
        let Some(spec) = self.spec(device).ok().filter(shows_matches) else {
            return;
        };
        let shown = self.match_played.clone().and_then(|game| {
            let look = self.choices.of(device).of(game.game());
            look.on.then_some((look, game))
        });
        if shown.is_some() && !self.lights.has(device) {
            // What comes back after the match.
            self.lights.start(&spec);
            self.follow(device, false);
        }
        self.lights.play_match(device, shown);
    }

    /// Someone may be looking at this PC: if not, nothing moves.
    pub fn screen_seen(&mut self, seen: bool) {
        self.lights.seen(seen);
    }

    /// A lighting reacts to the keys now: they must be read.
    pub fn wants_presses(&self) -> bool {
        self.lights
            .wants_presses(|device| self.keyboards.get(device).is_some_and(Known::plays_alone))
    }

    /// The key that types HID usage `usage` was pressed on the keyboard of these USB IDs.
    pub fn pressed(&self, ids: (u16, u16), usage: u8) {
        self.lights.pressed(ids, usage);
    }

    /// A profile is about to be applied (the caller queues it right after): the changes that
    /// wait are stored first, ahead of it on the devices' thread. They were made on what the
    /// profile before showed, and go to that profile if it sets the keyboard. From now on
    /// nothing known here is shown or changed: the new profile decides.
    pub fn profile_applying(&mut self) {
        self.queue_writes();
        self.set_aside();
    }

    /// A profile was applied: the keyboards show something else than the service knew. They
    /// are forgotten (one that is being written, once it is) until a client reads them again.
    pub fn profile_applied(&mut self) {
        self.set_aside();
        self.keyboards.retain(|_, known| known.writes > 0);
        self.revision += 1;
        self.shown_again();
    }

    /// What is known of each keyboard is what it showed before a profile: nothing of it is
    /// shown, changed or stored any more.
    fn set_aside(&mut self) {
        for (device, known) in &mut self.keyboards {
            known.stale = true;
            known.trial = None;
            *lock(&known.wanted) = None;
            if known.dirty {
                known.dirty = false;
                log::line(format_args!(
                    "Keyboard {device}: a profile was applied, the changes not stored yet are dropped."
                ));
            }
            if known.mark.take().is_some() {
                self.marked.insert(device.clone());
            }
        }
    }

    /// What the devices' thread finished since the last call: the replies to send, and what the
    /// user should know. The log says the rest.
    pub fn take_finished(&mut self) -> (Vec<Reply>, Vec<Notice>) {
        let mut replies = Vec::new();
        let mut notices = Vec::new();
        while let Ok(finished) = self.finished.try_recv() {
            match finished {
                Finished::Read { asker, device, result } => {
                    let body = match result {
                        Ok(read) => {
                            self.update(&device, *read);
                            self.details(&device)
                        }
                        Err(message) => {
                            log::line(format_args!("Keyboard {device} not read: {message}"));
                            ReplyBody::Error { message }
                        }
                    };
                    replies.push(reply(asker, body));
                }
                Finished::Previewed { device, result } => {
                    if let Err(error) = result {
                        log::line(format_args!(
                            "Keyboard {device}: the change could not be shown at once ({error})."
                        ));
                    }
                    let Some(known) = self.keyboards.get_mut(&device) else {
                        continue;
                    };
                    known.preview_queued = false;
                    if lock(&known.wanted).is_some() {
                        queue_preview(&self.queue, &self.done, &self.wake, known);
                    }
                }
                Finished::ShownOnce { device, result } => {
                    if let Err(error) = result {
                        log::line(format_args!(
                            "Keyboard {device}: the light of every device is not shown ({error})."
                        ));
                    }
                }
                Finished::Written { device, written, read } => {
                    notices.extend(self.written(&device, *written, read));
                    self.revision += 1;
                }
            }
        }
        (replies, notices)
    }

    fn update(&mut self, device: &str, read: Read) {
        // Set aside by a profile and not being written: read afresh, as one never read.
        if self
            .keyboards
            .get(device)
            .is_some_and(|known| known.stale && known.writes == 0)
        {
            self.keyboards.remove(device);
        }
        match self.keyboards.get_mut(device) {
            Some(known) => known.update(read),
            None => {
                log::line(format_args!(
                    "Keyboard {device}: firmware {}, unit {}, {}; brightness {}.",
                    read.state.firmware,
                    read.unit_id.as_deref().unwrap_or("without a serial"),
                    match &read.look.profile {
                        Some(profile) => format!("colours of profile \"{profile}\""),
                        None if read.look.colours.is_some() => "the colours remembered".to_owned(),
                        None if read.state.stored.is_none() => "its own lighting".to_owned(),
                        None => "its stored colours".to_owned(),
                    },
                    match read.look.brightness {
                        Some(level) => level.to_string(),
                        None => "never set by Rigsapp".to_owned(),
                    },
                ));
                let mut known = Known::new(read);
                known.matches = self.choices.of(device);
                known.synced = self.sync.look_of(device);
                self.keyboards.insert(device.to_owned(), known);
            }
        }
        // The page that could undo its changes still can, from what the keyboard shows now.
        if let Some(known) = self.keyboards.get_mut(device).filter(|known| !known.stale)
            && self.marked.remove(device)
            && known.mark.is_none()
        {
            known.mark = Some(known.kept.clone());
        }
    }

    fn details(&self, device: &str) -> ReplyBody {
        match self.keyboards.get(device) {
            Some(known) => details_reply(known, self.vendor_app_running(&known.spec)),
            None => ReplyBody::Error {
                message: format!("keyboard \"{device}\" is not read"),
            },
        }
    }

    fn written(&mut self, device: &str, written: Written, read: Result<Box<Read>, String>) -> Vec<Notice> {
        let mut notices = Vec::new();
        let mut failed = None;
        let stores = self.keyboards.get(device).is_none_or(Known::stores);
        match written.stored {
            Ok(Some(stored)) => {
                let backup = if stored.backup.fresh {
                    "backup taken now"
                } else {
                    "backup taken earlier"
                };
                let result = if stored.read_back {
                    "read back identical"
                } else {
                    "already up to date"
                };
                log::line(format_args!(
                    "Keyboard {device}: colours stored ({} LEDs changed, {result}; {backup}: {}).",
                    stored.changed(),
                    stored.backup.path.display()
                ));
            }
            Ok(None) if !stores => {}
            Ok(None) => log::line(format_args!(
                "Keyboard {device}: the keyboard already stored these colours."
            )),
            Err(error) => {
                log::line(format_args!("Keyboard {device}: colours not stored: {error}"));
                notices.push(Notice::failed(
                    pick("Keyboard colors not saved", "Couleurs du clavier non enregistrées"),
                    &error,
                ));
                failed = Some(error);
            }
        }
        match written.remembered {
            Some(Ok(Some(profile))) => log::line(format_args!(
                "Keyboard {device}: profile \"{profile}\" has these colours and this brightness."
            )),
            Some(Ok(None)) => log::line(format_args!("Keyboard {device}: what it cannot store is remembered.")),
            Some(Err(error)) => {
                log::line(format_args!("Keyboard {device}: not remembered by Rigsapp: {error}"));
                notices.push(Notice::failed(
                    pick("Keyboard settings not remembered", "Réglages du clavier non retenus"),
                    &error,
                ));
                failed = Some(error);
            }
            None => {}
        }
        let Some(known) = self.keyboards.get_mut(device) else {
            return notices;
        };
        known.writes = known.writes.saturating_sub(1);
        if known.stale {
            // A profile was applied since: what was read here may be older than it.
            if known.writes == 0 {
                self.keyboards.remove(device);
            }
            return notices;
        }
        let before = known.frame();
        match read {
            Ok(read) => known.update(*read),
            Err(error) => log::line(format_args!(
                "Keyboard {device}: not read again after storing ({error})."
            )),
        }
        // Told to the clients until another change, or a write that succeeds.
        if failed.is_some() || !known.dirty {
            known.not_written = failed;
        }
        // What was shown at once and then not kept is still what the keyboard shows: it is
        // made to show the page again, as it is now. (On its keys: the LEDs no key has are
        // not shown, and a profile's picture leaves them off where the keyboard's does not.)
        if !same_scene(&known.frame(), &before, &known.spec) {
            preview(&self.queue, &self.done, &self.wake, &mut self.lights, known);
        }
        notices
    }
}

/// Queues `job` and sends its result back to the tray.
fn send(queue: &DeviceQueue, done: &Sender<Finished>, wake: &Wake, job: impl FnOnce() -> Finished + Send + 'static) {
    let done = done.clone();
    let wake = Arc::clone(wake);
    queue.run(move || {
        if done.send(job()).is_ok() {
            wake();
        }
    });
}

/// Shows the page of `known` on the keyboard, with the latest changes: a job already queued
/// shows them, and only one is queued at a time (a colour dragged sends many changes).
fn preview(queue: &DeviceQueue, done: &Sender<Finished>, wake: &Wake, lights: &mut Lights, known: &mut Known) {
    if known.stale {
        return;
    }
    let frame = known.frame();
    if plays(&known.spec) && lights.everyday(&known.spec, frame.clone()) {
        // Its own thread shows it; nothing older must come after.
        *lock(&known.wanted) = None;
        return;
    }
    *lock(&known.wanted) = Some(frame);
    queue_preview(queue, done, wake, known);
}

/// Queues the job that shows `known.wanted`, unless one is queued already.
fn queue_preview(queue: &DeviceQueue, done: &Sender<Finished>, wake: &Wake, known: &mut Known) {
    if known.preview_queued {
        return;
    }
    known.preview_queued = true;
    let wanted = Arc::clone(&known.wanted);
    let device = known.spec.id.clone();
    send(queue, done, wake, move || {
        // Taken before the keyboard is opened: one that cannot be is not tried in a loop.
        let frame = lock(&wanted).take();
        let result = match frame {
            Some(frame) => keyboard::open_keyboard(&device)
                .and_then(|mut opened| show(opened.board.as_mut(), &frame))
                .map_err(|error| error.to_string()),
            None => Ok(()),
        };
        Finished::Previewed { device, result }
    });
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic elsewhere left the value as it was: still usable.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn error(message: String) -> Answer {
    Answer::Now(ReplyBody::Error { message })
}

fn reply(asker: Asker, body: ReplyBody) -> Reply {
    Reply {
        client: asker.client,
        id: asker.id,
        body,
    }
}

/// On the devices' thread: opens keyboard `device` and reads it.
fn read_keyboard(device: &str, remembered: &Remembered) -> Result<Box<Read>, String> {
    let mut opened = keyboard::open_keyboard(device).map_err(|error| error.to_string())?;
    read_open(opened.board.as_mut(), &opened.spec, opened.unit_id.clone(), remembered)
}

fn show(board: &mut dyn Board, frame: &Scene) -> Result<(), rigsapp_devices::Error> {
    if frame.own {
        board.release()
    } else {
        board.show(&frame.colours, frame.brightness)
    }
}

/// What `look` has the keyboard show; it stores nothing itself.
fn remembered_scene(look: Look) -> Scene {
    match look.colours {
        None => Scene::own(),
        Some(colours) => Scene {
            colours,
            brightness: look.brightness.unwrap_or(nxp::MAX_BRIGHTNESS),
            own: false,
            show: look.show,
            in_step: false,
        },
    }
}

fn read_open(
    board: &mut dyn Board,
    spec: &DeviceSpec,
    unit_id: Option<String>,
    remembered: &Remembered,
) -> Result<Box<Read>, String> {
    let state = board.state().map_err(|error| error.to_string())?;
    let look = remembered.look(spec).map_err(|error| error.to_string())?;
    Ok(Box::new(Read {
        spec: spec.clone(),
        unit_id,
        state,
        look,
    }))
}

/// On the devices' thread: stores the colours of `kept` in the keyboard (its keys only: the
/// LEDs no key has stay as stored), then has Rigsapp remember what the keyboard cannot.
fn write(
    board: &mut dyn Board,
    spec: &DeviceSpec,
    unit_id: Option<&str>,
    safeguards: &Mutex<Safeguards>,
    remembered: &Remembered,
    kept: &Picture,
) -> Written {
    if kept.own {
        return Written {
            stored: Ok(None),
            remembered: Some(
                remembered
                    .forget(spec)
                    .map(|()| None)
                    .map_err(|error| error.to_string()),
            ),
        };
    }
    let changes = keys::picture_changes(spec, &kept.colours);
    let stored = board
        .store(spec, unit_id, &mut lock(safeguards), &changes)
        .map_err(|error| error.to_string());
    let remembered = stored.is_ok().then(|| {
        remembered
            .remember(spec, &kept.colours, kept.brightness, &kept.show)
            .map_err(|error| error.to_string())
    });
    Written { stored, remembered }
}

fn details_reply(known: &Known, vendor_app: Option<&'static str>) -> ReplyBody {
    ReplyBody::Keyboard(details(known, vendor_app))
}

fn abilities(spec: &DeviceSpec) -> KeyboardAbilities {
    let Some(board) = KeyTable::of(spec).map(|table| table.board()) else {
        return KeyboardAbilities {
            // The others that store nothing take theirs back.
            own_lighting: !Family::of(spec.protocol).stores_colours(),
            ..KeyboardAbilities::default()
        };
    };
    KeyboardAbilities {
        depth: board.has_depths(),
        second: board.has_second(),
        tap: board.has_tap(),
        actions: !board.rebindable().is_empty(),
        screen: board.has_screen(),
        memory: board.has_memory(),
        own_lighting: board.has_own_lighting(),
    }
}

fn shows_matches(spec: &DeviceSpec) -> bool {
    plays(spec) && Looks::fit(spec.keys.iter().map(|key| key.id.as_str()))
}

/// Those that must be asked to tell their matches, and are not found on this PC.
fn missing_games() -> Vec<Game> {
    let is_missing = |game: &Game| game.must_be_connected() && game_reports::connected(*game).is_none();
    Game::ALL.into_iter().filter(is_missing).collect()
}

fn details(known: &Known, vendor_app: Option<&'static str>) -> KeyboardDetails {
    let shown = known.shown();
    let area = known.spec.key_area();
    KeyboardDetails {
        device: known.spec.id.clone(),
        name: known.spec.name.clone(),
        firmware: known.firmware.clone(),
        width: area.map(|(width, _)| width),
        height: area.map(|(_, height)| height),
        keys: known
            .spec
            .keys
            .iter()
            .map(|key| KeyboardKey {
                key: key.id.clone(),
                name: key.name.clone(),
                fr: key.fr.clone(),
                label: key.label().to_owned(),
                group: key.group.clone(),
                place: key.at.as_ref().map(|at| KeyPlace {
                    x: at.x,
                    y: at.y,
                    w: at.w,
                    h: at.h,
                }),
                color: shown.colours.get(key.led).unwrap_or(Rgb::BLACK).to_string(),
            })
            .collect(),
        stores: known.stores(),
        own_lighting: shown.own,
        tuned: KeyTable::of(&known.spec).is_some(),
        can: abilities(&known.spec),
        untested: known.spec.untested,
        onboard: Family::of(known.spec.protocol).onboard_profiles(),
        effects: plays(&known.spec),
        plays_alone: known.plays_alone(),
        matches: shows_matches(&known.spec).then(|| known.matches.clone()),
        missing_games: known.missing_games.clone(),
        show: shown.show.clone(),
        brightness: shown.brightness,
        max_brightness: nxp::MAX_BRIGHTNESS,
        profile: known.profile.clone(),
        trial: known.trial.is_some(),
        pending: known.pending(),
        can_undo: known.can_undo(),
        not_written: known.not_written.clone(),
        vendor_app: vendor_app.map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use rigsapp_hid::corsair_nxp::CorsairNxpDevice;
    use rigsapp_hid::fake::{SimulatedApex, SimulatedKeyboard};
    use rigsapp_hid::steelseries_apex::ApexDevice;
    use rigsapp_ipc::protocol::Device;

    use super::*;
    use crate::devices::DeviceThread;

    const CLIENT: ClientId = ClientId(4);
    const UNIT: &str = "1700A01AAF0E98A8596A5A8FF5001BC1";

    fn no_vendor_app(_: u16) -> Result<Option<&'static str>, rigsapp_devices::Error> {
        Ok(None)
    }

    fn icue_runs(_: u16) -> Result<Option<&'static str>, rigsapp_devices::Error> {
        Ok(Some("iCUE"))
    }

    /// A folder of the test's own (backups, profiles, Rigsapp's file), removed at the end.
    struct Place(PathBuf);

    impl Place {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!("rigsapp-service-keyboard-test-{}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }

        fn remembered(&self) -> Remembered {
            Remembered::new(self.0.join("profiles"), self.0.join("devices.toml"))
        }

        fn safeguards(&self, tag: &str) -> Safeguards {
            Safeguards::new(
                self.0.join("backups"),
                no_vendor_app,
                format!(r"Local\Rigsapp.Test-{}-service-keyboard-{tag}", std::process::id()),
            )
            .with_policy(BackupPolicy::OncePerUnit)
        }

        /// A profile that sets the K70's colours, made the active one.
        fn activate_profile(&self, name: &str, text: &str) {
            let folder = self.0.join("profiles");
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(format!("{name}.toml")), text).unwrap();
            fs::write(folder.join("active.txt"), name).unwrap();
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Keyboards whose jobs are all dropped (the devices' thread is stopped): nothing ever
    /// reaches a real keyboard. The results are handed in as the devices' thread would.
    fn keyboards(place: &Place, tag: &str, vendor_app: VendorCheck) -> Keyboards {
        let mut thread = DeviceThread::start().unwrap();
        thread.stop();
        Keyboards::new(
            thread.queue(),
            Arc::new(|| {}),
            Some(place.safeguards(tag)),
            Some(place.remembered()),
            vendor_app,
            Lights::recorded(),
        )
    }

    fn spec() -> DeviceSpec {
        DeviceDb::builtin().unwrap().find_id("k70").unwrap().clone()
    }

    fn device(keyboard: SimulatedKeyboard) -> CorsairNxpDevice<SimulatedKeyboard> {
        CorsairNxpDevice::without_pauses(keyboard)
    }

    fn read_of(nxp: &mut CorsairNxpDevice<SimulatedKeyboard>, place: &Place) -> Box<Read> {
        read_open(nxp, &spec(), Some(UNIT.to_owned()), &place.remembered()).unwrap()
    }

    /// Reads the simulated K70 into `keyboards`, as a client's `keyboard` request does.
    fn read(
        keyboards: &mut Keyboards,
        nxp: &mut CorsairNxpDevice<SimulatedKeyboard>,
        place: &Place,
    ) -> KeyboardDetails {
        assert_eq!(keyboards.read(CLIENT, 1, "K70"), Answer::Later);
        keyboards
            .done
            .send(Finished::Read {
                asker: Asker { client: CLIENT, id: 1 },
                device: "k70".to_owned(),
                result: Ok(read_of(nxp, place)),
            })
            .unwrap();
        let (replies, notices) = keyboards.take_finished();
        assert!(notices.is_empty());
        assert_eq!((replies.len(), replies[0].client, replies[0].id), (1, CLIENT, 1));
        keyboard_details(&replies[0].body)
    }

    fn keyboard_details(body: &ReplyBody) -> KeyboardDetails {
        match body {
            ReplyBody::Keyboard(details) => details.clone(),
            other => panic!("keyboard details: {other:?}"),
        }
    }

    fn colour(keys: &[&str], color: &str) -> KeyboardEdit {
        KeyboardEdit::Colour {
            keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            color: color.to_owned(),
        }
    }

    fn kept(answer: Answer) -> KeyboardDetails {
        match answer {
            Answer::NowAndWrite(body) => keyboard_details(&body),
            other => panic!("a change to store: {other:?}"),
        }
    }

    fn now(answer: Answer) -> KeyboardDetails {
        match answer {
            Answer::Now(body) => keyboard_details(&body),
            other => panic!("answered at once, nothing to store: {other:?}"),
        }
    }

    fn refused(answer: Answer) -> String {
        match answer {
            Answer::Now(ReplyBody::Error { message }) => message,
            other => panic!("refused: {other:?}"),
        }
    }

    fn colour_of(details: &KeyboardDetails, key: &str) -> String {
        details
            .keys
            .iter()
            .find(|each| each.key == key)
            .unwrap_or_else(|| panic!("key {key}"))
            .color
            .clone()
    }

    /// Does what the write job does, on the simulated keyboard, and hands its result in.
    fn write_now(
        keyboards: &mut Keyboards,
        nxp: &mut CorsairNxpDevice<SimulatedKeyboard>,
        place: &Place,
    ) -> Vec<Notice> {
        keyboards.write_pending();
        let known = &keyboards.keyboards["k70"];
        assert!(!known.dirty && known.writes == 1);
        let safeguards = keyboards.safeguards.clone().unwrap();
        let written = write(nxp, &spec(), Some(UNIT), &safeguards, &place.remembered(), &known.kept);
        keyboards
            .done
            .send(Finished::Written {
                device: "k70".to_owned(),
                written: Box::new(written),
                read: Ok(read_of(nxp, place)),
            })
            .unwrap();
        let (replies, notices) = keyboards.take_finished();
        assert!(replies.is_empty());
        notices
    }

    #[test]
    fn shows_the_keyboard_as_read() {
        let place = Place::new("read");
        let mut keyboards = keyboards(&place, "read", no_vendor_app);
        assert!(refused(keyboards.read(CLIENT, 1, "g502")).contains("not a keyboard"));
        assert!(refused(keyboards.edit("k70", false, &colour(&["a"], "FF0000"))).contains("not read yet"));
        assert!(keyboards.mark("k70").is_err());

        let mut stored = SimulatedKeyboard::k70();
        stored.stored.colours = KeyColours::uniform(Rgb::new(0x10, 0x20, 0x30));
        let mut nxp = device(stored);
        let details = read(&mut keyboards, &mut nxp, &place);
        assert_eq!((details.device.as_str(), details.firmware.as_str()), ("k70", "3.08"));
        assert_eq!((details.width, details.height), (Some(22.5), Some(7.75)));
        assert_eq!(details.keys.len(), 113);
        assert!(
            details
                .keys
                .iter()
                .all(|key| key.color == "102030" && key.place.is_some())
        );
        let escape = &details.keys[0];
        assert_eq!(
            (escape.key.as_str(), escape.fr.as_deref(), escape.label.as_str()),
            ("esc", Some("Échap"), "Échap")
        );
        assert_eq!((details.brightness, details.max_brightness), (None, 3));
        assert_eq!(details.profile, None);
        assert!(!details.trial && !details.pending && !details.can_undo);
        assert_eq!((details.not_written, details.vendor_app), (None, None));
        // Reading shows nothing on the keyboard.
        assert_eq!(nxp.transport().frames_shown, 0);
    }

    /// The results of the devices' thread for an Apex: read, or written then read.
    fn apex_results(keyboards: &mut Keyboards, apex: &mut ApexDevice<SimulatedApex>, place: &Place, write_first: bool) {
        let spec = DeviceDb::builtin().unwrap().find_id("apex").unwrap().clone();
        let written = write_first.then(|| {
            keyboards.write_pending();
            let known = &keyboards.keyboards["apex"];
            assert_eq!(known.writes, 1);
            let safeguards = keyboards.safeguards.clone().unwrap();
            Box::new(write(apex, &spec, None, &safeguards, &place.remembered(), &known.kept))
        });
        let device = "apex".to_owned();
        let read = read_open(apex, &spec, None, &place.remembered());
        let finished = match written {
            Some(written) => Finished::Written { device, written, read },
            None => Finished::Read {
                asker: Asker { client: CLIENT, id: 1 },
                device,
                result: read,
            },
        };
        keyboards.done.send(finished).unwrap();
        assert!(keyboards.take_finished().1.is_empty());
    }

    /// Shows on the simulated keyboard what the preview job would.
    fn preview_now(keyboards: &Keyboards, apex: &mut ApexDevice<SimulatedApex>) {
        let frame = lock(&keyboards.keyboards["apex"].wanted)
            .take()
            .expect("a frame to show");
        show(apex, &frame).unwrap();
    }

    #[test]
    fn a_keyboard_that_stores_nothing_is_lit_and_remembered() {
        let place = Place::new("apex");
        let mut keyboards = keyboards(&place, "apex", no_vendor_app);
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3());
        apex_results(&mut keyboards, &mut apex, &place, false);
        keyboards.mark("apex").unwrap();
        let details = keyboard_details(&keyboards.details("apex"));
        assert!(details.own_lighting && !details.stores);
        assert_eq!((details.firmware.as_str(), details.keys.len()), ("1.19.7", 86));
        assert!(!apex.transport().direct, "reading leaves its lighting alone");
        // A brightness alone would turn every key off.
        assert!(
            refused(keyboards.edit("apex", false, &KeyboardEdit::Brightness { level: 1 })).contains("own lighting")
        );

        // Tried in RAM, then its own lighting again.
        assert!(now(keyboards.edit("apex", true, &colour(&["a"], "FF0000"))).trial);
        preview_now(&keyboards, &mut apex);
        assert_eq!(apex.transport().keys[&0x14], Rgb::new(0xFF, 0, 0));
        assert!(now(keyboards.edit("apex", true, &KeyboardEdit::EndTrial)).own_lighting);
        preview_now(&keyboards, &mut apex);
        assert!(!apex.transport().direct);

        // Kept: shown and remembered, nothing written to the keyboard.
        assert!(!kept(keyboards.edit("apex", false, &colour(&["a"], "FF0000"))).own_lighting);
        kept(keyboards.edit("apex", false, &KeyboardEdit::Brightness { level: 2 }));
        preview_now(&keyboards, &mut apex);
        apex_results(&mut keyboards, &mut apex, &place, true);
        let details = keyboard_details(&keyboards.details("apex"));
        assert!(!details.pending && details.can_undo && details.not_written.is_none());
        assert_eq!(
            (colour_of(&details, "a").as_str(), details.brightness),
            ("FF0000", Some(2))
        );
        assert_eq!(apex.transport().keys[&0x14], Rgb::new(102, 0, 0));
        assert!(place.0.join("devices.toml").exists() && !place.0.join("backups").exists());

        // Undone, or asked for: its own lighting, nothing remembered.
        assert!(kept(keyboards.undo("apex")).own_lighting);
        preview_now(&keyboards, &mut apex);
        apex_results(&mut keyboards, &mut apex, &place, true);
        assert!(!apex.transport().direct);
        kept(keyboards.edit("apex", false, &colour(&["a"], "00FF00")));
        assert!(kept(keyboards.edit("apex", false, &KeyboardEdit::OwnLighting)).own_lighting);
        apex_results(&mut keyboards, &mut apex, &place, true);
        let spec = DeviceDb::builtin().unwrap().find_id("apex").unwrap().clone();
        assert_eq!(place.remembered().look(&spec).unwrap(), Look::default());
        assert!(apex.transport().unknown.is_empty());
    }

    #[test]
    fn keeps_changes_until_they_are_stored() {
        let place = Place::new("store");
        let mut keyboards = keyboards(&place, "store", no_vendor_app);
        let mut nxp = device(SimulatedKeyboard::k70());
        read(&mut keyboards, &mut nxp, &place);
        keyboards.mark("k70").unwrap();

        let details = kept(keyboards.edit("k70", false, &colour(&["z", "q", "s", "d"], "ff0000")));
        assert_eq!(
            (colour_of(&details, "z"), colour_of(&details, "a")),
            ("FF0000".to_owned(), "000000".to_owned())
        );
        assert!(details.pending && details.can_undo);
        // The frame to show waits for the devices' thread (dropped here).
        let frame = lock(&keyboards.keyboards["k70"].wanted).clone().unwrap();
        assert_eq!(frame.brightness, 3, "never set: full");
        assert_eq!(
            frame.colours.get(spec().key("z").unwrap().led),
            Some(Rgb::new(0xFF, 0, 0))
        );

        // The same again: nothing more to store. Mistakes are refused.
        now(keyboards.edit("k70", false, &colour(&["z"], "FF0000")));
        assert!(refused(keyboards.edit("k70", false, &colour(&["nope"], "FF0000"))).contains("nope"));
        assert!(refused(keyboards.edit("k70", false, &colour(&["z"], "red"))).contains("red"));
        assert!(refused(keyboards.edit("k70", false, &colour(&[], "FF0000"))).contains("no key"));
        assert!(refused(keyboards.edit("k70", false, &KeyboardEdit::Brightness { level: 4 })).contains("0 to 3"));
        assert!(refused(keyboards.edit("k70", false, &KeyboardEdit::Unknown)).contains("restart"));

        let details = kept(keyboards.edit("k70", false, &KeyboardEdit::Brightness { level: 1 }));
        assert_eq!(details.brightness, Some(1));

        // Read again meanwhile (the keyboard unchanged): the changes stay on top.
        let details = read(&mut keyboards, &mut nxp, &place);
        assert_eq!(
            (colour_of(&details, "z"), details.brightness),
            ("FF0000".to_owned(), Some(1))
        );
        assert!(details.pending);

        // The timer: stored in the keyboard, the brightness remembered by Rigsapp.
        assert!(write_now(&mut keyboards, &mut nxp, &place).is_empty());
        assert_eq!(keyboards.revision(), 1);
        let keyboard = nxp.transport();
        assert_eq!(keyboard.stored_writes, 3);
        assert_eq!(
            keyboard.stored.colours.get(spec().key("z").unwrap().led),
            Some(Rgb::new(0xFF, 0, 0))
        );
        assert!(keyboard.unknown.is_empty());
        assert_eq!(place.remembered().look(&spec()).unwrap().brightness, Some(1));
        assert_eq!(fs::read_dir(place.0.join("backups")).unwrap().count(), 1);
        let details = keyboard_details(&keyboards.details("k70"));
        assert!(!details.pending && details.can_undo);
        assert_eq!(
            (colour_of(&details, "z"), details.brightness),
            ("FF0000".to_owned(), Some(1))
        );

        // Undo: back to the mark, stored again; the brightness is forgotten again.
        let details = kept(keyboards.undo("k70"));
        assert_eq!(
            (colour_of(&details, "z"), details.brightness),
            ("000000".to_owned(), None)
        );
        assert!(!details.can_undo);
        assert!(write_now(&mut keyboards, &mut nxp, &place).is_empty());
        assert_eq!(nxp.transport().stored.colours, KeyColours::default());
        assert_eq!(place.remembered().look(&spec()).unwrap(), Look::default());
        // One backup per keyboard and per run of the service.
        assert_eq!(fs::read_dir(place.0.join("backups")).unwrap().count(), 1);
        now(keyboards.undo("k70"));
    }

    #[test]
    fn the_active_profile_takes_the_changes_too() {
        let place = Place::new("profile");
        place.activate_profile(
            "jeu",
            "[device.k70]\nbrightness = 2\ncolours = [[\"all\", \"202020\"], [\"z,q,s,d\", \"FF0000\"]]\n",
        );
        let mut keyboards = keyboards(&place, "profile", no_vendor_app);
        // The keyboard stores something else: the profile is what it shows.
        let mut stored = SimulatedKeyboard::k70();
        stored.stored.colours = KeyColours::uniform(Rgb::new(0, 0, 0xFF));
        let mut nxp = device(stored);
        let details = read(&mut keyboards, &mut nxp, &place);
        assert_eq!(details.profile.as_deref(), Some("jeu"));
        assert_eq!(
            (colour_of(&details, "z"), colour_of(&details, "a")),
            ("FF0000".to_owned(), "202020".to_owned())
        );
        assert_eq!(details.brightness, Some(2));

        kept(keyboards.edit("k70", false, &colour(&["a"], "00FF00")));
        assert!(write_now(&mut keyboards, &mut nxp, &place).is_empty());
        // Stored in the keyboard and written to the profile.
        let look = place.remembered().look(&spec()).unwrap();
        let led = spec().key("a").unwrap().led;
        assert_eq!(look.colours.unwrap().get(led), Some(Rgb::new(0, 0xFF, 0)));
        assert_eq!(nxp.transport().stored.colours.get(led), Some(Rgb::new(0, 0xFF, 0)));
        assert_eq!(
            nxp.transport().stored.colours.get(spec().key("z").unwrap().led),
            Some(Rgb::new(0xFF, 0, 0))
        );
        assert!(!place.0.join("devices.toml").exists());

        // Another profile applied: the service forgets what it knew, the clients read again.
        let revision = keyboards.revision();
        keyboards.profile_applied();
        assert_eq!(keyboards.revision(), revision + 1);
        assert!(refused(keyboards.edit("k70", false, &colour(&["a"], "FF0000"))).contains("not read yet"));
    }

    #[test]
    fn changes_that_wait_are_stored_before_a_profile_is_applied() {
        let place = Place::new("applying");
        place.activate_profile(
            "jeu",
            "[device.k70]
colours = [[\"all\", \"202020\"]]
",
        );
        let mut keyboards = keyboards(&place, "applying", no_vendor_app);
        let mut nxp = device(SimulatedKeyboard::k70());
        read(&mut keyboards, &mut nxp, &place);
        keyboards.mark("k70").unwrap();
        kept(keyboards.edit("k70", false, &colour(&["a"], "00FF00")));

        // A profile is about to be applied: the change is handed over at once, ahead of it,
        // and nothing known here is shown or changed any more.
        keyboards.profile_applying();
        assert!(lock(&keyboards.keyboards["k70"].wanted).is_none());
        assert!(refused(keyboards.edit("k70", true, &colour(&["a"], "FF0000"))).contains("not read yet"));
        assert!(refused(keyboards.undo("k70")).contains("not read yet"));
        assert!(write_now(&mut keyboards, &mut nxp, &place).is_empty());
        // It went to the profile that was the active one, and the keyboard is forgotten:
        // nothing older than the new profile is shown over it.
        let led = spec().key("a").unwrap().led;
        let look = place.remembered().look(&spec()).unwrap();
        assert_eq!(look.colours.unwrap().get(led), Some(Rgb::new(0, 0xFF, 0)));
        assert!(keyboards.keyboards.is_empty());

        place.activate_profile(
            "normal",
            "[device.k70]
colours = [[\"all\", \"000040\"]]
",
        );
        keyboards.profile_applied();
        // Read again: the new profile's colours. The page can still undo, from them.
        let details = read(&mut keyboards, &mut nxp, &place);
        assert_eq!(details.profile.as_deref(), Some("normal"));
        assert_eq!(colour_of(&details, "a"), "000040");
        assert!(!details.can_undo && !details.pending);
        let details = kept(keyboards.edit("k70", false, &colour(&["a"], "FF0000")));
        assert!(details.can_undo);

        // A profile applied without a word before (it never is): what waited is dropped,
        // not stored over the profile.
        keyboards.profile_applied();
        assert!(keyboards.keyboards.is_empty());
        keyboards.write_pending();
        let look = place.remembered().look(&spec()).unwrap();
        assert_eq!(look.colours.unwrap().get(led), Some(Rgb::new(0, 0, 0x40)));
    }

    #[test]
    fn a_write_that_fails_is_told_and_the_page_shows_the_keyboard_as_it_is() {
        let place = Place::new("fails");
        let mut keyboards = keyboards(&place, "fails", no_vendor_app);
        let mut nxp = device(SimulatedKeyboard::k70());
        read(&mut keyboards, &mut nxp, &place);
        kept(keyboards.edit("k70", false, &colour(&["a"], "FF0000")));
        // The keyboard keeps its colours whatever is written.
        nxp.transport_mut().ignores_stored_writes = true;
        *lock(&keyboards.keyboards["k70"].wanted) = None;
        let notices = write_now(&mut keyboards, &mut nxp, &place);
        assert_eq!(notices.len(), 1);
        let details = keyboard_details(&keyboards.details("k70"));
        assert!(!details.pending);
        assert_eq!(colour_of(&details, "a"), "000000");
        assert!(details.not_written.is_some());
        // The keyboard is made to show the page again.
        assert!(lock(&keyboards.keyboards["k70"].wanted).is_some());

        // Another change: the failure is no longer told.
        let details = kept(keyboards.edit("k70", false, &colour(&["a"], "00FF00")));
        assert_eq!(details.not_written, None);
    }

    #[test]
    fn what_is_tried_in_ram_is_never_stored() {
        let place = Place::new("trial");
        let mut keyboards = keyboards(&place, "trial", no_vendor_app);
        let mut nxp = device(SimulatedKeyboard::k70());
        read(&mut keyboards, &mut nxp, &place);

        let details = now(keyboards.edit("k70", true, &colour(&["a"], "FF0000")));
        assert!(details.trial && !details.pending && !details.can_undo);
        assert_eq!(colour_of(&details, "a"), "FF0000");
        let details = now(keyboards.edit("k70", true, &KeyboardEdit::Brightness { level: 0 }));
        assert_eq!(
            (colour_of(&details, "a"), details.brightness),
            ("FF0000".to_owned(), Some(0))
        );
        assert_eq!(lock(&keyboards.keyboards["k70"].wanted).as_ref().unwrap().brightness, 0);
        // Nothing waits for the timer.
        keyboards.write_pending();
        assert_eq!(keyboards.keyboards["k70"].writes, 0);
        assert!(keyboards.flush().is_none());

        // The trial ends: the page and the keyboard show what is kept.
        let details = now(keyboards.edit("k70", true, &KeyboardEdit::EndTrial));
        assert!(!details.trial);
        assert_eq!(
            (colour_of(&details, "a"), details.brightness),
            ("000000".to_owned(), None)
        );
        let frame = lock(&keyboards.keyboards["k70"].wanted).clone().unwrap();
        assert_eq!((frame.colours, frame.brightness), (KeyColours::default(), 3));

        // A change to keep ends a trial too, and is made on what is kept.
        now(keyboards.edit("k70", true, &colour(&["a"], "FF0000")));
        let details = kept(keyboards.edit("k70", false, &colour(&["z"], "0000FF")));
        assert!(!details.trial);
        assert_eq!(
            (colour_of(&details, "a"), colour_of(&details, "z")),
            ("000000".to_owned(), "0000FF".to_owned())
        );

        // Unplugged: what was tried is gone, and the clients read again.
        now(keyboards.edit("k70", true, &colour(&["a"], "FF0000")));
        let k70 = Device {
            id: "k70".to_owned(),
            name: "Corsair K70 LUX RGB".to_owned(),
            kind: "keyboard".to_owned(),
        };
        keyboards.plugged(std::slice::from_ref(&k70));
        let revision = keyboards.revision();
        keyboards.plugged(std::slice::from_ref(&k70));
        assert_eq!(keyboards.revision(), revision, "the same list: nothing new");
        keyboards.plugged(&[]);
        assert_eq!(keyboards.revision(), revision + 1);
        assert!(!keyboard_details(&keyboards.details("k70")).trial);
    }

    #[test]
    fn refuses_to_store_while_the_vendor_app_runs() {
        let place = Place::new("vendor");
        let mut keyboards = keyboards(&place, "vendor", icue_runs);
        let mut nxp = device(SimulatedKeyboard::k70());
        let details = read(&mut keyboards, &mut nxp, &place);
        assert_eq!(details.vendor_app.as_deref(), Some("iCUE"));
        assert!(refused(keyboards.edit("k70", false, &colour(&["a"], "FF0000"))).contains("iCUE"));
        assert!(refused(keyboards.edit("k70", false, &KeyboardEdit::Brightness { level: 1 })).contains("iCUE"));
        // Trying in RAM is allowed.
        assert!(now(keyboards.edit("k70", true, &colour(&["a"], "FF0000"))).trial);
    }

    #[test]
    fn changes_made_for_another_unit_are_never_stored() {
        let place = Place::new("unit");
        let mut keyboards = keyboards(&place, "unit", no_vendor_app);
        let mut nxp = device(SimulatedKeyboard::k70());
        read(&mut keyboards, &mut nxp, &place);
        keyboards.mark("k70").unwrap();
        kept(keyboards.edit("k70", false, &colour(&["a"], "FF0000")));

        // Another K70 took its place before the timer fired.
        let mut other = read_of(&mut nxp, &place);
        other.unit_id = Some("ANOTHER".to_owned());
        keyboards
            .done
            .send(Finished::Read {
                asker: Asker { client: CLIENT, id: 2 },
                device: "k70".to_owned(),
                result: Ok(other),
            })
            .unwrap();
        let (replies, _) = keyboards.take_finished();
        let details = keyboard_details(&replies[0].body);
        assert!(!details.pending && !details.can_undo);
        assert_eq!(colour_of(&details, "a"), "000000");
        keyboards.write_pending();
        assert_eq!(keyboards.keyboards["k70"].writes, 0);
    }

    #[test]
    fn stopping_waits_for_the_writes_already_handed_over() {
        let place = Place::new("flush");
        let mut keyboards = keyboards(&place, "flush", no_vendor_app);
        let mut nxp = device(SimulatedKeyboard::k70());
        read(&mut keyboards, &mut nxp, &place);
        assert!(keyboards.flush().is_none(), "nothing to store");
        kept(keyboards.edit("k70", false, &colour(&["a"], "FF0000")));
        // The timer fired just before Quit: the write is queued, not done.
        keyboards.write_pending();
        assert!(!keyboards.keyboards["k70"].dirty);
        assert!(keyboards.flush().is_some());
    }

    #[test]
    fn effects_are_shown_by_their_own_thread_and_remembered() {
        use rigsapp_core::light_show::{Echo, Idle, Motion, Reaction, usual};

        use crate::light_player::Order;

        let place = Place::new("effects");
        let mut keyboards = keyboards(&place, "effects", no_vendor_app);
        let (lights, heard) = Lights::heard();
        keyboards.lights = lights;
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3());
        apex_results(&mut keyboards, &mut apex, &place, false);
        let details = keyboard_details(&keyboards.details("apex"));
        assert!(details.effects && details.show.is_empty());
        let orders = || -> Vec<Order> { heard.borrow().iter().flat_map(|inbox| inbox.try_iter()).collect() };

        // Still colours: no thread.
        kept(keyboards.edit("apex", false, &colour(&["a", "z"], "FF0000")));
        assert!(heard.borrow().is_empty() && !keyboards.wants_presses());
        preview_now(&keyboards, &mut apex);

        let on = |keys: &[&str], effect| KeyboardEdit::Effect {
            keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            effect,
        };
        let wave = usual(Motion::Wave, None);
        let details = kept(keyboards.edit("apex", false, &on(&["a", "e"], Some(wave.clone()))));
        assert_eq!(details.show.effect_of("a"), Some(&wave));
        assert_eq!(colour_of(&details, "a"), "FF0000", "kept under the effect");
        assert!(lock(&keyboards.keyboards["apex"].wanted).is_none());
        assert!(matches!(&orders()[..], [Order::Seen(true), Order::Everyday(scene)] if !scene.show.is_empty()));

        // Mistakes.
        assert!(refused(keyboards.edit("apex", false, &on(&["nope"], Some(wave.clone())))).contains("nope"));
        assert!(refused(keyboards.edit("apex", false, &on(&[], Some(wave.clone())))).contains("no key"));
        let mut k70 = device(SimulatedKeyboard::k70());
        read(&mut keyboards, &mut k70, &place);
        assert!(refused(keyboards.edit("k70", false, &on(&["a"], Some(wave.clone())))).contains("still colours"));

        // A still colour ends the effect of its keys; the reaction has the keys read.
        let details = kept(keyboards.edit("apex", false, &colour(&["a"], "00FF00")));
        assert!(details.show.effect_of("a").is_none() && details.show.effect_of("e").is_some());
        let reaction = Some(Reaction {
            echo: Echo::Ripple,
            colour: rigsapp_core::light_show::Colour([0xFF; 3]),
            lasts_ms: 600,
        });
        now(keyboards.edit("apex", true, &KeyboardEdit::Reaction { reaction }));
        assert!(keyboards.wants_presses());
        orders();
        let ids = (0x1038, 0x1642);
        keyboards.pressed(ids, 0x04);
        // The key left of Enter, by its other number; then another keyboard, and no key.
        keyboards.pressed(ids, 0x31);
        keyboards.pressed((0x1B1C, 0x1B33), 0x04);
        keyboards.pressed(ids, 0xFF);
        assert!(matches!(orders()[..], [Order::Press(_), Order::Press(_)]));
        keyboards.screen_seen(false);
        assert!(!keyboards.wants_presses());
        keyboards.screen_seen(true);
        now(keyboards.edit("apex", true, &KeyboardEdit::EndTrial));
        assert!(!keyboards.wants_presses());

        // Remembered, and played again by a service that starts.
        let idle = Some(Idle {
            after_s: 300,
            effect: None,
        });
        kept(keyboards.edit("apex", false, &KeyboardEdit::Idle { idle: idle.clone() }));
        apex_results(&mut keyboards, &mut apex, &place, true);
        let spec = DeviceDb::builtin().unwrap().find_id("apex").unwrap().clone();
        let look = place.remembered().look(&spec).unwrap();
        assert_eq!((look.show.idle, look.show.layers.len()), (idle, 1));
        let mut later = super::tests::keyboards(&place, "effects-later", no_vendor_app);
        let (lights, heard) = Lights::heard();
        later.lights = lights;
        later.plugged(&[plugged_apex()]);
        let orders: Vec<Order> = heard.borrow()[0].try_iter().collect();
        assert!(matches!(&orders[..], [Order::Seen(true), Order::Everyday(scene), Order::Again] if !scene.own));
        later.plugged(&[]);
        assert!(matches!(heard.borrow()[0].try_recv(), Ok(Order::Gone)));

        // Its own lighting: no effect any more.
        let details = kept(keyboards.edit("apex", false, &KeyboardEdit::OwnLighting));
        assert!(details.own_lighting && details.show.is_empty());
    }

    #[test]
    fn a_keyboard_follows_the_others_and_gets_its_own_light_back() {
        use crate::light_player::Order;

        let place = Place::new("synced");
        let mut keyboards = keyboards(&place, "synced", no_vendor_app);
        let (lights, heard) = Lights::heard();
        keyboards.lights = lights;
        let orders = || -> Vec<Order> { heard.borrow().iter().flat_map(|inbox| inbox.try_iter()).collect() };
        let mut sync = Sync {
            on: true,
            ..Sync::default()
        };
        keyboards.set_sync(&sync);
        keyboards.plugged(&[plugged_apex()]);
        let shown = orders();
        assert!(
            matches!(&shown[..], [Order::Seen(true), Order::Everyday(scene), Order::Again] if scene.in_step && !scene.show.is_empty())
        );
        assert_eq!(keyboards.followers(&sync.look)[0].follows, Follows::Exactly);

        // Its page still shows its own colours.
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3());
        apex_results(&mut keyboards, &mut apex, &place, false);
        assert!(keyboard_details(&keyboards.details("apex")).show.is_empty());
        orders();
        sync.look.period_ms = 2000;
        keyboards.set_sync(&sync);
        assert!(matches!(&orders()[..], [Order::Everyday(scene)] if scene.show.layers[0].effect.period_ms == 2000));
        keyboards.set_sync(&sync);
        assert!(orders().is_empty(), "nothing changed");

        sync.left_out.insert("apex".to_owned());
        keyboards.set_sync(&sync);
        assert!(matches!(&orders()[..], [Order::Everyday(scene)] if scene.own && !scene.in_step));

        // One Rigsapp plays no effects on: a still rainbow, and it says so.
        let k70 = DeviceDb::builtin().unwrap().find_id("k70").unwrap().clone();
        let scene = synced_scene(&k70, &sync.look);
        assert!(scene.show.is_empty());
        let colours: BTreeSet<_> = (k70.keys.iter())
            .filter_map(|key| scene.colours.get(key.led))
            .map(|colour| (colour.red, colour.green, colour.blue))
            .collect();
        assert!(colours.len() > 10, "{}", colours.len());

        // A ready-made look: a pressed key answers on the first, a still picture of it on the other.
        let night = SharedLook::of_scene(rigsapp_core::light_show::scene("red-night").unwrap(), 100);
        let apex = DeviceDb::builtin().unwrap().find_id("apex").unwrap().clone();
        assert!(synced_scene(&apex, &night).reacts());
        let scene = synced_scene(&k70, &night);
        assert!(!scene.reacts() && scene.show.is_empty());
        let lit = (k70.keys.iter()).filter_map(|key| scene.colours.get(key.led));
        assert!(
            lit.clone()
                .all(|colour| colour.red > colour.blue && colour.red > colour.green)
        );
        sync.left_out.clear();
        sync.look = night;
        keyboards.set_sync(&sync);
        assert!(keyboards.wants_presses(), "a look that answers the keys");
        sync.on = false;
        keyboards.set_sync(&sync);
        assert!(!keyboards.wants_presses());

        // It keeps the last picture it was given: its own is given back before Rigsapp stops.
        let mut keyboards = super::tests::keyboards(&place, "synced-k70", no_vendor_app);
        let plugged = Device {
            id: "k70".to_owned(),
            ..plugged_apex()
        };
        keyboards.plugged(&[plugged]);
        assert!(keyboards.flush().is_none());
        keyboards.set_sync(&Sync {
            on: true,
            ..Sync::default()
        });
        assert!(keyboards.flush().is_some());
        assert!(keyboards.flush().is_none(), "given back once");
    }

    /// It says what it shows of each look: something like it, or a still picture.
    #[test]
    fn a_keyboard_that_plays_alone_says_how_it_follows() {
        let place = Place::new("alone");
        let mut keyboards = keyboards(&place, "alone", no_vendor_app);
        keyboards.plugged(&[Device {
            id: "ministreak".to_owned(),
            ..plugged_apex()
        }]);
        let spec = DeviceDb::builtin().unwrap().find_id("ministreak").unwrap().clone();
        let mut streak = rigsapp_hid::fnatic_streak::StreakDevice::new(rigsapp_hid::fake::SimulatedStreak::second());
        let read = read_open(&mut streak, &spec, None, &place.remembered()).unwrap();
        keyboards.keyboards.insert(spec.id.clone(), Known::new(*read));
        let of = |id: &str| SharedLook::of_scene(rigsapp_core::light_show::scene(id).unwrap(), 100);
        for (look, follows) in [
            (of("embers"), Follows::Nearly(Pattern::Fixed)),
            (of("arcade"), Follows::Nearly(Pattern::Fixed)),
            (of("code"), Follows::Nearly(Pattern::Wave)),
            (SharedLook::default(), Follows::Exactly),
        ] {
            assert_eq!(keyboards.followers(&look)[0].follows, follows, "{look:?}");
        }
    }

    fn plugged_apex() -> Device {
        Device {
            id: "apex".to_owned(),
            name: "SteelSeries Apex Pro TKL Gen 3".to_owned(),
            kind: "keyboard".to_owned(),
        }
    }

    #[test]
    fn a_match_is_shown_while_it_lasts_and_the_user_wants_it() {
        use crate::light_player::Order;

        let place = Place::new("match");
        fs::create_dir_all(&place.0).unwrap();
        let mut keyboards = keyboards(&place, "match", no_vendor_app);
        keyboards.choices = Choices::at(place.0.join("matches.json"));
        keyboards.plugged(&[plugged_apex()]);
        let mut apex = ApexDevice::new(SimulatedApex::tkl_gen3());
        let _ = keyboards.details("apex");
        apex_results(&mut keyboards, &mut apex, &place, false);
        let (lights, heard) = Lights::heard();
        keyboards.lights = lights;
        assert!(keyboards.wanted_matches().is_empty(), "off until the user asks");
        let game = Match::sample(Game::League, std::time::Duration::ZERO);
        keyboards.play_match(Some(&game));
        assert!(heard.borrow().is_empty());

        // Asked for in the middle of the match.
        let on = MatchLook {
            on: true,
            ..MatchLook::default()
        };
        let spec = keyboards.spec("apex").unwrap();
        keyboards.edit_match(&spec, Game::League, on.clone());
        assert_eq!(keyboards.wanted_matches(), [Game::League].into());
        let orders: Vec<Order> = heard.borrow()[0].try_iter().collect();
        let Some(Order::Match(Some(shown))) = orders.last() else {
            panic!("{orders:?}");
        };
        assert_eq!(**shown, (on.clone(), game.clone()));

        keyboards.play_match(None);
        let orders: Vec<Order> = heard.borrow()[0].try_iter().collect();
        assert!(matches!(&orders[..], [Order::Match(None)]), "{orders:?}");

        // Turned off in the middle of another.
        keyboards.play_match(Some(&game));
        keyboards.edit_match(&spec, Game::League, MatchLook::default());
        let orders: Vec<Order> = heard.borrow()[0].try_iter().collect();
        assert!(
            matches!(&orders[..], [Order::Match(Some(_)), Order::Match(None)]),
            "{orders:?}"
        );
        assert!(keyboards.wanted_matches().is_empty());

        // The K70 shows still colours only.
        let k70 = keyboards.spec("k70").unwrap();
        assert!(!shows_matches(&k70));
        assert!(matches!(
            keyboards.edit_match(&k70, Game::League, on),
            Answer::Now(ReplyBody::Error { .. })
        ));
    }

    #[test]
    fn a_game_s_colours_come_over_the_everyday_ones() {
        use crate::light_player::Order;

        let place = Place::new("game");
        let mut keyboards = keyboards(&place, "game", no_vendor_app);
        let (lights, heard) = Lights::heard();
        keyboards.lights = lights;
        keyboards.game_light("apex", None);
        assert!(heard.borrow().is_empty(), "nothing to show over");
        let mut light = Light {
            brightness: 2,
            ..Light::default()
        };
        light.set_colour(&["z".to_owned()], rigsapp_core::light_show::Colour([0, 0xFF, 0]));
        keyboards.game_light("apex", Some(&light));
        let orders: Vec<Order> = heard.borrow()[0].try_iter().collect();
        let [Order::Seen(true), Order::Everyday(everyday), Order::Game(Some(game))] = &orders[..] else {
            panic!("{orders:?}");
        };
        assert!(everyday.own, "what comes back after the game");
        let led = DeviceDb::builtin()
            .unwrap()
            .find_id("apex")
            .unwrap()
            .key("z")
            .unwrap()
            .led;
        assert_eq!(
            (game.brightness, game.colours.get(led)),
            (2, Some(Rgb::new(0, 0xFF, 0)))
        );
        // The profile made for the game: under the keyboard's own setup for it.
        let red = Light {
            brightness: 1,
            ..light.clone()
        };
        let next = || match heard.borrow()[0].try_recv() {
            Ok(Order::Game(scene)) => scene.map(|scene| scene.brightness),
            other => panic!("{other:?}"),
        };
        let lights = BTreeMap::from([("apex".to_owned(), red)]);
        keyboards.profile_lights(&lights);
        assert_eq!(next(), Some(2));
        keyboards.game_light("apex", None);
        assert_eq!(next(), Some(1));
        keyboards.profile_lights(&lights);
        assert!(heard.borrow()[0].try_recv().is_err(), "nothing changed");
        keyboards.profile_lights(&BTreeMap::new());
        assert_eq!(next(), None);
    }
}
