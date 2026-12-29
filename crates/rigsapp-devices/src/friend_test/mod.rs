//! One test for whoever has a device nobody tried with Rigsapp: `rigsapp-cli friend-test` runs it
//! with what this module reads and tries, and makes one text to send back.
//!
//! Reading ([`read_all`]) changes nothing, and one part that fails does not stop the others.
//! What does change something for a moment ([`trial`], [`read_cooler`]) is only done when the user
//! says yes, on devices that forget it by themselves. Nothing here can write a device's memory
//! or its firmware, nor uses the helper that drives the motherboard's fans.

mod deck;
pub(crate) mod privacy;
mod talk;
mod trial;

use std::fmt::{Display, Write as _};

use rigsapp_core::conflicts::{VENDOR_APPS, match_vendor_apps};
use rigsapp_core::device_db::{DeviceDb, DeviceSpec};
use rigsapp_core::process_list::running_processes;
use rigsapp_hid::Transport;
use rigsapp_hid::coolers::{self, Cooler};
use rigsapp_hid::decks;
use rigsapp_hid::fnatic_streak::keys::{FN_LAYER, usage_of_key};
use rigsapp_hid::fnatic_streak::{PROFILES, StreakDevice};
use rigsapp_hid::listing::HidList;
use rigsapp_hid::logitech_hidpp20::options::{DeviceOption, OptionKind, OptionValue};
use rigsapp_hid::logitech_hidpp20::{self as hidpp, Found as Answer, FoundState, Survey};

use privacy::Hidden;
use talk::pick;
pub use talk::{Talk, run};

use crate::battery::{self, BatteryReading, Via};
use crate::logitech::{self, AllWanted, Device};
use crate::mouse::MouseState;
use crate::open::{self, Opened, optional};
use crate::{Error, headset, rongyuan, webcam};

/// Makers' programs whose processes nobody has seen: any process with one of these words in its
/// name is told, and no other.
const MAKERS: &[&str] = &[
    "8bitdo",
    "akko",
    "alienware",
    "aorus",
    "armoury",
    "asus",
    "atk",
    "attack",
    "audeze",
    "aula",
    "ajazz",
    "corsair",
    "dareu",
    "ducky",
    "endgame",
    "epomaker",
    "epos",
    "flydigi",
    "fnatic",
    "gamesir",
    "gearlink",
    "gigabyte",
    "glorious",
    "hyperx",
    "icue",
    "inzone",
    "keychron",
    "lamzu",
    "l-connect",
    "lghub",
    "logi",
    "loupedeck",
    "masterplus",
    "mchose",
    "mirabox",
    "monsgeek",
    "msi center",
    "mystic",
    "ngenuity",
    "nzxt",
    "oemdrv",
    "opendeck",
    "openrgb",
    "pulsar",
    "rapoo",
    "razer",
    "redragon",
    "roccat",
    "signalrgb",
    "steelseries",
    "streamdeck",
    "streamdock",
    "swarm",
    "ulanzi",
    "vaxee",
    "vgn",
    "wooting",
    "wootility",
];

/// What [`read_all`] found.
struct Found {
    /// To send; [`Hidden::clean`] has gone over it.
    text: String,
    devices: Vec<Device>,
    /// The names of what was recognised besides `devices`, `decks` and `coolers`.
    others: Vec<String>,
    /// A Logitech receiver or dongle is plugged in, but its device does not answer.
    asleep: bool,
    /// The mice of the base: what each button does, by the name this program thinks it has.
    mice: Vec<(String, Vec<String>)>,
    /// The keyboards of the device base, whose keys can be lit for a moment.
    keyboards: Vec<DeviceSpec>,
    decks: Vec<decks::Found>,
    /// The cooling hubs that cannot be read without driving them, or having them look for their fans.
    coolers: Vec<coolers::discovery::Found>,
    /// To go over whatever is added to the text.
    hidden: Hidden,
}

/// Reads all that can be read without changing anything. A minute at most, with many devices.
fn read_all() -> Result<Found, Error> {
    let db = DeviceDb::builtin()?;
    let list = HidList::all()?;
    let hidden = Hidden::of(&list);
    let mut text = format!(
        "RigsApp {}, test for a device nobody tried\n",
        env!("CARGO_PKG_VERSION")
    );

    title(&mut text, "Plugged in, as Windows knows it");
    text.push_str(&collections(&list));
    title(&mut text, "Makers' programs running");
    text.push_str(&programs());

    title(&mut text, "Devices read");
    let scan = logitech::scan(&AllWanted::new()).unwrap_or_else(|error| {
        failed(&mut text, "the scan", &error);
        logitech::Scan::default()
    });
    for device in &scan.devices {
        text.push_str(&describe(device));
    }
    for why in &scan.unread {
        let _ = writeln!(text, "NOT READ: {why}");
    }

    title(&mut text, "Devices of the base");
    let (mut keyboards, mut others, mut mice) = (Vec::new(), Vec::new(), Vec::new());
    match open::list(&db).and_then(|list| Ok((open::reachable_devices(&list, &db)?, list))) {
        Ok((reachable, list)) => {
            for (spec, endpoint) in reachable {
                let _ = writeln!(text, "\n{} ({}, {})", spec.name, spec.id, spec.usb_id());
                others.push(spec.name.clone());
                // Read below, whatever its model.
                if matches!(endpoint, open::Endpoint::Rongyuan(_)) {
                    continue;
                }
                match open::open(&list, spec.clone(), endpoint) {
                    Ok(opened) => {
                        match known(opened, &mut text) {
                            Ok(buttons) if buttons.is_empty() => {}
                            Ok(buttons) => mice.push((spec.name.clone(), buttons)),
                            Err(error) => failed(&mut text, &spec.name, &error),
                        }
                        if !spec.keys.is_empty() {
                            keyboards.push(spec);
                        }
                    }
                    Err(error) => failed(&mut text, &spec.name, &error),
                }
            }
        }
        Err(error) => failed(&mut text, "the devices of the base", &error),
    }
    match rongyuan::report::read_all(&db) {
        Ok(report) => text.push_str(without_macros(&report)),
        Err(error) => failed(&mut text, "RongYuan mice", &error),
    }

    title(&mut text, "Batteries and receivers");
    let asleep = batteries(&mut text, &mut others);

    title(&mut text, "Webcams");
    match webcam::list() {
        Ok(cameras) => cameras.iter().for_each(|camera| {
            let _ = writeln!(text, "{}", camera.name);
            others.push(camera.name.clone());
        }),
        Err(error) => failed(&mut text, "webcams", &error),
    }

    title(&mut text, "Key decks (not opened)");
    let decks = decks::find().unwrap_or_else(|error| {
        failed(&mut text, "key decks", &error);
        Vec::new()
    });
    for deck in &decks {
        let _ = writeln!(text, "{} ({}): {}", deck.model.name, deck.model.id, deck.describe());
    }

    title(&mut text, "Cooling, by USB");
    let mut asking = Vec::new();
    match coolers::discovery::find() {
        Ok(found) => {
            for cooler in found {
                let _ = writeln!(
                    text,
                    "{} ({:04X}:{:04X})",
                    cooler.model.name, cooler.model.vendor_id, cooler.model.product_id
                );
                if only_listens(cooler.model) {
                    text.push_str(&read_cooler(&cooler));
                    others.push(cooler.model.name.to_owned());
                } else {
                    asking.push(cooler);
                }
            }
        }
        Err(error) => failed(&mut text, "coolers", &error),
    }

    Ok(Found {
        text: hidden.clean(&text),
        devices: scan.devices,
        others,
        asleep,
        mice,
        keyboards,
        decks,
        coolers: asking,
        hidden,
    })
}

// Writing to a `String` cannot fail: the results of `writeln!` are ignored here.

fn title(text: &mut String, name: &str) {
    let _ = writeln!(text, "\n== {name} ==");
}

fn failed(text: &mut String, what: &str, error: &dyn Display) {
    let _ = writeln!(text, "FAILED, {what}: {error}");
}

fn collections(list: &HidList) -> String {
    let mut lines: Vec<String> = list
        .collections()
        .map(|collection| {
            // By Bluetooth, the name may be the one its owner gave it ("Léa's controller").
            let product = match collection.interface_number {
                ..0 => "not by USB",
                _ => collection.product.as_deref().unwrap_or("-"),
            };
            format!(
                "{:04X}:{:04X} interface {} usage {:04X}:{:04X} {product}",
                collection.vendor_id,
                collection.product_id,
                collection.interface_number,
                collection.usage_page,
                collection.usage,
            )
        })
        .collect();
    lines.sort();
    lines.iter().map(|line| format!("{line}\n")).collect()
}

fn programs() -> String {
    match running_processes() {
        Ok(processes) => {
            let names: Vec<String> = processes.into_iter().map(|process| process.name).collect();
            maker_programs(&names)
        }
        Err(error) => format!("FAILED: {error}\n"),
    }
}

fn maker_programs(processes: &[String]) -> String {
    let mut text = String::new();
    let mut vendors: Vec<u16> = VENDOR_APPS.iter().map(|app| app.vendor_id).collect();
    vendors.sort_unstable();
    vendors.dedup();
    for running in vendors.iter().flat_map(|&id| match_vendor_apps(id, processes)) {
        let _ = writeln!(text, "{}: {}", running.app.name, running.processes.join(", "));
    }
    let mut others: Vec<&String> = processes
        .iter()
        .filter(|name| {
            let name = name.to_lowercase();
            MAKERS.iter().any(|maker| name.contains(maker))
        })
        .collect();
    others.sort();
    others.dedup();
    for name in others {
        let _ = writeln!(text, "process {name}");
    }
    if text.is_empty() {
        text.push_str("none\n");
    }
    text
}

/// A device as it was read, whatever its maker.
fn describe(device: &Device) -> String {
    let kind = device.kind.map_or_else(|| "?".to_owned(), |kind| kind.to_string());
    let mut text = format!("\n{} {} ({kind})\n", device.maker.name(), device.name);
    for option in &device.options {
        let guessed = if device.guessed.contains(&option.id) {
            ", NOT TOLD by the device"
        } else {
            ""
        };
        let _ = writeln!(text, "  {}: {}{guessed}", option.id, value_and_range(option));
    }
    for control in &device.controls {
        let _ = writeln!(
            text,
            "  control 0x{:04X}: task 0x{:04X}, does 0x{:04X}{}",
            control.id,
            control.task,
            control.mapped_to,
            if control.gestures { ", gestures" } else { "" }
        );
    }
    if !device.remappable.is_empty() {
        let numbers: Vec<String> = device.remappable.iter().map(|id| format!("{id:04X}")).collect();
        let _ = writeln!(text, "  can be given another job: {}", numbers.join(" "));
    }
    for (control, job) in &device.jobs {
        let _ = match job {
            Some(job) => writeln!(text, "  control 0x{control:04X} does {job:?}"),
            None => writeln!(text, "  control 0x{control:04X} does something unknown"),
        };
    }
    if !device.game_keys.is_none() {
        let _ = writeln!(text, "  game keys: {:?}", device.game_keys);
    }
    if let Some(lights) = &device.lights {
        let _ = writeln!(text, "  lights: {:?}, {} keys", lights.kinds(), lights.keys.len());
        if !lights.keys.is_empty() {
            let _ = writeln!(
                text,
                "  light numbers: {:02X?}, country {:?}",
                lights.keys, lights.country
            );
        }
    }
    if let Some(light) = &device.light {
        let _ = writeln!(text, "  shows {light:?}");
    }
    if !device.depths.is_empty() {
        let depths: Vec<String> = device
            .depths
            .iter()
            .map(|depth| format!("{:02X}={}/{}", depth.key, depth.press, depth.rapid))
            .collect();
        let _ = writeln!(
            text,
            "  depths, tenths of a mm out of {} (key=press/rapid): {}",
            device.travel,
            depths.join(" ")
        );
    }
    text
}

/// "800 (50 to 26000 by 50)".
fn value_and_range(option: &DeviceOption) -> String {
    let accepts = match &option.kind {
        OptionKind::Switch => "0 or 1".to_owned(),
        OptionKind::Choice(values) => {
            let values: Vec<String> = values.iter().map(ToString::to_string).collect();
            values.join(", ")
        }
        OptionKind::Range { min, max, step } => format!("{min} to {max} by {step}"),
        OptionKind::Light(_) => "a colour".to_owned(),
    };
    format!("{} ({accepts})", value(option.value))
}

fn value(value: OptionValue) -> String {
    match value {
        OptionValue::Number(value) => value.to_string(),
        OptionValue::Light(effect) => effect.to_string(),
    }
}

/// The settings of `now` that are no longer as they were in `before`.
fn differences(before: &Device, now: &Device) -> Vec<String> {
    before
        .options
        .iter()
        .filter_map(|option| {
            let new = now.options.iter().find(|new| new.id == option.id);
            match new {
                Some(new) if new.value == option.value => None,
                Some(new) => Some(format!(
                    "{}: {} -> {}",
                    option.id,
                    value(option.value),
                    value(new.value)
                )),
                None => Some(format!("{}: no longer told", option.id)),
            }
        })
        .collect()
}

/// A device that has a file in the base: what it says of itself, and its profiles. Returns what
/// the buttons of a mouse do in the profile in use, for its owner to check.
fn known(opened: Opened, text: &mut String) -> Result<Vec<String>, Error> {
    let mut buttons = Vec::new();
    match opened {
        Opened::Hidpp(mut device) => {
            for entity in optional(device.hidpp.firmware_entities())?.unwrap_or_default() {
                let _ = writeln!(text, "  firmware {entity}");
            }
            let state = MouseState::read(&mut device.hidpp, &device.spec)?;
            text.push_str(&mouse(&state, &device.spec));
            buttons = buttons_in_use(&state, &device.spec);
        }
        Opened::Apex(mut keyboard) => {
            line(text, "firmware", keyboard.apex.firmware());
            line(text, "battery (percent, charging)", keyboard.apex.battery());
            line(text, "layout", keyboard.apex.layout());
            line(text, "region", keyboard.apex.region());
        }
        Opened::CorsairLive(mut keyboard) => {
            line(text, "firmware", keyboard.live.firmware());
            line(text, "layout", keyboard.live.layout());
        }
        Opened::CorsairNxp(mut keyboard) => {
            let state = crate::keyboard::KeyboardState::read(&mut keyboard.nxp)?;
            let _ = writeln!(text, "  firmware {}", state.firmware);
        }
        Opened::Streak(mut keyboard) => streak(&mut keyboard.streak, text),
        // Read by its own report.
        Opened::Rongyuan(_) => {}
    }
    Ok(buttons)
}

fn buttons_in_use(state: &MouseState, spec: &DeviceSpec) -> Vec<String> {
    let active = state.onboard.active.unwrap_or(1).saturating_sub(1);
    let Some(profile) = state
        .profiles
        .get(usize::from(active))
        .filter(|profile| profile.crc_ok())
    else {
        return Vec::new();
    };
    spec.buttons
        .iter()
        .filter_map(|button| {
            let does = profile.binding(button.index.into())?;
            Some(pick(
                format!("{}: {does}", button.name),
                format!("{} : {does}", button.name_in("fr")),
            ))
        })
        .collect()
}

fn line<T: std::fmt::Debug, E: Display>(text: &mut String, name: &str, answer: Result<T, E>) {
    let _ = match answer {
        Ok(answer) => writeln!(text, "  {name}: {answer:?}"),
        Err(error) => writeln!(text, "  {name}: error: {error}"),
    };
}

fn mouse(state: &MouseState, spec: &DeviceSpec) -> String {
    let mut text = format!(
        "  {}, profile {:?}, DPI {:?}, slot {:?}\n  accepts DPI {}, rates {:?}\n",
        if state.onboard_mode {
            "on its own"
        } else {
            "driven by a program"
        },
        state.onboard.active,
        state.dpi,
        state.dpi_slot.map(|slot| slot + 1),
        state.limits.dpi,
        state.limits.report_intervals,
    );
    let _ = writeln!(text, "  memory: {:?}", state.onboard.description);
    for (number, profile) in (1u8..).zip(&state.profiles) {
        if !profile.crc_ok() {
            let _ = writeln!(text, "  profile {number}: empty or damaged");
            continue;
        }
        let _ = writeln!(
            text,
            "  profile {number}: DPI {:?}, every {} ms",
            profile.dpi_slots().into_iter().flatten().collect::<Vec<_>>(),
            profile.report_interval_ms()
        );
        // By the device file: the owner says whether each name is the right button.
        let buttons: Vec<String> = (0..profile.binding_slots())
            .filter_map(|slot| {
                let button = spec.buttons.iter().find(|button| usize::from(button.index) == slot);
                let name = button.map_or("?", |button| button.id.as_str());
                Some(format!("{slot} {name} = {}", profile.binding(slot)?))
            })
            .collect();
        let _ = writeln!(text, "    {}", buttons.join(", "));
    }
    text
}

/// The four profiles, raw, without what a macro types.
fn streak<T: Transport>(keyboard: &mut StreakDevice<T>, text: &mut String) {
    line(text, "firmware", keyboard.firmware());
    line(text, "layout", keyboard.shape());
    line(text, "profile in use", keyboard.active_profile());
    let keys: Vec<u8> = (0..FN_LAYER).filter(|&key| usage_of_key(key).is_some()).collect();
    for profile in 1..=PROFILES {
        match keyboard.read_profile(profile, &keys) {
            Ok(image) => {
                let _ = writeln!(text, "  profile {profile}: lighting {:02X?}", image.lighting);
                let _ = writeln!(text, "    competition {:02X?}", image.competition);
                for (key, action) in &image.keys {
                    let start = &action[..action.len().min(2)];
                    let _ = writeln!(text, "    key {key:02X}: {start:02X?}, {} bytes", action.len());
                }
            }
            Err(error) => failed(text, &format!("profile {profile}"), &error),
        }
    }
}

/// A backup ends with the macros: they may hold a password.
fn without_macros(report: &str) -> &str {
    report.split("\n[[macro]]").next().unwrap_or_default()
}

/// Adds the headsets it finds to `names`. Returns whether a Logitech device is asleep.
fn batteries(text: &mut String, names: &mut Vec<String>) -> bool {
    let mut asleep = false;
    for sample in battery::snapshot(true) {
        // By Bluetooth, the name may be the one its owner gave it.
        let name = match sample.via {
            Via::Bluetooth => "by Bluetooth",
            _ => &sample.name,
        };
        let status = sample.status.map_or_else(
            || "not told".to_owned(),
            |status| format!("{status}, raw {:02X?}", status.raw),
        );
        let connected = if sample.connected { "" } else { ", asleep or off" };
        let _ = writeln!(text, "{name}: {status}{connected}");
    }
    match battery::scan(true) {
        Ok(scanned) => {
            for endpoint in scanned {
                let _ = writeln!(text, "Logitech {}", endpoint.product_label());
                asleep |= surveyed(&endpoint.survey, text);
            }
        }
        Err(error) => failed(text, "Logitech batteries", &error),
    }
    match battery::scan_hyperx() {
        Ok((dongles, _)) => {
            for dongle in dongles {
                let _ = writeln!(text, "HyperX dongle of a {}, by {}", dongle.name, dongle.usage);
                line(text, "headset", dongle.reading);
                names.push(dongle.name);
                for reply in &dongle.replies {
                    // Enough for its fields; the rest is padding.
                    let _ = writeln!(text, "  reply {:02X?}", &reply[..reply.len().min(8)]);
                }
            }
        }
        Err(error) => failed(text, "HyperX dongles", &error),
    }
    match headset::read() {
        Ok(Some(headset)) => {
            let _ = writeln!(text, "{}: {:?}", headset.name, headset.settings);
            names.push(headset.name);
        }
        Ok(None) => {}
        Err(error) => failed(text, "the headset", &error),
    }
    asleep
}

/// Returns whether a device that should be there does not answer.
fn surveyed(survey: &Result<Survey, hidpp::Error>, text: &mut String) -> bool {
    match survey {
        Ok(Survey::Direct(found)) => {
            answer(found, text);
            false
        }
        Ok(Survey::Receiver(slots)) => {
            slots.iter().for_each(|found| answer(found, text));
            // Some receivers say that a place is empty when its device is asleep.
            if slots.is_empty() {
                text.push_str("  RECEIVER, NO DEVICE ANSWERS: asleep, switched off, by its cable, or none is paired\n");
            }
            slots.is_empty() || slots.iter().any(|found| matches!(found.state, FoundState::NoAnswer))
        }
        Err(error) => {
            failed(text, "this one", error);
            // The dongle of a headset that is switched off.
            matches!(error, hidpp::Error::Timeout { .. })
        }
    }
}

fn answer(found: &Answer, text: &mut String) {
    let _ = match &found.state {
        FoundState::Hidpp10 => writeln!(text, "  place {}: older device, not read", found.device_index),
        FoundState::NoAnswer => writeln!(
            text,
            "  place {}: PAIRED, NO ANSWER: asleep, switched off or by its cable",
            found.device_index
        ),
        FoundState::Failed(error) => writeln!(text, "  place {}: error: {error}", found.device_index),
        FoundState::Answered {
            protocol,
            name,
            kind,
            battery,
            features,
            ..
        } => {
            let battery = match battery {
                Ok(BatteryReading::Status(status)) => format!("{status}, raw {:02X?}", status.raw),
                other => format!("{other:?}"),
            };
            let features: Vec<String> = features
                .iter()
                .flatten()
                .flatten()
                .map(|feature| format!("{:04X}v{}", feature.id, feature.version))
                .collect();
            writeln!(
                text,
                "  place {}: HID++ {protocol}, {name:?}, {kind:?}, battery {battery}\n    features {}",
                found.device_index,
                features.join(" ")
            )
        }
    };
}

/// Whether reading it only asks: the others must be driven for a moment (Corsair's hubs), or
/// told to look for their fans or to send their measures (NZXT).
fn only_listens(model: &coolers::Model) -> bool {
    use coolers::Family;
    matches!(model.family, Family::Hydro | Family::CommanderPro | Family::LianLi(_))
}

/// What a cooler measures. For those of [`Found::coolers`], only once the user agreed.
fn read_cooler(found: &coolers::discovery::Found) -> String {
    match found.open() {
        Ok(mut cooler) => measures(&mut cooler),
        Err(error) => format!("  not opened: {error}\n"),
    }
}

fn measures<T: Transport>(cooler: &mut Cooler<T>) -> String {
    let reading = match cooler.read() {
        Ok(reading) => reading,
        Err(error) => return format!("  not read: {error}\n"),
    };
    let mut text = format!("  liquid {:?} C, probes {:?}\n", reading.liquid_c, reading.probes);
    for channel in &reading.channels {
        let _ = writeln!(
            text,
            "  {} {} {}: {:?} rpm, {:?} %",
            if channel.pump { "pump" } else { "fan" },
            channel.id,
            channel.name.unwrap_or_default(),
            channel.rpm,
            channel.speed
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::fake::SimulatedMouse;
    use rigsapp_hid::logitech_hidpp20::Hidpp20Device;

    use super::*;

    #[test]
    fn a_mouse_is_read_whole_without_its_serial() {
        let db = DeviceDb::builtin().unwrap();
        let spec = db.devices().iter().find(|spec| spec.id == "g502").unwrap();
        let mut hidpp = Hidpp20Device::new(SimulatedMouse::g502(), 0xFF);
        let state = MouseState::read(&mut hidpp, spec).unwrap();
        let text = mouse(&state, spec);
        assert!(text.contains("profile 2: DPI"), "{text}");
        assert!(
            !text
                .to_lowercase()
                .contains(&state.unit_id.clone().unwrap().to_lowercase())
        );
        let buttons = buttons_in_use(&state, spec);
        assert_eq!(buttons.len(), spec.buttons.len());
        assert!(buttons[0].starts_with("Bouton gauche : "), "{buttons:?}");
    }

    #[test]
    fn a_receiver_whose_device_sleeps_is_told() {
        let place = |state| Answer::new(1, state);
        let said = |survey| {
            let mut text = String::new();
            (surveyed(&survey, &mut text), text)
        };
        let (asleep, text) = said(Ok(Survey::Receiver(vec![])));
        assert!(asleep && text.contains("NO DEVICE ANSWERS"), "{text}");
        let (asleep, text) = said(Ok(Survey::Receiver(vec![place(FoundState::NoAnswer)])));
        assert!(asleep && text.contains("place 1: PAIRED, NO ANSWER"), "{text}");
        assert!(!said(Ok(Survey::Receiver(vec![place(FoundState::Hidpp10)]))).0);
        assert!(!said(Ok(Survey::Direct(place(FoundState::Hidpp10)))).0);
    }

    #[test]
    fn only_the_makers_programs_are_told() {
        let running = ["explorer.exe", "lghub_agent.exe", "GameSir Connect.exe", "bank.exe"].map(str::to_owned);
        let text = maker_programs(&running);
        assert!(text.contains("process GameSir Connect.exe") && text.contains("lghub_agent.exe"));
        assert!(!text.contains("explorer") && !text.contains("bank"));
        assert_eq!(maker_programs(&[]), "none\n");
    }

    #[test]
    fn what_a_macro_types_is_not_sent() {
        assert_eq!(without_macros("a = 1\n\n[[macro]]\nsecret"), "a = 1\n");
    }

    #[test]
    fn a_hub_that_must_be_driven_is_not_read_without_asking() {
        use rigsapp_hid::coolers::Family;
        let asked: Vec<_> = coolers::MODELS.iter().filter(|model| !only_listens(model)).collect();
        assert!(
            asked
                .iter()
                .all(|model| { !matches!(model.family, Family::Hydro | Family::CommanderPro | Family::LianLi(_)) })
        );
        assert!(!asked.is_empty());
    }
}
