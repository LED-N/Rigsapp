//! The keyboards that keep their settings: Wooting, Keychron, Glorious, ASUS, Akko and others
//! ([`rigsapp_hid::kept_keyboards`]), given and changed as Logitech's devices are
//! ([`crate::logitech`]).
//!
//! They keep everything themselves, as the mice of [`crate::small_makers`] do: Rigsapp neither
//! remembers a change nor gives it back. Before the first change of a run, all that Rigsapp may
//! change is saved in the backup folder, every profile included; the CLI puts it back.
//!
//! Glorious's and ASUS' do not tell all their settings: what Rigsapp gave each is in a file of its
//! own ([`crate::given`]), and there is nothing to save before.
//!
//! In the light of every device, those that can be lit without keeping it are ([`OnLoan`]); the others
//! keep their own.
//!
//! Written from documentation, and tried on simulated keyboards only.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::log;
use rigsapp_hid::backup_file::BackupIdentity;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::drawn_lights::on_keys;
use rigsapp_hid::kept_keyboards::{self as keyboards, Endpoint, Job, KeptKeyboard, Layer, Live, wooting};
use rigsapp_hid::listing::{self, HidList};
use rigsapp_hid::logitech_hidpp20::options::OptionValue;
use rigsapp_hid::logitech_hidpp20::{self as hidpp, DeviceType, GameKeys, Light};
use rigsapp_hid::small_makers::{Image, MemoryBackup, is_silence};

use crate::Error;
use crate::backups;
use crate::battery::ask::{Answer, ask};
use crate::battery::{Sample, Via};
use crate::given;
use crate::inventory::instance;
use crate::logitech::{Changed, Device, Events, KEYBOARD_INDEX, Maker, Place, Scan, another, asleep};
use crate::razer::{KeyDepth, Remap};
use crate::restore_plan::RestorePlan;
use crate::safeguards::Safeguards;

pub(crate) const WOOTING: &str = wooting::MAKER;
pub(crate) const WOOTING_VENDOR: u16 = wooting::WOOTING;

pub(crate) const BUS: &str = "kept";

/// A key's control: this and the number of the key, or of a way to turn the knob
/// ([`keyboards::KNOB_LEFT`]).
pub const KEYS: u16 = 0xB000;
/// The same with the keyboard's Fn key held.
pub const FN_KEYS: u16 = 0xB100;

/// Whether one of these keyboards may have this USB vendor.
pub fn is_vendor(vendor_id: u16) -> bool {
    keyboards::is_vendor(vendor_id)
}

fn list() -> Result<HidList, Error> {
    Ok(HidList::of(
        keyboards::vendors().into_iter().map(listing::Wanted::vendor),
    )?)
}

fn model_of(keyboard: &dyn KeptKeyboard) -> String {
    format!("{} {}", keyboard.maker(), keyboard.name())
}

fn key_of(keyboard: &dyn KeptKeyboard, endpoint: &Endpoint) -> String {
    let who = keyboard.serial().unwrap_or(&endpoint.instance);
    instance(BUS, &format!("{}|{who}", model_of(keyboard)))
}

/// What this keyboard was before Rigsapp changed it.
fn remember_original(keyboard: &mut dyn KeptKeyboard) {
    let original = Safeguards::for_user().ok().and_then(|safeguards| {
        let file = backups::original(safeguards.backup_dir(), &model_of(keyboard), keyboard.serial())?;
        let (_, backup) = MemoryBackup::from_text(&fs::read_to_string(file).ok()?).ok()?;
        Some(backup.image)
    });
    if let Some(original) = original {
        keyboard.remember(original);
    }
}

fn settle_at(
    loans: &mut Loans,
    keyboard: &mut dyn KeptKeyboard,
    endpoint: &Endpoint,
    is_change: bool,
) -> Result<(), hidpp::Error> {
    // Without this folder, nothing was lent.
    let Ok(dir) = backups::backup_dir() else { return Ok(()) };
    let key = key_of(keyboard, endpoint);
    settle(loans, keyboard, (&endpoint.path, &key), &dir, is_change)
}

/// What the keyboard says, with its own light.
fn read(endpoint: &Endpoint) -> Result<Device, hidpp::Error> {
    let mut loans = quiet(&endpoint.path);
    let mut keyboard = connect(endpoint)?;
    settle_at(&mut loans, &mut *keyboard, endpoint, false)?;
    read_device(&mut *keyboard, endpoint)
}

/// Opens the keyboard; one that never tells its settings has back what Rigsapp gave it.
fn open(endpoint: &Endpoint) -> Result<Box<dyn KeptKeyboard>, hidpp::Error> {
    let mut keyboard = endpoint.connect()?;
    if keyboard.given().is_some()
        && let Ok(dir) = given::dir()
        && let Some(image) = given::read(&key_of(&*keyboard, endpoint), &model_of(&*keyboard), &dir)
    {
        keyboard.recall(image);
    }
    Ok(keyboard)
}

fn connect(endpoint: &Endpoint) -> Result<Box<dyn KeptKeyboard>, hidpp::Error> {
    let mut keyboard = open(endpoint)?;
    remember_original(&mut *keyboard);
    Ok(keyboard)
}

/// What a keyboard that shows Rigsapp's light for a moment is owed.
struct Loan {
    /// What gives it its own light back.
    own: Image,
    /// What it showed last ([`KeptKeyboard::light_now`]), once that is known.
    shown: Option<Image>,
    hides_own: bool,
    leaves: Duration,
    last: Instant,
    /// It no longer answered: nobody knows what it shows.
    lost: bool,
}

type Loans = BTreeMap<String, Loan>;

/// By endpoint. Held while anything is asked of one of these keyboards: between two pictures only.
static LOANS: Mutex<Loans> = Mutex::new(BTreeMap::new());

/// Nothing is drawn while the result lives, and the keyboard at `path` can be asked anything.
fn quiet(path: &str) -> MutexGuard<'static, Loans> {
    let loans = LOANS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(loan) = loans.get(path) {
        thread::sleep(loan.leaves.saturating_sub(loan.last.elapsed()));
    }
    loans
}

/// Whether this program is the one that lights the keyboards: no other gives a light back.
static LIGHTS_THEM: AtomicBool = AtomicBool::new(false);

/// For the service alone, which is there once.
pub fn lights_them() {
    LIGHTS_THEM.store(true, Ordering::Relaxed);
}

/// Where the loans are written, beside the backups in `dir`: another of Rigsapp's programs, or this one
/// after a crash, would take the shared light for the keyboard's own, and keep it.
fn records(dir: &Path) -> PathBuf {
    dir.with_file_name("lent")
}

/// Added to the places of [`Loan::shown`], beside those of [`Loan::own`].
const SHOWN: u32 = 1 << 31;

fn record(loan: &Loan, key: &str, identity: BackupIdentity, dir: &Path) -> Result<(), Error> {
    let mut image = loan.own.clone();
    let shown = loan.shown.iter().flat_map(|shown| &shown.pieces);
    image
        .pieces
        .extend(shown.map(|(place, bytes)| (place | SHOWN, bytes.clone())));
    given::write(key, identity, image, &records(dir))
}

/// What a keyboard is owed that this program does not know of.
fn recorded(key: &str, model: &str, dir: &Path) -> Option<Loan> {
    let image = given::read(key, model, &records(dir))?;
    let (shown, own): (Vec<_>, Vec<_>) = image.pieces.into_iter().partition(|(place, _)| place & SHOWN != 0);
    let shown = shown
        .into_iter()
        .map(|(place, bytes)| (place & !SHOWN, bytes))
        .collect();
    Some(Loan {
        own: Image { pieces: own },
        shown: Some(Image { pieces: shown }).filter(|shown| !shown.pieces.is_empty()),
        hides_own: true,
        leaves: Duration::ZERO,
        last: Instant::now(),
        lost: true,
    })
}

/// The same where it matters: a keyboard whose settings are copied, and that hides its own light.
fn note(loan: &Loan, keyboard: &dyn KeptKeyboard, key: &str, dir: &Path) -> Result<(), Error> {
    if !loan.hides_own || keyboard.given().is_some() {
        return Ok(());
    }
    let identity = BackupIdentity {
        device: model_of(keyboard),
        vendor_id: 0,
        product_id: 0,
        unit_id: None,
        firmware: None,
        created: String::new(),
    };
    record(loan, key, identity, dir)
}

/// Not when it lost its power since, or was given another light by its maker's program.
fn is_still_lent(loan: &Loan, keyboard: &mut dyn KeptKeyboard) -> Result<bool, hidpp::Error> {
    Ok(match &loan.shown {
        Some(shown) if loan.lost => keyboard.light_now()? == *shown,
        _ => true,
    })
}

/// Before a copy of its settings: it must hold its own light.
fn refuse_if_lent(keyboard: &mut dyn KeptKeyboard, endpoint: &Endpoint, dir: &Path) -> Result<(), Error> {
    let model = model_of(keyboard);
    match recorded(&key_of(keyboard, endpoint), &model, dir) {
        Some(loan) if is_still_lent(&loan, keyboard)? => Err(format!(
            "the {model} shows the light shared by every device, which would be taken for its own: turn that \
             light off in Rigsapp, or unplug the keyboard while Rigsapp is closed, then try again"
        )
        .into()),
        _ => Ok(()),
    }
}

/// Its own light again: before it is read, or else Rigsapp's would be taken for it, and kept; and before any
/// change. The next picture borrows it again.
fn settle(
    loans: &mut Loans,
    keyboard: &mut dyn KeptKeyboard,
    (path, key): (&str, &str),
    dir: &Path,
    is_change: bool,
) -> Result<(), hidpp::Error> {
    if !loans.contains_key(path)
        && LIGHTS_THEM.load(Ordering::Relaxed)
        && let Some(loan) = recorded(key, &model_of(keyboard), dir)
    {
        loans.insert(path.to_owned(), loan);
    }
    if let Some(loan) = loans.get(path)
        && (loan.hides_own || is_change)
    {
        if is_still_lent(loan, keyboard)? {
            keyboard.take_back(&loan.own)?;
        }
        loans.remove(path);
        given::forget(key, &records(dir));
    }
    Ok(())
}

type Open = Box<dyn Fn() -> Result<Box<dyn KeptKeyboard>, Error> + Send>;

/// A keyboard that keeps all it is given, lit by the way it has for a moment ([`Live`]): nothing is
/// written in its memory.
pub(crate) struct OnLoan {
    path: String,
    key: String,
    /// The backups'.
    dir: PathBuf,
    live: Live,
    open: Open,
    keyboard: Option<Box<dyn KeptKeyboard>>,
    /// What it shows.
    light: Option<Light>,
    picture: Vec<(u8, Rgb)>,
    whole_at: Instant,
}

/// How often a keyboard gets a whole picture, or is looked at.
const KEEP_MS: u32 = 3000;

impl OnLoan {
    pub fn new(device: &Device, live: Live) -> Result<Self, String> {
        let place = device.place.clone();
        let open = Box::new(move || Ok(open(&endpoint_at(&place)?)?));
        let dir = backups::backup_dir()?;
        Ok(Self::by((&device.place.endpoint, &device.key), dir, live, open))
    }

    fn by((path, key): (&str, &str), dir: PathBuf, live: Live, open: Open) -> Self {
        Self {
            path: path.to_owned(),
            key: key.to_owned(),
            dir,
            live,
            open,
            keyboard: None,
            light: None,
            picture: Vec::new(),
            whole_at: Instant::now(),
        }
    }

    pub fn frame_ms(&self) -> u32 {
        if self.live.by_itself {
            KEEP_MS
        } else {
            self.live.every_ms
        }
    }

    pub fn keep_ms(&self) -> u32 {
        match self.live.leaves_ms {
            0 => KEEP_MS,
            leaves => leaves / 3,
        }
    }

    /// Shows `light`, `ms` after it began; not while the keyboard is asked something else.
    pub fn show(&mut self, light: &Light, ms: u64) -> Result<(), Error> {
        let mut loans = match LOANS.try_lock() {
            Ok(loans) => loans,
            Err(TryLockError::Poisoned(loans)) => loans.into_inner(),
            Err(TryLockError::WouldBlock) => return Ok(()),
        };
        let shown = self.show_with(&mut loans, light, ms);
        if shown.is_err() {
            self.keyboard = None;
            if let Some(loan) = loans.get_mut(&self.path) {
                loan.lost = true;
            }
        }
        shown
    }

    fn show_with(&mut self, loans: &mut Loans, light: &Light, ms: u64) -> Result<(), Error> {
        let is_ours = loans.get(&self.path).is_some_and(|loan| !loan.lost);
        let keyboard = match &mut self.keyboard {
            Some(keyboard) if is_ours => keyboard,
            // Opened again: what it keeps may have changed.
            _ => {
                self.keyboard = None;
                let mut keyboard = (self.open)()?;
                settle(loans, &mut *keyboard, (&self.path, &self.key), &self.dir, true)?;
                let loan = Loan {
                    own: keyboard.own_light()?,
                    shown: None,
                    hides_own: self.live.hides_own,
                    leaves: Duration::from_millis(self.live.leaves_ms.into()),
                    last: Instant::now(),
                    lost: false,
                };
                // Written first: whatever happens next, its own light is known.
                note(&loan, &*keyboard, &self.key, &self.dir)?;
                loans.insert(self.path.clone(), loan);
                keyboard.lend()?;
                if !self.live.by_itself
                    && let Some(loan) = loans.get_mut(&self.path)
                {
                    loan.shown = Some(keyboard.light_now()?);
                    note(loan, &*keyboard, &self.key, &self.dir)?;
                }
                self.light = None;
                self.picture.clear();
                self.keyboard.insert(keyboard)
            }
        };
        if self.live.by_itself {
            if self.light.as_ref() != Some(light)
                && let Some(loan) = loans.get_mut(&self.path)
            {
                // Between the two lights, any is Rigsapp's.
                if loan.shown.take().is_some() {
                    note(loan, &**keyboard, &self.key, &self.dir)?;
                }
                keyboard.show_live(light, &[], &[])?;
                loan.shown = Some(keyboard.light_now()?);
                note(loan, &**keyboard, &self.key, &self.dir)?;
            }
        } else {
            if self.whole_at.elapsed() >= Duration::from_millis(KEEP_MS.into()) {
                self.picture.clear();
            }
            if self.picture.is_empty() {
                self.whole_at = Instant::now();
            }
            let picture = on_keys(&self.live.lights.keys, light, ms);
            keyboard.show_live(light, &picture, &self.picture)?;
            self.picture = picture;
        }
        self.light = Some(light.clone());
        if let Some(loan) = loans.get_mut(&self.path) {
            loan.last = Instant::now();
        }
        Ok(())
    }

    /// Its own light, now that Rigsapp has none for it.
    pub fn give_back(&mut self) {
        let mut loans = LOANS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(keyboard) = &mut self.keyboard
            && let Err(error) = settle(&mut loans, &mut **keyboard, (&self.path, &self.key), &self.dir, true)
        {
            log::line(format_args!(
                "{}: its own light did not come back: {error}",
                model_of(&**keyboard)
            ));
        }
    }
}

/// For the log.
fn called(endpoint: &Endpoint) -> String {
    format!(
        "{} ({:04X}:{:04X})",
        endpoint.usb_name.as_deref().unwrap_or("a keyboard"),
        endpoint.vendor_id,
        endpoint.product_id
    )
}

pub(crate) fn scan(scan: &mut Scan) -> Result<(), Error> {
    for endpoint in keyboards::find_endpoints(&list()?) {
        match read(&endpoint) {
            Ok(device) => scan.devices.push(device),
            Err(error) => scan.unread.push(format!("{}: {error}", called(&endpoint))),
        }
        scan.endpoints.push(endpoint.path);
    }
    Ok(())
}

pub(crate) fn read_at(place: &Place) -> Result<Option<Device>, Error> {
    let endpoint = endpoint_at(place)?;
    match read(&endpoint) {
        Ok(device) => Ok(Some(device)),
        Err(error) if is_silence(&error) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn endpoint_at(place: &Place) -> Result<Endpoint, Error> {
    let list = match listing::Wanted::at_path(&place.endpoint) {
        Some(wanted) => HidList::of([wanted])?,
        None => list()?,
    };
    keyboards::find_endpoints(&list)
        .into_iter()
        .find(|endpoint| endpoint.path == place.endpoint)
        .ok_or_else(|| "the keyboard is no longer plugged in".into())
}

fn read_device(keyboard: &mut dyn KeptKeyboard, endpoint: &Endpoint) -> Result<Device, hidpp::Error> {
    let shown = keyboard.read()?;
    if let Some(trouble) = &shown.trouble {
        log::line(format_args!("{}: {trouble}", model_of(keyboard)));
    }
    let control = |layer: Layer, key: u8| {
        u16::from(key)
            + match layer {
                Layer::Alone => KEYS,
                Layer::WithFn => FN_KEYS,
            }
    };
    Ok(Device {
        key: key_of(keyboard, endpoint),
        maker: Maker::Small(keyboard.maker()),
        name: keyboard.name().to_owned(),
        kind: Some(DeviceType::Keyboard),
        base: None,
        place: Place {
            endpoint: endpoint.path.clone(),
            device_index: KEYBOARD_INDEX,
        },
        options: shown.options,
        controls: Vec::new(),
        thumb_wheel_notch: None,
        game_keys: GameKeys::default(),
        lights: shown.lights,
        live: keyboard.live(),
        light: shown.light,
        events: Events::default(),
        remappable: shown.jobs.iter().map(|job| control(job.layer, job.key)).collect(),
        jobs: shown
            .jobs
            .iter()
            .filter_map(|one| {
                let job = match one.job {
                    Job::Own => return None,
                    Job::Other(job) => Some(job),
                    Job::Unknown => None,
                };
                Some((control(one.layer, one.key), job))
            })
            .collect(),
        takes_keys: true,
        can: Vec::new(),
        depths: shown.depths,
        travel: shown.travel,
        guessed: given::unknown(keyboard.guesses(), keyboard.given().is_some()),
        read_only: !keyboard.can_change(),
        refused: Vec::new(),
    })
}

/// Changes the keyboard `device` was read from, unless another one took its place; returns it as
/// it now is.
fn change(
    device: &Device,
    change: impl FnOnce(&mut dyn KeptKeyboard) -> Result<(), hidpp::Error>,
) -> Result<Device, Error> {
    let endpoint = endpoint_at(&device.place)?;
    let mut loans = quiet(&endpoint.path);
    let mut keyboard = match open(&endpoint) {
        Err(error) if is_silence(&error) => return Err(asleep(device).into()),
        connected => connected?,
    };
    if key_of(&*keyboard, &endpoint) != device.key {
        return Err(another(device).into());
    }
    settle_at(&mut loans, &mut *keyboard, &endpoint, true)?;
    write(&mut *keyboard, &endpoint, |keyboard| Ok(change(keyboard)?))?;
    Ok(read_device(&mut *keyboard, &endpoint)?)
}

/// One write at a time among Rigsapp's programs, after a backup.
fn write<R>(
    keyboard: &mut dyn KeptKeyboard,
    endpoint: &Endpoint,
    change: impl FnOnce(&mut dyn KeptKeyboard) -> Result<R, Error>,
) -> Result<R, Error> {
    if !keyboard.can_change() {
        return Err(format!(
            "Rigsapp only changes the {} with firmware 2.13 or later: nothing was sent to it",
            model_of(keyboard)
        )
        .into());
    }
    let safeguards = Safeguards::for_user()?;
    safeguards.refuse_if_vendor_app_runs(endpoint.vendor_id)?;
    let _lock = safeguards.lock()?;
    if keyboard.given().is_some() {
        let changed = change(keyboard)?;
        if let Some(image) = keyboard.given() {
            let (key, identity) = (key_of(keyboard, endpoint), identity_of(keyboard, endpoint));
            given::write(&key, identity, image, &given::dir()?)?;
        }
        return Ok(changed);
    }
    back_up_once(keyboard, endpoint, safeguards.backup_dir())?;
    // The very first backup is the one just made.
    remember_original(keyboard);
    change(keyboard)
}

/// The keyboards saved since this program started.
static SAVED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn back_up_once(keyboard: &mut dyn KeptKeyboard, endpoint: &Endpoint, dir: &Path) -> Result<(), Error> {
    let key = key_of(keyboard, endpoint);
    let mut saved = SAVED.lock().unwrap_or_else(PoisonError::into_inner);
    let saved = saved.get_or_insert_default();
    if !saved.contains(&key) {
        back_up(keyboard, endpoint, dir)?;
        saved.insert(key);
    }
    Ok(())
}

fn identity_of(keyboard: &dyn KeptKeyboard, endpoint: &Endpoint) -> BackupIdentity {
    BackupIdentity {
        device: model_of(keyboard),
        vendor_id: endpoint.vendor_id,
        product_id: endpoint.product_id,
        unit_id: keyboard.serial().map(str::to_owned),
        firmware: keyboard.firmware().map(str::to_owned),
        created: String::new(),
    }
}

fn back_up(keyboard: &mut dyn KeptKeyboard, endpoint: &Endpoint, dir: &Path) -> Result<PathBuf, Error> {
    let (model, identity) = (model_of(keyboard), identity_of(keyboard, endpoint));
    refuse_if_lent(keyboard, endpoint, dir)?;
    let image = keyboard.read_image()?;
    // Lit while it was read.
    refuse_if_lent(keyboard, endpoint, dir)?;
    backups::save_small_mouse(&MemoryBackup { model, image }, identity, dir)
}

/// Changes a setting, for good.
pub(crate) fn set_option(device: &Device, id: &str, value: OptionValue) -> Result<Changed, Error> {
    let now = change(device, |keyboard| keyboard.set_option(id, value))?;
    let option = now.options.iter().find(|option| option.id == id).cloned();
    Ok(Changed {
        option: option.ok_or("the keyboard no longer has this setting")?,
        all: None,
        device: Some(Box::new(now)),
    })
}

pub(crate) fn set_depths(device: &Device, wanted: Option<&[KeyDepth]>) -> Result<Vec<KeyDepth>, Error> {
    Ok(change(device, |keyboard| keyboard.set_depths(wanted))?.depths)
}

pub(crate) fn set_light(device: &Device, light: Option<&Light>) -> Result<Box<Device>, Error> {
    let light = light.ok_or("this keyboard keeps the light it is given")?;
    change(device, |keyboard| keyboard.set_light(light)).map(Box::new)
}

/// Gives a key another job, or its own back, for good; returns the keyboard as it now is.
pub(crate) fn remap(device: &Device, control: u16, to: Option<Remap>) -> Result<Device, Error> {
    let [layer, key] = control.to_be_bytes();
    let layer = match u16::from(layer) << 8 {
        KEYS => Layer::Alone,
        FN_KEYS => Layer::WithFn,
        _ => return Err("this keyboard has no such key".into()),
    };
    change(device, |keyboard| keyboard.remap(layer, key, to))
}

/// The battery of each keyboard that tells it, and answers or did.
pub(crate) fn batteries() -> Vec<Sample> {
    let Ok(list) = list() else {
        return Vec::new();
    };
    let kind = DeviceType::Keyboard;
    keyboards::find_endpoints(&list)
        .iter()
        .filter(|endpoint| endpoint.may_tell_battery())
        .filter_map(|endpoint| {
            let sample = |name, status, connected| Sample {
                key: instance(BUS, &endpoint.instance),
                name,
                status,
                via: Via::Small { kind },
                connected,
                product_id: Some(endpoint.product_id),
            };
            let read = || {
                let _loans = quiet(&endpoint.path);
                let mut keyboard = endpoint.connect()?;
                let status = keyboard.battery()?;
                Ok(status.map(|status| (model_of(&*keyboard), status)))
            };
            Some(match ask(&endpoint.path, &called(endpoint), is_silence, read)? {
                Answer::Told((name, status)) => sample(name, Some(status), true),
                Answer::Silent => {
                    let name = endpoint.usb_name.clone();
                    sample(name.unwrap_or_else(|| Via::unnamed(kind).to_owned()), None, false)
                }
            })
        })
        .collect()
}

/// What the CLI shows of a keyboard plugged in: what it says, and its firmware.
pub type Report = Result<(Device, Option<String>), String>;

/// Every such keyboard plugged in, or why it cannot be read; only reads.
pub fn report() -> Result<Vec<Report>, Error> {
    let endpoints = keyboards::find_endpoints(&list()?);
    let read = |endpoint: &Endpoint| {
        let mut keyboard = connect(endpoint)?;
        let device = read_device(&mut *keyboard, endpoint)?;
        Ok((device, keyboard.firmware().map(str::to_owned)))
    };
    Ok(endpoints
        .iter()
        .map(|endpoint| {
            read(endpoint).map_err(|error: hidpp::Error| {
                let name = endpoint.usb_name.as_deref().unwrap_or("a keyboard");
                format!(
                    "{name} ({:04X}:{:04X}): {error}",
                    endpoint.vendor_id, endpoint.product_id
                )
            })
        })
        .collect())
}

/// Saves every keyboard that answers; returns the files. Nothing is written in the keyboards.
pub fn back_up_all() -> Result<Vec<PathBuf>, Error> {
    let safeguards = Safeguards::for_user()?;
    let mut files = Vec::new();
    for endpoint in keyboards::find_endpoints(&list()?) {
        if let Ok(mut keyboard) = endpoint.connect()
            && keyboard.given().is_none()
        {
            files.push(back_up(&mut *keyboard, &endpoint, safeguards.backup_dir())?);
        }
    }
    Ok(files)
}

/// The keyboard a backup comes from. Two that cannot be told apart are refused: the wrong one would
/// be written.
fn source_of(identity: &BackupIdentity, model: &str) -> Result<(Box<dyn KeptKeyboard>, Endpoint), Error> {
    let mut found = Vec::new();
    for endpoint in keyboards::find_endpoints(&list()?) {
        let Ok(keyboard) = connect(&endpoint) else {
            continue;
        };
        if model_of(&*keyboard) == model && keyboard.serial() == identity.unit_id.as_deref() {
            found.push((keyboard, endpoint));
        }
    }
    if found.len() > 1 {
        return Err(format!("several {model} are plugged in: leave only the one to put back").into());
    }
    found
        .pop()
        .ok_or_else(|| format!("the {model} this backup comes from does not answer").into())
}

/// What [`restore`] would change; nothing is written.
pub fn plan_restore(file: &Path) -> Result<RestorePlan, Error> {
    let (identity, backup) = MemoryBackup::from_text(&fs::read_to_string(file)?)?;
    let (mut keyboard, endpoint) = source_of(&identity, &backup.model)?;
    refuse_if_lent(&mut *keyboard, &endpoint, &backups::backup_dir()?)?;
    Ok(RestorePlan::new(backup.model, &keyboard.read_image()?, &backup.image))
}

/// Puts a backup back in the keyboard it comes from; returns how many places were different.
pub fn restore(file: &Path) -> Result<usize, Error> {
    let (identity, backup) = MemoryBackup::from_text(&fs::read_to_string(file)?)?;
    let (mut keyboard, endpoint) = source_of(&identity, &backup.model)?;
    write(&mut *keyboard, &endpoint, |keyboard| {
        Ok(keyboard.put_back(&backup.image)?)
    })
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::fake::{Answering, SimulatedKeychron, SimulatedWooting};
    use rigsapp_hid::kept_keyboards::Family;
    use rigsapp_hid::kept_keyboards::glorious::Glorious;
    use rigsapp_hid::kept_keyboards::keychron::{KEYCHRON, Keychron};

    use super::*;

    fn v1() -> (Keychron<SimulatedKeychron>, Endpoint) {
        let endpoint = Endpoint {
            family: Family::Keychron,
            path: "path".to_owned(),
            receiver: None,
            vendor_id: KEYCHRON,
            product_id: 0x0312,
            usage_page: 0xFF60,
            usage: 0x61,
            usb_name: None,
            serial: None,
            instance: "instance".to_owned(),
        };
        let keyboard = Keychron::connect(SimulatedKeychron::with_knob(0x0312), 0x0312, Some("Keychron V1"), None);
        (keyboard.unwrap(), endpoint)
    }

    #[test]
    fn nothing_is_written_in_a_keyboard_not_understood() {
        let mut keyboard = wooting::Wooting::connect(SimulatedWooting::older(), 0x1310, None).unwrap();
        let refused = write(&mut keyboard, &v1().1, |_| -> Result<(), Error> {
            unreachable!("nothing may be written")
        });
        assert!(refused.unwrap_err().to_string().contains("2.13 or later"));
    }

    #[test]
    fn only_the_keys_that_changed_have_a_job() {
        let (mut keyboard, endpoint) = v1();
        let device = read_device(&mut keyboard, &endpoint).unwrap();
        assert_eq!((device.maker.name(), device.name.as_str()), ("Keychron", "V1"));
        assert!(device.takes_keys && device.jobs.is_empty() && device.remappable.contains(&0xB001));
        keyboard.remap(Layer::Alone, 1, Some(Remap::Nothing)).unwrap();
        let device = read_device(&mut keyboard, &endpoint).unwrap();
        assert_eq!(device.jobs, [(0xB001, Some(Remap::Nothing))]);
    }

    #[test]
    fn a_keyboard_is_saved_once_with_all_it_holds() {
        let dir = std::env::temp_dir().join(format!("rigsapp-kept-{}", std::process::id()));
        let (mut keyboard, endpoint) = v1();
        back_up_once(&mut keyboard, &endpoint, &dir).unwrap();
        back_up_once(&mut keyboard, &endpoint, &dir).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let file = backups::original(&dir, "Keychron V1", None).unwrap();
        let (identity, backup) = MemoryBackup::from_text(&fs::read_to_string(file).unwrap()).unwrap();
        assert_eq!(identity.firmware.as_deref(), Some("v1.0.1"));
        assert_eq!(backup.image, keyboard.read_image().unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    const RED: Light = Light::Colours {
        everywhere: Rgb::new(255, 0, 0),
        keys: Vec::new(),
    };

    /// The tests share the loans: a picture is skipped while another one asks.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    fn on_loan(fake: &SimulatedKeychron, path: &str) -> OnLoan {
        let fake = fake.clone();
        let open = move || {
            let keyboard = Keychron::connect(fake.clone(), 0x0312, Some("Keychron V1"), None)?;
            Ok(Box::new(keyboard) as Box<dyn KeptKeyboard>)
        };
        let live = open().unwrap().live().unwrap();
        let dir = folder().join("backups");
        OnLoan::by((path, &key_of(&*open().unwrap(), &v1().1)), dir, live, Box::new(open))
    }

    fn folder() -> PathBuf {
        let name = thread::current().name().unwrap_or_default().replace(':', "-");
        std::env::temp_dir().join(format!("rigsapp-{}-{name}", std::process::id()))
    }

    #[test]
    fn a_keyboard_on_loan_is_read_and_changed_with_its_own_light() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        for fake in [
            SimulatedKeychron::with_key_colours(0x0312),
            SimulatedKeychron::with_knob(0x0312),
        ] {
            fake.state().lights[1] = [6, 0];
            let own = fake.state().lights;
            let path = format!("loan {}", fake.state().key_colours.len());
            let mut shown = on_loan(&fake, &path);
            shown.show(&RED, 0).unwrap();
            assert_ne!(fake.state().lights, own);
            let is_kept = |fake: &SimulatedKeychron| fake.state().requests.iter().any(|request| request[0] == 0x09);
            // Read or changed meanwhile: its own light first, and nothing is drawn.
            {
                let mut loans = quiet(&path);
                let mut other = Keychron::connect(fake.clone(), 0x0312, Some("Keychron V1"), None).unwrap();
                settle(&mut loans, &mut other, (&path, &shown.key), &shown.dir, false).unwrap();
                assert_eq!(fake.state().lights, own);
                shown.show(&Light::Off, 0).unwrap();
                assert_eq!(fake.state().lights, own);
                assert!(!is_kept(&fake));
                other
                    .set_light(&Light::Cycle {
                        period_ms: 4000,
                        brightness: 100,
                    })
                    .unwrap();
            }
            let own = fake.state().lights;
            fake.state().requests.clear();
            shown.show(&RED, 0).unwrap();
            assert_ne!(fake.state().lights, own);
            // One that stops answering, then comes back as Rigsapp left it.
            fake.state().asleep = true;
            shown.picture.clear();
            shown.light = None;
            assert!(shown.show(&RED, 0).is_err());
            fake.state().asleep = false;
            shown.show(&RED, 0).unwrap();
            shown.give_back();
            assert_eq!(fake.state().lights, own);
            assert!(!is_kept(&fake));
        }
        fs::remove_dir_all(folder()).unwrap();
    }

    #[test]
    fn the_shared_light_is_never_saved_as_its_own() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let (_, endpoint) = v1();
        for fake in [
            SimulatedKeychron::with_key_colours(0x0312),
            SimulatedKeychron::with_knob(0x0312),
        ] {
            fake.state().lights[1] = [6, 0];
            let own = fake.state().lights;
            let connect = || Keychron::connect(fake.clone(), 0x0312, Some("Keychron V1"), None).unwrap();
            let before = connect().read_image().unwrap();
            let path = format!("saved {}", fake.state().key_colours.len());
            let mut shown = on_loan(&fake, &path);
            let dir = shown.dir.clone();
            shown.show(&RED, 0).unwrap();
            // Another program sees it lit, whatever it shows.
            let refused = back_up(&mut connect(), &endpoint, &dir).unwrap_err().to_string();
            assert!(refused.contains("turn that light off"), "{refused}");
            assert!(!dir.exists());
            // The keyboard was unplugged: it has its own light, and can be saved.
            let lit = std::mem::replace(&mut fake.state().lights, own);
            back_up(&mut connect(), &endpoint, &dir).unwrap();
            fake.state().lights = lit;
            // This program stopped at once, and starts again: it knows what the keyboard is owed.
            LOANS.lock().unwrap().remove(&path);
            lights_them();
            let mut keyboard = connect();
            settle(&mut quiet(&path), &mut keyboard, (&path, &shown.key), &dir, false).unwrap();
            assert_eq!(fake.state().lights, own);
            let file = back_up(&mut keyboard, &endpoint, &dir).unwrap();
            let (_, saved) = MemoryBackup::from_text(&fs::read_to_string(file).unwrap()).unwrap();
            assert_eq!(saved.image, before);
            fs::remove_dir_all(folder()).unwrap();
        }
    }

    #[test]
    fn what_a_silent_keyboard_was_given_is_kept_here() {
        let dir = std::env::temp_dir().join(format!("rigsapp-given-keys-{}", std::process::id()));
        let open = || {
            let fake = Answering::new((), |(), _| None);
            Glorious::connect(fake, 0x320F, 0x5044).unwrap().without_waiting()
        };
        let mut endpoint = v1().1;
        (endpoint.vendor_id, endpoint.product_id) = (0x320F, 0x5044);
        let mut keyboard = open();
        keyboard.set_option("report-rate", 500.into()).unwrap();
        let key = key_of(&keyboard, &endpoint);
        given::write(&key, identity_of(&keyboard, &endpoint), keyboard.given().unwrap(), &dir).unwrap();

        let mut keyboard = open();
        assert!(given::read(&key, "Glorious GMMK 2", &dir).is_none());
        keyboard.recall(given::read(&key, &model_of(&keyboard), &dir).unwrap());
        let device = read_device(&mut keyboard, &endpoint).unwrap();
        let rate = device.options.iter().find(|option| option.id == "report-rate").unwrap();
        assert_eq!(rate.value.number(), Some(500));
        assert!(device.guessed.iter().any(|id| id == "brightness"));
        assert!(!device.guessed.iter().any(|id| id == "report-rate"));
        fs::remove_dir_all(dir).unwrap();
    }
}
