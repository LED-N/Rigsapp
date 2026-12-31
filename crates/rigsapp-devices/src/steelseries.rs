//! The mice and headsets of SteelSeries, given and changed as Logitech's are ([`crate::logitech`]).
//! Its Apex keyboards are in the device base; only the battery of the wireless ones is here.
//!
//! Everything goes to a device's working memory: it forgets it when it is turned off, and what the
//! user chose is given back when it comes back. A mouse does not say how it is set: what is shown
//! is what a new one does, changed by what the user chose, and nothing else is ever sent to it.
//! Most headsets say it.
//!
//! Written from documentation, and tried on simulated devices only.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use rigsapp_core::device_db::DeviceDb;
use rigsapp_hid::Transport;
use rigsapp_hid::battery::{BatteryStatus, Charging};
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::listing::{self, HidList};
use rigsapp_hid::logitech_hidpp20::options::{DeviceOption, OptionValue};
use rigsapp_hid::logitech_hidpp20::{self as hidpp, DeviceType, GameKeys, Light};
use rigsapp_hid::razer::Remap;
use rigsapp_hid::steelseries_apex::{self as apex, ApexDevice};
use rigsapp_hid::steelseries_headsets::{self as headsets, Arctis, ArctisEndpoint, StationScreen};
pub use rigsapp_hid::steelseries_mice::VENDOR_ID as VENDOR;
pub use rigsapp_hid::steelseries_mice::buttons::BUTTONS;
use rigsapp_hid::steelseries_mice::buttons::{Jobs, possible};
use rigsapp_hid::steelseries_mice::models::Link;
use rigsapp_hid::steelseries_mice::{self as mice, Mouse, RivalEndpoint};

use crate::Error;
use crate::battery::ask::{Answer, ask};
use crate::battery::{Sample, Via};
use crate::inventory::instance;
use crate::logitech::{
    ARCTIS_INDEX, AllWanted, Changed, Device, Events, Maker, Place, RIVAL_INDEX, Scan, Wanted, another, asleep,
};

/// The start of the battery keys of these devices.
pub(crate) const BUS: &str = "steelseries";

/// How a mouse or a headset is set, as far as Rigsapp knows, by [`Device::key`]: a change to one of its settings
/// is often sent with others, which it may not tell.
static STATES: LazyLock<Mutex<HashMap<String, State>>> = LazyLock::new(Mutex::default);

#[derive(Debug, Clone, Default, PartialEq)]
struct State {
    options: Vec<DeviceOption>,
    jobs: Jobs,
}

fn states() -> MutexGuard<'static, HashMap<String, State>> {
    STATES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn list() -> Result<HidList, Error> {
    Ok(HidList::of([listing::Wanted::vendor(VENDOR)])?)
}

fn is_silence(error: &hidpp::Error) -> bool {
    mice::is_silence(error)
}

/// The same for a wireless mouse by its receiver and by its cable: it is the same mouse. Nothing
/// tells two of one model apart.
fn mouse_key(endpoint: &RivalEndpoint) -> String {
    let name = endpoint.model.name;
    match endpoint.link {
        Link::Wired => instance(BUS, &format!("{name}|{}", endpoint.instance)),
        _ => instance(BUS, name),
    }
}

fn headset_key(endpoint: &ArctisEndpoint) -> String {
    instance(BUS, &format!("{}|{}", endpoint.model.name, endpoint.instance))
}

/// For the log.
fn called(name: &str, product_id: u16) -> String {
    format!("SteelSeries {name} ({VENDOR:04X}:{product_id:04X})")
}

pub(crate) fn scan(wanted: &AllWanted, scan: &mut Scan) -> Result<(), Error> {
    let list = list()?;
    let unread = |name: &str, product_id: u16, error: &hidpp::Error| format!("{}: {error}", called(name, product_id));
    for endpoint in mice::find_endpoints(&list) {
        match open_mouse(&endpoint).and_then(|mut mouse| read_mouse(&mut mouse, &endpoint, wanted)) {
            Ok(device) => {
                // By its cable: read last, it takes the place of the one behind the receiver.
                scan.devices.retain(|known| known.key != device.key);
                scan.devices.push(device);
            }
            Err(error) => scan
                .unread
                .push(unread(endpoint.model.name, endpoint.product_id, &error)),
        }
        scan.endpoints.push(endpoint.path);
    }
    for endpoint in headsets::find_endpoints(&list) {
        match open_headset(&endpoint).and_then(|mut headset| read_headset(&mut headset, &endpoint, wanted)) {
            Ok(device) => scan.devices.push(device),
            Err(error) => scan
                .unread
                .push(unread(endpoint.model.name, endpoint.product_id, &error)),
        }
        scan.endpoints.push(endpoint.path);
    }
    Ok(())
}

fn open_mouse(endpoint: &RivalEndpoint) -> Result<Mouse<HidTransport>, hidpp::Error> {
    Mouse::connect(endpoint.open()?, endpoint.model, endpoint.link)
}

fn open_headset(endpoint: &ArctisEndpoint) -> Result<Arctis<HidTransport>, hidpp::Error> {
    Ok(Arctis::new(endpoint.open()?, endpoint.model))
}

pub(crate) fn is_index(device_index: u8) -> bool {
    matches!(device_index, RIVAL_INDEX | ARCTIS_INDEX)
}

pub(crate) fn read_at(place: &Place, wanted: &AllWanted) -> Result<Option<Device>, Error> {
    let read = if place.device_index == ARCTIS_INDEX {
        let endpoint = headset_at(place)?;
        open_headset(&endpoint).and_then(|mut headset| read_headset(&mut headset, &endpoint, wanted))
    } else {
        let endpoint = mouse_at(place)?;
        open_mouse(&endpoint).and_then(|mut mouse| read_mouse(&mut mouse, &endpoint, wanted))
    };
    match read {
        Ok(device) => Ok(Some(device)),
        Err(error) if is_silence(&error) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// What the screen of its station shows, when Rigsapp fills it: chosen here, never sent as such.
pub const STATION_SCREEN: &str = "station-screen";

/// The pages of [`STATION_SCREEN`], by the number of the choice; the first: the station's own.
pub const STATION_PAGES: std::ops::RangeInclusive<i32> = 0..=6;

fn station_screen(shown: i32) -> DeviceOption {
    DeviceOption::choice(STATION_SCREEN, STATION_PAGES.collect::<Vec<_>>(), shown)
}

/// The screen of the station of `device`.
pub fn open_station(place: &Place) -> Result<StationScreen<HidTransport>, Error> {
    let screen = headset_at(place)?.open_screen().ok_or("this headset has no screen")?;
    Ok(screen.map_err(hidpp::Error::from)?)
}

pub(crate) fn set_option(device: &Device, id: &str, value: OptionValue) -> Result<Changed, Error> {
    if id == STATION_SCREEN {
        // Rigsapp's own work: the headset has nothing to be told.
        let shown = value.number().filter(|shown| STATION_PAGES.contains(shown));
        return Ok(Changed {
            option: station_screen(shown.ok_or("this is not one of the screens")?),
            all: None,
            device: None,
        });
    }
    if device.place.device_index == ARCTIS_INDEX {
        let endpoint = headset_at(&device.place)?;
        if headset_key(&endpoint) != device.key {
            return Err(another(device).into());
        }
        let mut headset = awake(device, open_headset(&endpoint))?;
        // Its dongle takes everything, headset or not.
        awake(device, headset.battery())?;
        return Ok(Changed {
            option: change_headset(&mut headset, device, id, value)?,
            all: None,
            device: None,
        });
    }
    let mut mouse = open_same(device)?;
    let (option, all) = change_option(&mut mouse, device, id, value)?;
    Ok(Changed {
        option,
        all: Some(all),
        device: None,
    })
}

/// The values sent along with this one are those known now: `device` may be older.
fn change_headset<T: Transport>(
    headset: &mut Arctis<T>,
    device: &Device,
    id: &str,
    value: OptionValue,
) -> Result<DeviceOption, Error> {
    let mut state = state_of(device);
    headset.knows(&state.options);
    let now = awake(device, headset.set_option(id, value))?;
    if let Some(option) = state.options.iter_mut().find(|option| option.id == id) {
        *option = now.clone();
    }
    states().insert(device.key.clone(), state);
    Ok(now)
}

fn change_option<T: Transport>(
    mouse: &mut Mouse<T>,
    device: &Device,
    id: &str,
    value: OptionValue,
) -> Result<(DeviceOption, Vec<DeviceOption>), Error> {
    let mut state = state_of(device);
    mouse.set_option(&mut state.options, id, value)?;
    let all = state.options.clone();
    states().insert(device.key.clone(), state);
    let option = all.iter().find(|option| option.id == id).cloned();
    Ok((option.ok_or("this setting is gone")?, all))
}

/// What the device is known to do now: `device` may have been read before the last change.
fn state_of(device: &Device) -> State {
    states().get(&device.key).cloned().unwrap_or_else(|| State {
        options: device.options.clone(),
        jobs: device
            .jobs
            .iter()
            .filter_map(|&(control, job)| Some((control, job?)))
            .collect(),
    })
}

pub(crate) fn set_light(device: &Device, light: Option<&Light>) -> Result<(), Error> {
    let mut mouse = open_same(device)?;
    match light {
        Some(light) => mouse.show_light(light)?,
        None => mouse.show_factory_light()?,
    }
    Ok(())
}

/// Gives a button another job, or its own back.
pub fn remap(device: &Device, control: u16, to: Option<Remap>) -> Result<(), Error> {
    change_job(&mut open_same(device)?, device, control, to)
}

fn change_job<T: Transport>(
    mouse: &mut Mouse<T>,
    device: &Device,
    control: u16,
    to: Option<Remap>,
) -> Result<(), Error> {
    let mut state = state_of(device);
    state.jobs.retain(|(known, _)| *known != control);
    state.jobs.extend(to.map(|to| (control, to)));
    mouse.set_jobs(&state.jobs)?;
    states().insert(device.key.clone(), state);
    Ok(())
}

/// The battery of each device that has one, and answers or did.
pub(crate) fn batteries() -> Vec<Sample> {
    let Ok(list) = list() else {
        return Vec::new();
    };
    let mut samples: Vec<Sample> = Vec::new();
    let mut add = |key: String, name: &str, kind: DeviceType, read: Option<Answer<BatteryStatus>>| {
        let (status, connected) = match read {
            Some(Answer::Told(status)) => (Some(status), true),
            Some(Answer::Silent) => (None, false),
            None => return,
        };
        // The same mouse by its receiver, then by its cable: the one that answers tells.
        match samples.iter_mut().find(|known| known.key == key) {
            Some(known) if connected => (known.status, known.connected) = (status, true),
            Some(_) => {}
            None => samples.push(Sample {
                key,
                name: format!("SteelSeries {name}"),
                status,
                via: Via::SteelSeries { kind },
                connected,
                product_id: None,
            }),
        }
    };
    for endpoint in mice::find_endpoints(&list) {
        if endpoint.model.has_battery() {
            let who = called(endpoint.model.name, endpoint.product_id);
            let read = ask(&endpoint.path, &who, is_silence, || open_mouse(&endpoint)?.battery());
            add(mouse_key(&endpoint), endpoint.model.name, DeviceType::Mouse, read);
        }
    }
    for endpoint in headsets::find_endpoints(&list) {
        if endpoint.model.has_battery() {
            let who = called(endpoint.model.name, endpoint.product_id);
            let read = ask(&endpoint.path, &who, is_silence, || open_headset(&endpoint)?.battery());
            add(headset_key(&endpoint), endpoint.model.name, DeviceType::Headset, read);
        }
    }
    // Their USB ID is all that tells them: the names are the device base's.
    let mut keyboards = list;
    apex::without_idle_receivers(&mut keyboards);
    let named = DeviceDb::builtin().ok();
    for spec in named.iter().flat_map(|db| db.devices()) {
        let Some(board) =
            apex::Board::of(spec.product_id).filter(|board| spec.vendor_id == VENDOR && board.is_wireless())
        else {
            continue;
        };
        for endpoint in apex::find_endpoints(&keyboards, VENDOR, spec.product_id) {
            let name = spec.name.trim_start_matches("SteelSeries ");
            // One keyboard, by its receiver or its cable.
            let name = name.split(" (cable)").next().unwrap_or(name);
            let read = || {
                let told = ApexDevice::of(board, endpoint.open()?).battery()?;
                Ok::<_, apex::Error>(told.map(|(percent, charging)| BatteryStatus {
                    charging: if charging {
                        Charging::Charging
                    } else {
                        Charging::Discharging
                    },
                    ..Sample::percent(percent)
                }))
            };
            let is_silence = |error: &apex::Error| matches!(error, apex::Error::Timeout(_));
            let who = called(name, spec.product_id);
            let read = ask(&endpoint.path, &who, is_silence, read);
            add(instance(BUS, name), name, DeviceType::Keyboard, read);
        }
    }
    samples
}

fn list_at(place: &Place) -> Result<HidList, Error> {
    let wanted = listing::Wanted::at_path(&place.endpoint).unwrap_or(listing::Wanted::vendor(VENDOR));
    Ok(HidList::of([wanted])?)
}

fn mouse_at(place: &Place) -> Result<RivalEndpoint, Error> {
    mice::find_endpoints(&list_at(place)?)
        .into_iter()
        .find(|endpoint| endpoint.path == place.endpoint)
        .ok_or_else(|| "the mouse is no longer plugged in".into())
}

fn headset_at(place: &Place) -> Result<ArctisEndpoint, Error> {
    headsets::find_endpoints(&list_at(place)?)
        .into_iter()
        .find(|endpoint| endpoint.path == place.endpoint)
        .ok_or_else(|| "the headset is no longer plugged in".into())
}

fn awake<A>(device: &Device, result: Result<A, hidpp::Error>) -> Result<A, Error> {
    match result {
        Err(error) if is_silence(&error) => Err(asleep(device).into()),
        other => Ok(other?),
    }
}

/// Opens the mouse `device`, unless another one took its place.
fn open_same(device: &Device) -> Result<Mouse<HidTransport>, Error> {
    let endpoint = mouse_at(&device.place)?;
    if mouse_key(&endpoint) != device.key {
        return Err(another(device).into());
    }
    awake(device, open_mouse(&endpoint))
}

fn device(key: String, name: &str, kind: DeviceType, place: Place) -> Device {
    Device {
        key,
        maker: Maker::SteelSeries,
        name: name.to_owned(),
        kind: Some(kind),
        base: None,
        place,
        options: Vec::new(),
        controls: Vec::new(),
        thumb_wheel_notch: None,
        game_keys: GameKeys::default(),
        live: None,
        lights: None,
        light: None,
        events: Events::default(),
        remappable: Vec::new(),
        jobs: Vec::new(),
        takes_keys: true,
        can: Vec::new(),
        depths: Vec::new(),
        travel: 0,
        guessed: Vec::new(),
        read_only: false,
        refused: Vec::new(),
    }
}

/// The mouse, given what the user chose for it.
fn read_mouse<T: Transport>(
    mouse: &mut Mouse<T>,
    endpoint: &RivalEndpoint,
    wanted: &AllWanted,
) -> Result<Device, hidpp::Error> {
    let place = Place {
        endpoint: endpoint.path.clone(),
        device_index: RIVAL_INDEX,
    };
    let mut device = device(mouse_key(endpoint), endpoint.model.name, DeviceType::Mouse, place);
    device.options = mouse.factory_options();
    device.guessed = device.options.iter().map(|option| option.id.clone()).collect();
    device.lights = mouse.lights();
    device.remappable = mouse.remappable();
    if !device.remappable.is_empty() {
        device.can = possible();
    }
    if let Some(wanted) = wanted.get(&device.key) {
        give(mouse, &mut device, wanted);
    }
    let state = State {
        options: device.options.clone(),
        jobs: device
            .jobs
            .iter()
            .filter_map(|&(control, job)| Some((control, job?)))
            .collect(),
    };
    states().insert(device.key.clone(), state);
    Ok(device)
}

/// Gives the mouse all that the user chose: it does not say what it has already.
fn give<T: Transport>(mouse: &mut Mouse<T>, device: &mut Device, wanted: &Wanted) {
    for (id, error) in mouse.give_options(&mut device.options, &wanted.options) {
        device.refused.push(format!("{id}: {error}"));
    }
    let jobs: Jobs = wanted
        .remaps
        .iter()
        .filter(|(control, _)| device.remappable.contains(control))
        .copied()
        .collect();
    if !jobs.is_empty() {
        match mouse.set_jobs(&jobs) {
            Ok(()) => device.jobs = jobs.into_iter().map(|(control, job)| (control, Some(job))).collect(),
            Err(error) => device.refused.push(format!("buttons: {error}")),
        }
    }
    if let Some(light) = &wanted.light
        && let Err(error) = mouse.show_light(light)
    {
        device.refused.push(format!("light: {error}"));
    }
}

/// The headset, given what the user chose for it.
fn read_headset<T: Transport>(
    headset: &mut Arctis<T>,
    endpoint: &ArctisEndpoint,
    wanted: &AllWanted,
) -> Result<Device, hidpp::Error> {
    let place = Place {
        endpoint: endpoint.path.clone(),
        device_index: ARCTIS_INDEX,
    };
    let mut device = device(headset_key(endpoint), endpoint.model.name, DeviceType::Headset, place);
    let (options, untold) = headset.read_options()?;
    device.options = options;
    device.guessed = untold;
    let given = wanted.get(&device.key).map_or(&[][..], |wanted| &wanted.options);
    let shown = given.iter().find(|(id, _)| id == STATION_SCREEN);
    let shown = shown.and_then(|(_, value)| value.number());
    let mut bands = Vec::new();
    for (id, value) in given {
        let Some(option) = device.options.iter_mut().find(|option| option.id == *id) else {
            continue;
        };
        if option.value == *value && !device.guessed.contains(id) {
            continue;
        }
        if id.starts_with(headsets::EQUALIZER) {
            bands.push((id.clone(), *value));
            continue;
        }
        match headset.set_option(id, *value) {
            Ok(now) => *option = now,
            Err(error) => device.refused.push(format!("{id}: {error}")),
        }
    }
    // One curve, sent once.
    if !bands.is_empty() {
        match headset.set_bands(&bands) {
            Ok(changed) => {
                for now in changed {
                    if let Some(option) = device.options.iter_mut().find(|option| option.id == now.id) {
                        *option = now;
                    }
                }
            }
            Err(error) => device.refused.push(format!("equalizer: {error}")),
        }
    }
    if endpoint.screen.is_some() {
        let shown = shown.filter(|shown| STATION_PAGES.contains(shown));
        device.options.push(station_screen(shown.unwrap_or(0)));
    }
    let state = State {
        options: device.options.clone(),
        jobs: Jobs::default(),
    };
    states().insert(device.key.clone(), state);
    Ok(device)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rigsapp_hid::color::Rgb;
    use rigsapp_hid::fake::{SimulatedArctis, SimulatedRival};
    use rigsapp_hid::steelseries_headsets::models as headset_models;
    use rigsapp_hid::steelseries_mice::models as mouse_models;

    use super::*;

    fn rival(product_id: u16, instance: &str) -> (Mouse<SimulatedRival>, RivalEndpoint) {
        let (model, link) = mouse_models::model(product_id).unwrap();
        let endpoint = RivalEndpoint {
            model,
            link,
            path: "path".to_owned(),
            product_id,
            instance: instance.to_owned(),
        };
        let mouse = Mouse::with_pause(SimulatedRival::new(product_id), model, link, Duration::ZERO).unwrap();
        (mouse, endpoint)
    }

    fn arctis(simulated: SimulatedArctis, product_id: u16) -> (Arctis<SimulatedArctis>, ArctisEndpoint) {
        let model = headset_models::model(product_id).unwrap();
        let endpoint = ArctisEndpoint {
            model,
            // Its own for each test: what a headset was told is kept by path.
            path: format!("{:?}", std::thread::current().id()),
            product_id,
            instance: "instance".to_owned(),
            screen: headsets::has_screen(product_id).then(|| "screen".to_owned()),
        };
        (Arctis::with_pause(simulated, model, Duration::ZERO), endpoint)
    }

    fn value(options: &[DeviceOption], id: &str) -> i32 {
        let option = options.iter().find(|option| option.id == id).unwrap();
        option.value.number().unwrap()
    }

    #[test]
    fn nothing_is_sent_to_a_mouse_the_user_left_alone() {
        let (mut mouse, endpoint) = rival(0x1850, "alone");
        let device = read_mouse(&mut mouse, &endpoint, &AllWanted::new()).unwrap();
        assert!(mouse.transport().told.is_empty());
        assert_eq!(device.guessed.len(), device.options.len());
        assert_eq!((device.remappable.len(), device.jobs.len()), (9, 0));
    }

    #[test]
    fn a_mouse_that_comes_back_gets_everything_again() {
        let (mut mouse, endpoint) = rival(0x1850, "back");
        let key = mouse_key(&endpoint);
        let wanted = Wanted {
            options: vec![("dpi-step-1".to_owned(), 1200.into()), ("gone".to_owned(), 1.into())],
            remaps: vec![(BUTTONS + 4, Remap::Media(0xCD)), (0x7FFF, Remap::Nothing)],
            light: Some(Light::Colours {
                everywhere: Rgb::new(1, 2, 3),
                keys: Vec::new(),
            }),
            ..Wanted::default()
        };
        let device = read_mouse(&mut mouse, &endpoint, &AllWanted::from([(key, wanted)])).unwrap();
        assert_eq!(value(&device.options, "dpi-step-1"), 1200);
        assert_eq!(device.jobs, [(BUTTONS + 4, Some(Remap::Media(0xCD)))]);
        let commands: Vec<u8> = mouse.transport().told.iter().map(|packet| packet[0]).collect();
        assert_eq!(commands[..2], [0x2D, 0x2A]);
        assert!(commands[2..].contains(&0x21));
    }

    #[test]
    fn changes_made_in_a_row_do_not_undo_each_other() {
        let (mut mouse, endpoint) = rival(0x1850, "row");
        // As the service does when both changes wait: the device it knows is the one first read.
        let device = read_mouse(&mut mouse, &endpoint, &AllWanted::new()).unwrap();
        change_option(&mut mouse, &device, "dpi-step-1", 1000.into()).unwrap();
        let (_, all) = change_option(&mut mouse, &device, "dpi-step-2", 2000.into()).unwrap();
        assert_eq!((value(&all, "dpi-step-1"), value(&all, "dpi-step-2")), (1000, 2000));
        change_job(&mut mouse, &device, BUTTONS + 4, Some(Remap::Nothing)).unwrap();
        change_job(&mut mouse, &device, BUTTONS + 5, Some(Remap::Nothing)).unwrap();
        assert_eq!(state_of(&device).jobs.len(), 2);
        change_job(&mut mouse, &device, BUTTONS + 4, None).unwrap();
        assert_eq!(state_of(&device).jobs, [(BUTTONS + 5, Remap::Nothing)]);
        // Refused: what is known of the mouse stays.
        assert!(change_option(&mut mouse, &device, "dpi-step-1", 7.into()).is_err());
        assert!(change_job(&mut mouse, &device, BUTTONS + 1, Some(Remap::Nothing)).is_err());
        assert_eq!(state_of(&device).jobs.len(), 1);
    }

    #[test]
    fn a_wireless_mouse_is_the_same_by_its_cable() {
        let (_, receiver) = rival(0x1838, "one");
        let (_, cable) = rival(0x183A, "two");
        assert_eq!(mouse_key(&receiver), mouse_key(&cable));
        assert_ne!(mouse_key(&receiver), mouse_key(&rival(0x1852, "one").1));
        assert_ne!(mouse_key(&rival(0x1836, "one").1), mouse_key(&rival(0x1836, "two").1));
    }

    #[test]
    fn a_headset_gets_back_only_what_differs_or_is_not_told() {
        let (mut headset, endpoint) = arctis(SimulatedArctis::nova_7_gen_2(), 0x227E);
        let wanted = |options: &[(&str, i32)]| {
            let options = options.iter().map(|(id, value)| ((*id).to_owned(), (*value).into()));
            Wanted {
                options: options.collect(),
                ..Wanted::default()
            }
        };
        let key = headset_key(&endpoint);
        let all = AllWanted::from([(key, wanted(&[("sidetone", 2), ("auto-off", 60)]))]);
        let device = read_headset(&mut headset, &endpoint, &all).unwrap();
        assert!(device.guessed.iter().all(|id| id.starts_with(headsets::EQUALIZER)));
        assert_eq!(headset.transport().told, [[0xA3, 60]]);

        let (mut old, endpoint) = arctis(SimulatedArctis::nova_7(), 0x2202);
        // 30 minutes is what a new one does: it may have been left otherwise.
        let all = AllWanted::from([(headset_key(&endpoint), wanted(&[("auto-off", 30)]))]);
        let device = read_headset(&mut old, &endpoint, &all).unwrap();
        assert_eq!(device.guessed.len(), device.options.len());
        assert_eq!(old.transport().told, [[0xA3, 30]]);
    }

    #[test]
    fn a_headset_gets_its_curve_back_in_one_go() {
        let (mut old, endpoint) = arctis(SimulatedArctis::nova_7(), 0x2202);
        let options = [("equalizer-0", 3), ("equalizer-4", -2)].map(|(id, gain)| (id.to_owned(), gain.into()));
        let wanted = Wanted {
            options: options.to_vec(),
            ..Wanted::default()
        };
        let all = AllWanted::from([(headset_key(&endpoint), wanted)]);
        let device = read_headset(&mut old, &endpoint, &all).unwrap();
        assert_eq!(old.transport().told, [[0x33, 26, 20, 20, 20, 16, 20, 20, 20, 20, 20]]);
        // Opened again for each change, it keeps the other bands.
        for (id, gain) in [("equalizer-1", 1), ("equalizer-2", 2)] {
            let (mut again, _) = arctis(SimulatedArctis::nova_7(), 0x2202);
            change_headset(&mut again, &device, id, gain.into()).unwrap();
            old = again;
        }
        assert_eq!(old.transport().told, [[0x33, 26, 22, 24, 20, 16, 20, 20, 20, 20, 20]]);
    }
}
