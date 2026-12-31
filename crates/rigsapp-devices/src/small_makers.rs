//! The mice, headsets and lights of the small makers ([`rigsapp_hid::small_makers`]), and the game controllers that keep
//! their settings ([`rigsapp_hid::controllers`]), given and changed as Logitech's
//! are ([`crate::logitech`]).
//!
//! They keep everything themselves: a change is written in their permanent memory, and Rigsapp
//! neither remembers it nor gives it back. Before the first change of a run to a profile, all
//! that Rigsapp may change in it is saved in the backup folder; the CLI puts it back.
//!
//! Some of Glorious's and ASUS' take their settings without ever telling them: what Rigsapp gave each is
//! in a file of its own, and stands for what the mouse holds. There is nothing to save before.
//!
//! Written from documentation, and tried on simulated mice only.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use rigsapp_hid::backup_file::BackupIdentity;
use rigsapp_hid::listing::{self, HidList};
use rigsapp_hid::logitech_hidpp20::options::OptionValue;
use rigsapp_hid::logitech_hidpp20::{self as hidpp, DeviceType, GameKeys};
use rigsapp_hid::small_makers::{self as mice, Endpoint, Image, MemoryBackup, PROFILE, SmallMouse};

use crate::Error;
use crate::backups;
use crate::battery::ask::{Answer, ask};
use crate::battery::{Sample, Via};
use crate::given;
use crate::inventory::instance;
use crate::logitech::{Changed, Device, Events, Maker, Place, SMALL_INDEX, Scan, another, asleep};
use crate::razer::{Remap, SNIPER_DPI, Special};
use crate::restore_plan::RestorePlan;
use crate::safeguards::Safeguards;

/// The start of the battery keys of these mice.
pub(crate) const BUS: &str = "small";

/// The number of a button's control: this and the button's role
/// ([`mice::buttons::role`]).
pub const BUTTONS: u16 = 0xA000;

/// What some of these mice do by themselves, in the order they are offered.
const OF_THE_MOUSE: [Remap; 11] = [
    Remap::Mouse(1),
    Remap::Mouse(2),
    Remap::Mouse(3),
    Remap::Mouse(4),
    Remap::Mouse(5),
    Remap::Special(Special::DpiUp),
    Remap::Special(Special::DpiDown),
    Remap::Special(Special::DpiCycle),
    Remap::Special(Special::Sniper(SNIPER_DPI)),
    Remap::Special(Special::TiltLeft),
    Remap::Special(Special::TiltRight),
];

/// Whether one of these mice may have this USB vendor.
pub fn is_vendor(vendor_id: u16) -> bool {
    mice::vendors().any(|vendor| vendor == vendor_id)
}

fn list() -> Result<HidList, Error> {
    Ok(HidList::of(mice::vendors().map(listing::Wanted::vendor))?)
}

/// The endpoints of `list`, those of one device together.
fn by_device(list: &HidList) -> Vec<Vec<Endpoint>> {
    let mut devices: Vec<Vec<Endpoint>> = Vec::new();
    for endpoint in mice::find_endpoints(list) {
        match devices.last_mut() {
            Some(last) if last[0].instance == endpoint.instance => last.push(endpoint),
            _ => devices.push(vec![endpoint]),
        }
    }
    devices
}

/// Opens the mouse; one that never tells its settings has back what Rigsapp gave it.
fn open(endpoint: &Endpoint) -> Result<SmallMouse, hidpp::Error> {
    let mut mouse = endpoint.connect()?;
    if mouse.given().is_some()
        && let Ok(dir) = given::dir()
    {
        recall(&mut mouse, endpoint, &dir);
    }
    Ok(mouse)
}

fn recall(mouse: &mut SmallMouse, endpoint: &Endpoint, dir: &Path) {
    if let Some(image) = given::read(&key_of(mouse, endpoint), &model_of(mouse), dir) {
        mouse.recall(image);
    }
}

fn remember(mouse: &SmallMouse, endpoint: &Endpoint, dir: &Path) -> Result<(), Error> {
    match mouse.given() {
        Some(image) => given::write(&key_of(mouse, endpoint), identity_of(mouse, endpoint), image, dir),
        None => Ok(()),
    }
}

fn model_of(mouse: &SmallMouse) -> String {
    format!("{} {}", mouse.maker(), mouse.name())
}

fn identity_of(mouse: &SmallMouse, endpoint: &Endpoint) -> BackupIdentity {
    BackupIdentity {
        device: model_of(mouse),
        vendor_id: endpoint.vendor_id,
        product_id: endpoint.product_id,
        unit_id: mouse.serial().map(str::to_owned),
        firmware: None,
        created: String::new(),
    }
}

/// Opens the first endpoint that answers. When none does, a silence tells the most: the mouse is
/// asleep.
fn connect(endpoints: &[Endpoint]) -> Result<(SmallMouse, &Endpoint), hidpp::Error> {
    let mut why = None;
    for endpoint in endpoints {
        match open(endpoint) {
            Ok(mouse) => return Ok((mouse, endpoint)),
            Err(error) if why.is_none() || mice::is_silence(&error) => why = Some(error),
            Err(_) => {}
        }
    }
    Err(why.unwrap_or_else(|| hidpp::Error::Refused("it has no collection to talk to".to_owned())))
}

fn key_of(mouse: &SmallMouse, endpoint: &Endpoint) -> String {
    let who = mouse.serial().unwrap_or(&endpoint.instance);
    instance(BUS, &format!("{}|{who}", model_of(mouse)))
}

/// For the log.
fn called(endpoint: &Endpoint) -> String {
    let Endpoint {
        vendor_id,
        product_id,
        usage_page,
        usage,
        usb_name,
        ..
    } = endpoint;
    format!(
        "{} ({vendor_id:04X}:{product_id:04X}, {usage_page:04X}:{usage:04X})",
        usb_name.as_deref().unwrap_or("a device")
    )
}

pub(crate) fn scan(scan: &mut Scan) -> Result<(), Error> {
    for endpoints in by_device(&list()?) {
        let read = connect(&endpoints).and_then(|(mut mouse, endpoint)| read_device(&mut mouse, endpoint));
        match read {
            Ok(device) => scan.devices.push(device),
            Err(error) => scan.unread.push(format!("{}: {error}", called(&endpoints[0]))),
        }
        scan.endpoints
            .extend(endpoints.into_iter().map(|endpoint| endpoint.path));
    }
    Ok(())
}

pub(crate) fn read_at(place: &Place) -> Result<Option<Device>, Error> {
    let endpoint = endpoint_at(place)?;
    match open(&endpoint) {
        Ok(mut mouse) => Ok(Some(read_device(&mut mouse, &endpoint)?)),
        Err(error) if mice::is_silence(&error) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn endpoint_at(place: &Place) -> Result<Endpoint, Error> {
    // The others of the same device too: some mice answer on another collection.
    mice::find_endpoints(&list()?)
        .into_iter()
        .find(|endpoint| endpoint.path == place.endpoint)
        .ok_or_else(|| "the device is no longer plugged in".into())
}

/// Opens `device`, unless another one took its place.
fn open_same(device: &Device) -> Result<(SmallMouse, Endpoint), Error> {
    let endpoint = endpoint_at(&device.place)?;
    match open(&endpoint) {
        Ok(mouse) if key_of(&mouse, &endpoint) == device.key => Ok((mouse, endpoint)),
        Ok(_) => Err(another(device).into()),
        Err(error) if mice::is_silence(&error) => Err(asleep(device).into()),
        Err(error) => Err(error.into()),
    }
}

fn kind_of(endpoint: &Endpoint) -> DeviceType {
    if endpoint.is_controller() {
        DeviceType::Gamepad
    } else if endpoint.is_headset() {
        DeviceType::Headset
    } else if endpoint.is_keyboard() {
        DeviceType::Keyboard
    } else {
        DeviceType::Mouse
    }
}

fn read_device(mouse: &mut SmallMouse, endpoint: &Endpoint) -> Result<Device, hidpp::Error> {
    let image = mouse.read_image()?;
    let jobs = mouse.jobs(&image);
    let control = |role: u8| BUTTONS + u16::from(role);
    Ok(Device {
        key: key_of(mouse, endpoint),
        maker: Maker::Small(mouse.maker()),
        name: mouse.name().to_owned(),
        kind: Some(kind_of(endpoint)),
        base: None,
        place: Place {
            endpoint: endpoint.path.clone(),
            device_index: SMALL_INDEX,
        },
        options: mouse.options(&image),
        controls: Vec::new(),
        thumb_wheel_notch: None,
        game_keys: GameKeys::default(),
        live: None,
        lights: None,
        light: None,
        events: Events::default(),
        remappable: jobs.iter().map(|&(role, _)| control(role)).collect(),
        jobs: jobs
            .into_iter()
            .filter(|&(role, job)| job != mouse.own_job(role))
            .map(|(role, job)| (control(role), job))
            .collect(),
        takes_keys: mouse.can_do(Remap::Key { usage: 4, modifiers: 0 }),
        can: OF_THE_MOUSE.into_iter().filter(|job| mouse.can_do(*job)).collect(),
        depths: Vec::new(),
        travel: 0,
        guessed: given::unknown(mouse.guesses(), mouse.given().is_some()),
        read_only: false,
        refused: Vec::new(),
    })
}

/// Changes a setting of the mouse, for good.
pub(crate) fn set_option(device: &Device, id: &str, value: OptionValue) -> Result<Changed, Error> {
    let (mut mouse, endpoint) = open_same(device)?;
    write(&mut mouse, &endpoint, |mouse| Ok(mouse.set_option(id, value)?))
        .and_then(|option| Ok((option, read_device(&mut mouse, &endpoint)?)))
        .map(|(option, now)| Changed {
            option,
            all: Some(now.options),
            device: None,
        })
}

/// Gives a button another job, or its own back, for good; returns the mouse as it now is.
pub fn remap(device: &Device, control: u16, to: Option<Remap>) -> Result<Device, Error> {
    let role = control.checked_sub(BUTTONS).and_then(|role| u8::try_from(role).ok());
    let role = role.ok_or("this device has no such button")?;
    let (mut mouse, endpoint) = open_same(device)?;
    write(&mut mouse, &endpoint, |mouse| Ok(mouse.remap(role, to)?))?;
    Ok(read_device(&mut mouse, &endpoint)?)
}

/// One write at a time among Rigsapp's programs, after a backup.
fn write<R>(
    mouse: &mut SmallMouse,
    endpoint: &Endpoint,
    change: impl FnOnce(&mut SmallMouse) -> Result<R, Error>,
) -> Result<R, Error> {
    let safeguards = Safeguards::for_user()?;
    safeguards.refuse_if_vendor_app_runs(endpoint.vendor_id)?;
    let _lock = safeguards.lock()?;
    if mouse.given().is_none() {
        back_up_once(mouse, endpoint, safeguards.backup_dir())?;
        return change(mouse);
    }
    // Even when a change fails, a part of it may have reached the mouse.
    let changed = change(mouse);
    remember(mouse, endpoint, &given::dir()?)?;
    changed
}

/// A mouse, and its profile.
type Saved = (String, Option<i32>);

/// The profiles saved since this program started.
static SAVED: Mutex<Option<HashSet<Saved>>> = Mutex::new(None);

fn back_up_once(mouse: &mut SmallMouse, endpoint: &Endpoint, dir: &Path) -> Result<(), Error> {
    let image = mouse.read_image()?;
    let options = mouse.options(&image);
    let profile = options.iter().find(|option| option.id == PROFILE);
    // A backup holds the profile in use only.
    let which = (
        key_of(mouse, endpoint),
        profile.and_then(|option| option.value.number()),
    );
    let mut saved = SAVED.lock().unwrap_or_else(PoisonError::into_inner);
    let saved = saved.get_or_insert_default();
    if saved.contains(&which) {
        return Ok(());
    }
    back_up(mouse, endpoint, image, dir)?;
    saved.insert(which);
    Ok(())
}

fn back_up(mouse: &SmallMouse, endpoint: &Endpoint, image: Image, dir: &Path) -> Result<PathBuf, Error> {
    let (model, identity) = (model_of(mouse), identity_of(mouse, endpoint));
    backups::save_small_mouse(&MemoryBackup { model, image }, identity, dir)
}

/// What the CLI shows of each mouse plugged in, or why it cannot; only reads.
pub fn report() -> Result<Vec<Result<Device, String>>, Error> {
    let mut found = Scan::default();
    scan(&mut found)?;
    let devices = found.devices.into_iter().map(Ok);
    Ok(devices.chain(found.unread.into_iter().map(Err)).collect())
}

/// The mouse a backup comes from. Two mice of its model that cannot be told apart are refused: the
/// wrong one would be written.
fn source_of(identity: &BackupIdentity, model: &str) -> Result<(SmallMouse, Endpoint), Error> {
    let list = list()?;
    let mut found = Vec::new();
    for endpoints in by_device(&list) {
        let Ok((mouse, endpoint)) = connect(&endpoints) else {
            continue;
        };
        if model_of(&mouse) == model && may_be_it(identity.unit_id.as_deref(), mouse.serial()) {
            let endpoint = endpoint.clone();
            found.push((mouse, endpoint));
        }
    }
    if found.len() > 1 {
        return Err(format!("several {model} are plugged in: leave only the one to put back").into());
    }
    found
        .pop()
        .ok_or_else(|| format!("the {model} this backup comes from is not plugged in, or does not answer").into())
}

/// Whether a device of the right model may be the one a backup comes from, by their serial numbers.
fn may_be_it(saved: Option<&str>, here: Option<&str>) -> bool {
    saved.is_none() || here.is_none() || saved == here
}

/// What [`restore`] would change; nothing is written.
pub fn plan_restore(file: &Path) -> Result<RestorePlan, Error> {
    let (identity, backup) = MemoryBackup::from_text(&fs::read_to_string(file)?)?;
    let (mut mouse, _) = source_of(&identity, &backup.model)?;
    let now = mouse.read_image()?;
    let wanted = mouse.options(&backup.image);
    let settings = mouse
        .options(&now)
        .into_iter()
        .filter_map(|option| {
            let then = wanted.iter().find(|wanted| wanted.id == option.id)?.value;
            (then != option.value).then(|| (option.id, option.value.to_string(), then.to_string()))
        })
        .collect();
    Ok(RestorePlan {
        settings,
        ..RestorePlan::new(backup.model, &now, &backup.image)
    })
}

/// Puts a backup back in the mouse it comes from; returns how many places were different.
pub fn restore(file: &Path) -> Result<usize, Error> {
    let (identity, backup) = MemoryBackup::from_text(&fs::read_to_string(file)?)?;
    let (mut mouse, endpoint) = source_of(&identity, &backup.model)?;
    write(&mut mouse, &endpoint, |mouse| Ok(mouse.put_back(&backup.image)?))
}

/// The battery of each mouse that has one, and answers or did.
pub(crate) fn batteries() -> Vec<Sample> {
    let Ok(list) = list() else {
        return Vec::new();
    };
    by_device(&list)
        .iter()
        .filter_map(|endpoints| {
            let sample = |name, status, connected| Sample {
                key: instance(BUS, &endpoints[0].instance),
                name,
                status,
                via: Via::Small {
                    kind: kind_of(&endpoints[0]),
                },
                connected,
                product_id: Some(endpoints[0].product_id),
            };
            let read = || {
                let (mut mouse, _) = connect(endpoints)?;
                if !mouse.has_battery() {
                    return Ok(None);
                }
                let status = mouse.battery()?;
                Ok(status.map(|status| (model_of(&mouse), status)))
            };
            Some(
                match ask(&endpoints[0].path, &called(&endpoints[0]), mice::is_silence, read)? {
                    Answer::Told((name, status)) => sample(name, Some(status), true),
                    Answer::Silent => {
                        let name = endpoints[0].usb_name.clone();
                        let name = name.unwrap_or_else(|| Via::unnamed(kind_of(&endpoints[0])).to_owned());
                        sample(name, None, false)
                    }
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::fake::{Answering, SimulatedCompx};
    use rigsapp_hid::small_makers::Family;
    use rigsapp_hid::small_makers::compx::{self, Compx};
    use rigsapp_hid::small_makers::glorious_wireless::{self, Wireless};

    use super::*;

    fn maya() -> (SmallMouse, SimulatedCompx, Endpoint) {
        let fake = SimulatedCompx::new([0x0B, 4, 2, 0]);
        let link = Compx::new(fake.clone(), false).without_waiting();
        let endpoint = Endpoint {
            family: Family::Compx,
            path: "path".to_owned(),
            answers: None,
            vendor_id: compx::COMPX,
            product_id: 0xF50F,
            usage_page: 0xFF02,
            usage: 2,
            usb_name: None,
            instance: "instance".to_owned(),
        };
        (
            compx::connect(link, compx::COMPX, 0xF50F, None).unwrap(),
            fake,
            endpoint,
        )
    }

    #[test]
    fn only_the_buttons_that_changed_have_a_job() {
        let (mut mouse, _, endpoint) = maya();
        let device = read_device(&mut mouse, &endpoint).unwrap();
        assert_eq!((device.maker.name(), device.name.as_str()), ("Lamzu", "Maya"));
        assert_eq!(device.remappable, [0xA001, 0xA002, 0xA003, 0xA004, 0xA005, 0xA006]);
        assert!(device.jobs.is_empty() && device.takes_keys && device.can.contains(&Remap::Mouse(3)));
        mouse.remap(4, Some(Remap::Nothing)).unwrap();
        let device = read_device(&mut mouse, &endpoint).unwrap();
        assert_eq!(device.jobs, [(0xA004, Some(Remap::Nothing))]);
    }

    #[test]
    fn what_a_silent_mouse_was_given_comes_back() {
        let dir = std::env::temp_dir().join(format!("rigsapp-given-{}", std::process::id()));
        // It takes everything and only tells its battery.
        let answer = |_: &mut (), report: &[u8]| {
            let mut reply = report[1..].to_vec();
            reply[0] = if report[6] & 0x80 == 0 || report[5..7] == [0, 0x83] {
                0xA1
            } else {
                0xA2
            };
            Some(reply)
        };
        let connect = || {
            let link = Wireless::new(Answering::new((), answer), 0x258A, 0x2022).unwrap();
            glorious_wireless::connect(link.without_waiting(), 0x258A, 0x2022).unwrap()
        };
        let mut endpoint = maya().2;
        (endpoint.vendor_id, endpoint.product_id) = (0x258A, 0x2022);
        let mut mouse = connect();
        mouse.set_option("dpi-step-1", 1300.into()).unwrap();
        remember(&mouse, &endpoint, &dir).unwrap();

        let mut mouse = connect();
        recall(&mut mouse, &endpoint, &dir);
        let device = read_device(&mut mouse, &endpoint).unwrap();
        let first = device.options.iter().find(|option| option.id == "dpi-step-1").unwrap();
        assert_eq!(first.value.number(), Some(1300));
        assert!(device.guessed.iter().any(|id| id == "report-rate"));
        assert!(!device.guessed.iter().any(|id| id == "dpi-step-1"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn each_profile_is_saved_once() {
        let dir = std::env::temp_dir().join(format!("rigsapp-small-{}", std::process::id()));
        let (mut mouse, fake, endpoint) = maya();
        let count = || fs::read_dir(&dir).unwrap().count();
        back_up_once(&mut mouse, &endpoint, &dir).unwrap();
        back_up_once(&mut mouse, &endpoint, &dir).unwrap();
        assert_eq!(count(), 1);
        fake.state().profile = 1;
        back_up_once(&mut mouse, &endpoint, &dir).unwrap();
        assert_eq!(count(), 2);
        let file = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        let (identity, backup) = MemoryBackup::from_text(&fs::read_to_string(file).unwrap()).unwrap();
        assert_eq!(
            (identity.device.as_str(), backup.model.as_str()),
            ("Lamzu Maya", "Lamzu Maya")
        );
        assert!(!identity.created.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
