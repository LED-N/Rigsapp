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
//! Written from documentation, and tried on simulated keyboards only.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use rigsapp_core::log;
use rigsapp_hid::backup_file::BackupIdentity;
use rigsapp_hid::kept_keyboards::{self as keyboards, Endpoint, Job, KeptKeyboard, Layer, wooting};
use rigsapp_hid::listing::{self, HidList};
use rigsapp_hid::logitech_hidpp20::options::OptionValue;
use rigsapp_hid::logitech_hidpp20::{self as hidpp, DeviceType, GameKeys, Light};
use rigsapp_hid::small_makers::{MemoryBackup, is_silence};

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
        match connect(&endpoint).and_then(|mut keyboard| read_device(&mut *keyboard, &endpoint)) {
            Ok(device) => scan.devices.push(device),
            Err(error) => scan.unread.push(format!("{}: {error}", called(&endpoint))),
        }
        scan.endpoints.push(endpoint.path);
    }
    Ok(())
}

pub(crate) fn read_at(place: &Place) -> Result<Option<Device>, Error> {
    let endpoint = endpoint_at(place)?;
    match connect(&endpoint).and_then(|mut keyboard| read_device(&mut *keyboard, &endpoint)) {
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
    let mut keyboard = match open(&endpoint) {
        Err(error) if is_silence(&error) => return Err(asleep(device).into()),
        connected => connected?,
    };
    if key_of(&*keyboard, &endpoint) != device.key {
        return Err(another(device).into());
    }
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
    let image = keyboard.read_image()?;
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
    let (mut keyboard, _) = source_of(&identity, &backup.model)?;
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
