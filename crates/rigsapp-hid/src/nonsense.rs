//! Devices that answer nonsense: whatever a device says, Rigsapp gives an error and never panics,
//! since the service would stop, and the voice of its user with it. Every maker's keyboards, mice,
//! headsets and controllers are opened, read and set through a transport that repeats what it was
//! asked, more or less, then invents the rest.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Mutex;
use std::time::Duration;

use crate::listing::{Collection, HidList};
use crate::logitech_hidpp20::options::{DeviceOption, OptionKind, OptionValue};
use crate::razer::Remap;
use crate::steelseries_mice::models::Link;
use crate::transport::{Transport, TransportError};
use crate::{
    coolers, corsair_bragi, corsair_nxp, decks, fnatic_streak, hyperx, hyperx_haste, hyperx_headsets, kept_keyboards,
    logitech_centurion, logitech_hidpp20, razer, rongyuan_mouse, small_makers, steelseries_apex, steelseries_headsets,
    steelseries_mice,
};

thread_local! {
    /// The seed of the devices this thread opens; `None`: real ones.
    static SEED: Cell<Option<u64>> = const { Cell::new(None) };
}

/// What `HidTransport` opens in these tests.
pub(crate) fn opened() -> Option<Box<dyn Transport + Send>> {
    Some(Box::new(Nonsense::new(SEED.get()?)))
}

/// Xorshift: the same answers for the same seed.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, end: usize) -> usize {
        (self.next() >> 8) as usize % end.max(1)
    }
}

struct Nonsense {
    dice: Dice,
    asked: Vec<u8>,
    /// Still to come to the last request.
    answers: usize,
    /// Requests before it is unplugged: nothing goes on forever.
    patience: usize,
}

impl Nonsense {
    fn new(seed: u64) -> Self {
        Self {
            dice: Dice(seed),
            asked: vec![0; 64],
            answers: 0,
            patience: 4000,
        }
    }

    fn hears(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.patience = self.patience.saturating_sub(1);
        if self.patience == 0 {
            return Err(TransportError::Disconnected("unplugged".to_owned()));
        }
        self.asked = report.to_vec();
        self.answers = 1 + self.dice.below(3);
        Ok(())
    }

    fn says(&mut self) -> Vec<u8> {
        let mut answer = self.asked.clone();
        let kept = [0, 1, 2, 3, 4, 5, 6, 8, 10, 16, answer.len()][self.dice.below(11)];
        let filler = self.dice.below(6);
        for byte in answer.iter_mut().skip(kept) {
            *byte = match filler {
                0 => 0,
                1 => 0xFF,
                2 => *byte,
                3 => self.dice.below(8) as u8,
                _ => self.dice.next() as u8,
            };
        }
        // Half of the time as a Razer signs its answers: done, and the checksum.
        if answer.len() == 91 && self.dice.below(2) == 0 {
            answer[1] = 2;
            answer[89] = answer[3..89].iter().fold(0, |sum, byte| sum ^ byte);
        }
        // Without its report ID, as when it is 0.
        if answer.first() == Some(&0) && self.dice.below(4) != 0 {
            answer.remove(0);
        }
        match self.dice.below(12) {
            0 => answer.truncate(self.dice.below(8)),
            1 => answer.truncate(self.dice.below(64)),
            2 => answer.resize(64, 0),
            _ => {}
        }
        answer
    }
}

impl Transport for Nonsense {
    fn can_write(&self, _: u8) -> bool {
        true
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.hears(report)
    }

    fn write_by_control(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.hears(report)
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.hears(report)
    }

    fn read(&mut self, _: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        if self.answers == 0 {
            return Ok(None);
        }
        self.answers -= 1;
        Ok(Some(self.says()))
    }

    fn read_feature(&mut self, id: u8) -> Result<Vec<u8>, TransportError> {
        self.patience = self.patience.saturating_sub(1);
        if self.patience == 0 {
            return Err(TransportError::Disconnected("unplugged".to_owned()));
        }
        if id != 0
            && let Some(first) = self.asked.first_mut()
        {
            *first = id;
        }
        Ok(self.says())
    }

    fn read_input(&mut self, id: u8) -> Result<Vec<u8>, TransportError> {
        self.read_feature(id)
    }
}

/// A value the option takes.
fn a_value(option: &DeviceOption, dice: &mut Dice) -> OptionValue {
    match &option.kind {
        OptionKind::Range { min, max, step } => {
            let step = (*step).max(1);
            (min + step * dice.below(((max - min) / step + 1) as usize) as i32).into()
        }
        OptionKind::Choice(values) if !values.is_empty() => values[dice.below(values.len())].into(),
        _ => option.value,
    }
}

fn use_mouse(endpoint: &small_makers::Endpoint, dice: &mut Dice) {
    let Ok(mut mouse) = endpoint.connect() else { return };
    let _ = (mouse.battery(), mouse.guesses(), mouse.given());
    let Ok(image) = mouse.read_image() else { return };
    for (role, _) in mouse.jobs(&image).into_iter().take(3) {
        let _ = mouse.remap(role, Some(Remap::Mouse(2)));
        let _ = mouse.remap(role, None);
    }
    let options = mouse.options(&image);
    for _ in 0..options.len().min(6) {
        let option = &options[dice.below(options.len())];
        let _ = mouse.set_option(&option.id, a_value(option, dice));
    }
    let _ = mouse.put_back(&image);
}

fn use_keyboard(endpoint: &kept_keyboards::Endpoint, dice: &mut Dice) {
    let Ok(mut keyboard) = endpoint.connect() else { return };
    let _ = (keyboard.battery(), keyboard.guesses(), keyboard.given());
    if let Ok(shown) = keyboard.read() {
        for _ in 0..shown.options.len().min(4) {
            let option = &shown.options[dice.below(shown.options.len())];
            let _ = keyboard.set_option(&option.id, a_value(option, dice));
        }
        let _ = keyboard.set_depths(shown.depths.get(..2));
        if let Some(light) = &shown.light {
            let _ = keyboard.set_light(light);
        }
        if let Some(job) = shown.jobs.first() {
            let _ = keyboard.remap(job.layer, job.key, Some(Remap::Mouse(2)));
            let _ = keyboard.remap(job.layer, job.key, None);
        }
    }
    if let Ok(image) = keyboard.read_image() {
        let _ = keyboard.put_back(&image);
    }
}

/// What it hears without asking anything.
fn heard(seed: u64, len: usize) -> Vec<Vec<u8>> {
    let mut device = Nonsense::new(seed);
    (0..300)
        .map(|_| {
            device.asked = (0..len).map(|_| device.dice.next() as u8 & 0x1F).collect();
            device.asked[0] = device.dice.below(20) as u8;
            device.says()
        })
        .collect()
}

fn use_logitech(seed: u64, dice: &mut Dice) {
    let mut device = logitech_hidpp20::Hidpp20Device::new(Nonsense::new(seed), 0xFF);
    let _ = (
        device.survey(true),
        device.features(),
        device.device_name(),
        device.device_type(),
    );
    let _ = (
        device.firmware_entities(),
        device.unit_id(),
        device.product_ids(),
        device.battery(),
    );
    let _ = (
        device.enable_receiver_notifications(),
        device.dpi_list(0),
        device.sensor_dpi(0),
    );
    let _ = (
        device.extended_dpi_list(0, 0),
        device.extended_dpi(0),
        device.report_intervals(),
    );
    let _ = (
        device.live_report_rate_hz(),
        device.analog_limits(),
        device.thumb_wheel_notch(),
    );
    let _ = (
        device.led_effects_info(),
        device.led_zone_effect_ids(0),
        device.led_zone_effect(0),
    );
    let _ = (
        device.indicator_count(),
        device.indicator_info(0),
        device.onboard_description(),
    );
    let _ = (
        device.onboard_mode(),
        device.onboard_current_profile(),
        device.read_onboard_memory(),
    );
    let _ = (device.game_keys(), device.game_key_features());
    if let Ok(controls) = device.controls()
        && let Some(control) = controls.first()
    {
        let _ = device.divert_control(control.id, true, true);
    }
    if let Ok(options) = device.read_options() {
        for option in options.iter().take(6) {
            let _ = device.set_option(&option.id, a_value(option, dice));
        }
    }
    if let Ok(Some(lights)) = device.lights() {
        for light in a_light() {
            let _ = device.show_light(&lights, &light);
        }
    }
}

fn a_light() -> [logitech_hidpp20::Light; 2] {
    use logitech_hidpp20::Light;
    let color = crate::color::Rgb::new(1, 2, 3);
    [
        Light::Off,
        Light::Colours {
            everywhere: color,
            keys: vec![(4, color), (5, color)],
        },
    ]
}

fn use_razer(model: &'static razer::models::Model, seed: u64, dice: &mut Dice) {
    let Ok(mut device) = razer::Razer::with_wait(Nonsense::new(seed), model, Duration::ZERO) else {
        return;
    };
    let _ = (device.firmware(), device.serial(), device.battery());
    for option in device.read_options().unwrap_or_default().iter().take(6) {
        let _ = device.set_option(option, a_value(option, dice));
    }
    for control in device.remappable().unwrap_or_default().into_iter().take(3) {
        let _ = device.remap(control, Remap::Mouse(2));
        let _ = device.remap_back(control);
    }
    if let Ok(depths) = device.depths() {
        let _ = (device.own_depths(), device.set_depths(&depths));
    }
    for light in a_light() {
        let _ = device.show_light(&light);
    }
    let _ = device.show_own_light();
}

fn use_corsair(model: &'static corsair_bragi::models::Model, seed: u64, dice: &mut Dice) {
    let target = if model.is_keyboard() { 0 } else { 1 };
    let mut device = corsair_bragi::Bragi::new(Nonsense::new(seed), model.dialect, target);
    let _ = (
        device.hello(model),
        device.firmware(),
        device.battery(),
        device.paired(false),
        device.paired(true),
    );
    let _ = device.drive(false);
    for option in device.read_options(model).unwrap_or_default().iter().take(6) {
        let _ = device.set_option(model, option, a_value(option, dice));
    }
    let _ = (
        device.open_lights(model),
        device.assign(model, &corsair_bragi::keys::controls(model)),
    );
    let _ = device.set_depths(model, &corsair_bragi::keys::depths(model));
    let _ = (
        device.next_brightness(),
        device.turn_windows_key(model),
        device.release(),
    );
    for report in heard(seed, 64) {
        let _ = corsair_bragi::Heard::decode(model, model.dialect, target, &report);
    }
}

fn use_apex(board: &'static steelseries_apex::Board, seed: u64) {
    use steelseries_apex::Layer;
    let mut device = steelseries_apex::ApexDevice::of(board, Nonsense::new(seed)).without_pauses();
    let _ = (device.firmware(), device.layout(), device.region(), device.battery());
    if let Ok(Some(tuning)) = device.own_tuning() {
        let _ = device.tune(&tuning);
    }
    for layer in Layer::ALL {
        if let Ok(actions) = device.actions(layer) {
            let _ = device.set_actions(layer, &actions);
        }
    }
    let _ = (device.read_profile_name(1), device.read_memory(), device.release());
}

type SeededTry = Box<dyn Fn(u64, &mut Dice) + Send>;

/// The makers whose devices the service speaks to by itself.
fn big_makers() -> Vec<(String, SeededTry)> {
    let mut tries: Vec<(String, SeededTry)> = Vec::new();
    for number in 0..20 {
        tries.push((
            format!("Logitech {number}"),
            Box::new(move |seed, dice| use_logitech(seed + number, dice)),
        ));
    }
    tries.push((
        "Logitech headset".to_owned(),
        Box::new(|seed, dice| {
            let Ok(mut device) = logitech_centurion::Centurion::connect(Nonsense::new(seed)) else {
                return;
            };
            let _ = (device.name(), device.serial(), device.battery());
            for option in device.read_options().unwrap_or_default() {
                let _ = device.set_option(&option.id, a_value(&option, dice));
            }
        }),
    ));
    for model in razer::models::MODELS {
        tries.push((
            format!("Razer {}", model.name),
            Box::new(move |seed, dice| use_razer(model, seed, dice)),
        ));
    }
    tries.push((
        "Razer headset".to_owned(),
        Box::new(|seed, dice| {
            let mut device = razer::headset::BlackShark::new(Nonsense::new(seed));
            let _ = (device.is_on(), device.serial(), device.battery());
            for option in device.read_options().unwrap_or_default() {
                let _ = device.set_option(&option, a_value(&option, dice));
            }
        }),
    ));
    for model in corsair_bragi::models::MODELS {
        tries.push((
            format!("Corsair {}", model.name),
            Box::new(move |seed, dice| use_corsair(model, seed, dice)),
        ));
    }
    tries.push((
        "Corsair K70 LUX".to_owned(),
        Box::new(|seed, _| {
            let mut device = corsair_nxp::CorsairNxpDevice::without_pauses(Nonsense::new(seed));
            let _ = (device.identity(), device.read_stored_lighting());
        }),
    ));
    for board in corsair_nxp::live::Board::all() {
        tries.push((
            format!("Corsair {:04X}", board.product_id),
            Box::new(move |seed, _| {
                let mut device = corsair_nxp::live::LiveKeyboard::new(board, Nonsense::new(seed)).without_pauses();
                let _ = (device.firmware(), device.layout());
                let _ = (device.show(&Default::default(), 3), device.release());
            }),
        ));
    }
    for board in steelseries_apex::boards::all() {
        tries.push((
            format!("Apex {:04X}", board.product_id),
            Box::new(move |seed, _| use_apex(board, seed)),
        ));
    }
    for model in steelseries_mice::models::MODELS {
        tries.push((
            format!("SteelSeries {}", model.name),
            Box::new(move |seed, dice| {
                let link = [Link::Wired, Link::Cable, Link::Receiver][dice.below(3)];
                let device = steelseries_mice::Mouse::with_pause(Nonsense::new(seed), model, link, Duration::ZERO);
                let Ok(mut device) = device else { return };
                let _ = device.battery();
                let mut options = device.factory_options();
                for option in options.clone() {
                    let _ = device.set_option(&mut options, &option.id, a_value(&option, dice));
                }
            }),
        ));
    }
    for model in steelseries_headsets::models::MODELS {
        tries.push((
            format!("SteelSeries {}", model.name),
            Box::new(move |seed, dice| {
                let mut device = steelseries_headsets::Arctis::with_pause(Nonsense::new(seed), model, Duration::ZERO);
                let _ = device.battery();
                for option in device.read_options().unwrap_or_default().0 {
                    let _ = device.set_option(&option.id, a_value(&option, dice));
                }
            }),
        ));
    }
    for model in &hyperx_headsets::models::MODELS {
        tries.push((
            format!("HyperX {}", model.name),
            Box::new(move |seed, dice| {
                let mut device = hyperx_headsets::Cloud::with_pause(Nonsense::new(seed), model, Duration::ZERO);
                let _ = device.battery();
                for option in device.read_options().unwrap_or_default().0 {
                    let _ = device.set_option(&option.id, a_value(&option, dice));
                }
            }),
        ));
    }
    for dialect in [hyperx::Dialect::CloudIii, hyperx::Dialect::CloudAlpha] {
        tries.push((
            format!("HyperX {dialect:?}"),
            Box::new(move |seed, _| {
                let mut device = hyperx::Dongle::new(Nonsense::new(seed), dialect);
                let _ = (
                    device.read(),
                    device.settings(),
                    device.set(hyperx::Setting::AutoOff(20)),
                );
                for report in heard(seed, 62) {
                    let _ = hyperx::decode(&report);
                }
            }),
        ));
    }
    for is_receiver in [true, false] {
        tries.push((
            "HyperX Pulsefire Haste".to_owned(),
            Box::new(move |seed, dice| {
                let Ok(device) = hyperx_haste::Haste::new(Nonsense::new(seed), is_receiver) else {
                    return;
                };
                let mut device = device.without_pauses();
                let _ = device.battery();
                for option in device.read_options().unwrap_or_default().0 {
                    let _ = device.set_option(&option.id, a_value(&option, dice));
                }
            }),
        ));
    }
    tries.push((
        "Fnatic".to_owned(),
        Box::new(|seed, _| {
            let mut device = fnatic_streak::StreakDevice::new(Nonsense::new(seed));
            let _ = (
                device.firmware(),
                device.format(),
                device.shape(),
                device.active_profile(),
            );
            let _ = device.read_profile(1, &[4, 5, 6]);
        }),
    ));
    for link in [rongyuan_mouse::Link::Cable, rongyuan_mouse::Link::Receiver] {
        tries.push((
            format!("RongYuan {link:?}"),
            Box::new(move |seed, _| {
                let mut device = rongyuan_mouse::BlockMouse::new_without_pauses(Nonsense::new(seed), link);
                let _ = (device.relay(), device.identify(), device.firmware(), device.profile());
                if let Ok(config) = device.read() {
                    let _ = (
                        config.stages(),
                        config.stage_colour(0),
                        config.rate(),
                        config.lift_off(),
                    );
                }
                let _ = (device.read_macro(0), device.macros_played(), device.back_up());
            }),
        ));
    }
    for model in coolers::MODELS {
        tries.push((
            format!("cooler {}", model.name),
            Box::new(move |seed, _| {
                let mut device = coolers::Cooler::new(Nonsense::new(seed), model);
                for _ in 0..3 {
                    let Ok(reading) = device.read() else { continue };
                    let programs: Vec<_> = reading
                        .channels
                        .iter()
                        .map(|channel| (channel.id, coolers::Program::Speed(70)))
                        .collect();
                    let _ = device.set(&programs);
                }
                let _ = device.release();
            }),
        ));
    }
    for model in decks::MODELS {
        tries.push((
            format!("deck {}", model.name),
            Box::new(move |seed, _| {
                let mut decoder = decks::Decoder::new(model);
                for report in heard(seed, 64).into_iter().chain(heard(seed, 8)) {
                    let _ = decoder.events(&report);
                }
            }),
        ));
    }
    tries
}

type Try = Box<dyn Fn(&mut Dice) + Send>;

type Ids = (u16, u16);

/// Up to twelve models of each family, with a place and an interface they listen at.
fn everything() -> Vec<(String, Try)> {
    let mut tries: Vec<(String, Try)> = Vec::new();
    for line in include_str!("nonsense.txt").lines() {
        let numbers: Vec<u16> = line.split(' ').map(|n| u16::from_str_radix(n, 16).unwrap()).collect();
        let [vendor, product, page, usage, interface] = numbers[..] else {
            panic!("{line}")
        };
        let found = endpoints((vendor, product), (page, usage), interface.into());
        assert!(!found.is_empty(), "no longer known: {line}");
        tries.extend(found);
    }
    tries
}

fn endpoints(ids: Ids, usage: Ids, interface: i32) -> Vec<(String, Try)> {
    let list = HidList::sample(vec![Collection::sample(ids, usage, interface, "device", "path")]);
    let mut found: Vec<(String, Try)> = Vec::new();
    for endpoint in small_makers::find_endpoints(&list) {
        let what = format!("{:?} {:04X}:{:04X}", endpoint.family, ids.0, ids.1);
        found.push((what, Box::new(move |dice| use_mouse(&endpoint, dice))));
    }
    for endpoint in kept_keyboards::find_endpoints(&list) {
        let what = format!("keyboard {:?} {:04X}:{:04X}", endpoint.family, ids.0, ids.1);
        found.push((what, Box::new(move |dice| use_keyboard(&endpoint, dice))));
    }
    found
}

/// The numbers written in the sources: every known product is one of them.
fn written(folder: &std::path::Path, numbers: &mut std::collections::BTreeSet<u16>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            written(&path, numbers);
        } else {
            let text = std::fs::read_to_string(&path).unwrap().to_lowercase();
            let words = text.split(|c: char| !c.is_ascii_alphanumeric());
            let numbers_there =
                words.filter_map(|word| u16::from_str_radix(word.strip_prefix("0x").unwrap_or(word), 16).ok());
            numbers.extend(numbers_there);
        }
    }
}

/// Makes `nonsense.txt` again, for new families:
/// `cargo test -p rigsapp-hid list_the_models -- --ignored`.
#[test]
#[ignore = "only to list new models"]
fn list_the_models() {
    #[rustfmt::skip]
    const PLACES: [Ids; 26] = [
        (0xFF00, 1), (0xFF00, 2), (0xFF01, 1), (0xFF01, 2), (0xFF01, 0x10), (0xFF02, 1), (0xFF02, 2),
        (0xFF03, 1), (0xFF04, 2), (0xFF05, 1), (0xFF07, 0x0212), (0xFF0A, 1), (0xFF13, 1), (0xFF1C, 0x92),
        (0xFF31, 0x74), (0xFF55, 1), (0xFF60, 0x61), (0xFF7A, 1), (0xFF90, 1), (0xFFA0, 1), (0xFFC0, 1),
        (0xFFC1, 1), (0xFFF0, 1), (0xFFFF, 1), (0xFFFF, 2), (1, 5),
    ];
    let mut products = std::collections::BTreeSet::new();
    let sources = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src"));
    for folder in ["small_makers", "kept_keyboards", "controllers"] {
        written(&sources.join(folder), &mut products);
    }
    let small = small_makers::vendors().map(|vendor| (vendor, false));
    let mut vendors: Vec<(u16, bool)> = small
        .chain(kept_keyboards::vendors().into_iter().map(|vendor| (vendor, true)))
        .collect();
    vendors.sort_unstable();
    vendors.dedup();
    let vendors = Mutex::new(vendors);
    let families: Mutex<BTreeMap<String, BTreeMap<Ids, String>>> = Mutex::default();
    let look = || {
        loop {
            let Some((vendor, keyboards)) = vendors.lock().unwrap().pop() else {
                return;
            };
            let mut enough = 0;
            for &product in products.iter().filter(|product| **product > 0) {
                let mut collections = Vec::with_capacity(PLACES.len() * 4);
                for usage in PLACES {
                    for interface in 0..if keyboards { 2 } else { 4 } {
                        let path = format!("{:X} {:X} {interface}", usage.0, usage.1);
                        collections.push(Collection::sample((vendor, product), usage, interface, &path, &path));
                    }
                }
                let list = HidList::sample(collections);
                let found: Vec<(String, String)> = if keyboards {
                    let found = kept_keyboards::find_endpoints(&list).into_iter();
                    found.map(|of| (format!("k {:?}", of.family), of.path)).collect()
                } else {
                    let found = small_makers::find_endpoints(&list).into_iter();
                    found.map(|of| (format!("{:?}", of.family), of.path)).collect()
                };
                enough += usize::from(!found.is_empty());
                let mut families = families.lock().unwrap();
                for (family, path) in found {
                    families
                        .entry(family)
                        .or_default()
                        .entry((vendor, product))
                        .or_insert(path);
                }
                // Hundreds of keyboards of a maker speak the same way.
                if keyboards && enough > 12 {
                    break;
                }
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(look);
        }
    });
    let mut lines = Vec::new();
    for models in families.into_inner().unwrap().into_values() {
        let step = models.len().div_ceil(12);
        for ((vendor, product), path) in models.into_iter().step_by(step) {
            lines.push(format!("{vendor:04X} {product:04X} {path}\n"));
        }
    }
    std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/src/nonsense.txt"), lines.concat()).unwrap();
}

#[test]
fn whatever_a_device_answers_nothing_panics() {
    let tries = everything();
    assert!(tries.len() > 100);
    try_all(tries, |attempt, seed| attempt(&mut Dice(seed ^ 0x55)));
}

#[test]
fn whatever_a_big_maker_s_device_answers_nothing_panics() {
    try_all(big_makers(), |attempt, seed| attempt(seed, &mut Dice(seed ^ 0x55)));
}

/// `RIGSAPP_ROUNDS`: how many different answers each device gives; 1 for the usual tests.
fn try_all<F: Send>(tries: Vec<(String, F)>, run: impl Fn(&F, u64) + Sync) {
    let rounds: u64 = std::env::var("RIGSAPP_ROUNDS").map_or(1, |rounds| rounds.parse().unwrap());
    let queue = Mutex::new(tries);
    let panics: Mutex<BTreeMap<String, u64>> = Mutex::default();
    let work = || {
        loop {
            let Some((what, attempt)) = queue.lock().unwrap().pop() else {
                return;
            };
            for round in 1..=rounds {
                let seed = round.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 1;
                SEED.set(Some(seed));
                if let Err(why) = panic::catch_unwind(AssertUnwindSafe(|| run(&attempt, seed))) {
                    let why = why
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| why.downcast_ref::<&str>().map(|text| (*text).to_owned()))
                        .unwrap_or_default();
                    panics.lock().unwrap().entry(format!("{what}: {why}")).or_insert(round);
                }
            }
        }
    };
    // They mostly sleep, as they do between two requests to a real device.
    std::thread::scope(|scope| {
        for _ in 0..48 {
            scope.spawn(work);
        }
    });
    let panics = panics.into_inner().unwrap();
    assert!(panics.is_empty(), "{panics:#?}");
}
