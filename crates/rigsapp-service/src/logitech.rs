//! Logitech devices, and Razer's, set in one way whatever their model (an MX mouse, a keyboard, a headset, and
//! what a G mouse keeps outside its profiles), for the local channel's clients. No Win32 here.
//!
//! These devices forget most of what they are given when they are turned off: what the user chose
//! is in a file, and given back when the device answers again (the service starts, a device is
//! plugged in or wakes up, the PC wakes up, the device says that it forgot).
//!
//! A button that the user gave something else to do tells its presses, which come through the
//! battery listeners (`battery.rs`), and the service does the work: keys, clicks, an action of the
//! user's library. It does its own work again when the service stops. Held while the mouse moves,
//! it can do something for each way: the first that goes far enough counts.
//!
//! The keys G1, G2… of a gaming keyboard tell their presses in the same way, with a set of jobs
//! for each of M1, M2 and M3. Its lights show what the user chose while the service runs, and
//! rest while nobody touches a keyboard without its cable.
//!
//! A Razer device is given what its buttons do once and for all, until it is turned off: it does
//! the work itself, and presses the key that stands for an action of the library.
//!
//! A Corsair device the user chose anything for is driven ([`Drivers`]) while the service runs: its
//! buttons tell their presses, as Logitech's do.
//!
//! A HyperX keyboard, mouse or microphone forgets its lights as soon as nobody shows them: its
//! [`Painters`] do while the service runs.
//!
//! A small maker's mouse, or a keyboard of Wooting or Keychron, keeps everything in its own memory:
//! what it says is what is shown, and nothing is given back. Only an action of the library is
//! remembered, as the device just knows the key that stands for it.

use std::collections::{BTreeMap, HashSet};
use std::io;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use rigsapp_core::actions::{Library, Trigger};
use rigsapp_core::light_sync::{Follower, Look, Sync};
use rigsapp_core::macros::Step;
use rigsapp_core::screen::BatteryFact;
use rigsapp_core::storage;
use rigsapp_devices::battery::DeviceType;
use rigsapp_devices::corsair::{self, DpiMove, Drivers, News, Sink};
use rigsapp_devices::light_sync;
use rigsapp_devices::logitech::{self as devices, AllWanted, Changed, Device, Maker, Place, Scan, Wanted};
use rigsapp_devices::painters::{Painters, wait_for};
use rigsapp_devices::razer::{self, KeyDepth, Remap, SNIPER_DPI, Special};
use rigsapp_devices::steelseries;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::logitech_hidpp20::options::{DeviceOption, OptionKind, OptionValue};
use rigsapp_hid::logitech_hidpp20::{
    ControlEvent, DEVICE_INDEX_CORDED, Direction, GameKeyEvent, Light, LightKind, Message, RECEIVER_SLOTS,
    thumb_wheel_turn, user_activity,
};
use rigsapp_ipc::logitech::{
    CORSAIR_BUTTONS, ControlJob, DeviceControl, DeviceDepth, DeviceLight, DeviceLighting, GAME_KEY_SETS, HYPERSHIFT,
    KeyTravel, LogitechDetails, LogitechDevice, LogitechEdit, RAZER_BUTTONS, RECORD_KEY, SMALL_BUTTONS, SettingValue,
    THUMB_WHEEL, WHEEL_MODE, game_key, game_key_of,
};
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::protocol::{ButtonAction, ReplyBody};
use serde::{Deserialize, Serialize};

use crate::actions::Hands;
use crate::app::Wake;
use crate::battery::{Followed, LogitechNews};
use crate::device_settings;
use crate::devices::DeviceQueue;
use crate::log;
use crate::profiles::Reply;
use crate::station_screens::StationScreens;
use crate::strokes::{self, Stroke};

const FILE: &str = "logitech.json";
const MAX_FILE: u64 = 1024 * 1024;
/// How far the mouse goes, in its own steps, before it is a gesture: a few millimetres.
const GESTURE: i32 = 150;

/// How long a reading answers whoever asks, without asking the device again: each question to a
/// wireless headset takes room from its sound, which crackles when they never stop.
const FRESH: Duration = Duration::from_secs(2);

const GONE: &str = "this device is no longer there";

/// What the user chose, by device.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Choices {
    #[serde(default)]
    devices: BTreeMap<String, Choice>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Choice {
    /// For whoever reads the file.
    name: String,
    #[serde(default)]
    settings: BTreeMap<String, SettingValue>,
    #[serde(default)]
    controls: BTreeMap<u16, ControlJob>,
    /// The keys that stand for the actions of the library, on the buttons of a Razer device.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    triggers: BTreeMap<u16, Trigger>,
    /// By key: where it acts, then its Rapid Trigger.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    depths: BTreeMap<u8, (u8, u8)>,
    /// None: the device lights itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    light: Option<DeviceLight>,
}

/// Whether the keyboard is asked for this key together with all the G keys.
fn is_game_key(control: u16) -> bool {
    game_key_of(control).is_some()
}

/// Whether the device itself does the work of this button once it was told.
fn is_told_once(control: u16) -> bool {
    (RAZER_BUTTONS..CORSAIR_BUTTONS).contains(&control) || control >= SMALL_BUTTONS
}

impl Choice {
    fn has_game_keys(&self) -> bool {
        self.controls.keys().any(|&control| is_game_key(control))
    }

    /// `set`: the set of G keys in use.
    fn wanted(&self, set: u8) -> Wanted {
        Wanted {
            options: self
                .settings
                .iter()
                .filter_map(|(id, value)| Some((id.clone(), device_settings::asked(value).ok()?)))
                .collect(),
            controls: self
                .controls
                .iter()
                .filter(|&(&control, _)| control != THUMB_WHEEL && control != RECORD_KEY && !is_game_key(control))
                .filter(|&(&control, _)| !is_told_once(control))
                .map(|(&control, job)| (control, job.has_gestures()))
                .collect(),
            thumb_wheel: self.controls.contains_key(&THUMB_WHEEL),
            game_keys: self.has_game_keys().then_some(set),
            light: self.light(),
            remaps: self
                .controls
                .iter()
                .filter(|&(&control, _)| is_told_once(control))
                .filter_map(|(&control, job)| {
                    let trigger = self.triggers.get(&control).copied();
                    Some((control, remap_of(job.press.as_ref()?, trigger).ok()?))
                })
                .collect(),
            depths: self
                .depths
                .iter()
                .map(|(&key, &(press, rapid))| KeyDepth { key, press, rapid })
                .collect(),
        }
    }

    fn light(&self) -> Option<Light> {
        light_of(self.light.as_ref()?).ok()
    }
}

/// What a Razer device is told that a button does; `trigger`: the key of an action of the library.
fn remap_of(action: &ButtonAction, trigger: Option<Trigger>) -> Result<Remap, String> {
    Ok(match action {
        ButtonAction::Mouse { buttons } if buttons.count_ones() == 1 && *buttons < 32 => {
            Remap::Mouse(buttons.trailing_zeros() as u8 + 1)
        }
        // A modifier alone is a modifier held with no key.
        ButtonAction::Key { usage, modifiers } if (0xE0..=0xE7).contains(usage) => Remap::Key {
            usage: 0,
            modifiers: modifiers | 1 << (usage - 0xE0),
        },
        ButtonAction::Key { usage, modifiers } => Remap::Key {
            usage: *usage,
            modifiers: *modifiers,
        },
        ButtonAction::Media { usage } => Remap::Media(*usage),
        ButtonAction::Disabled => Remap::Nothing,
        ButtonAction::Pc { name } => {
            let trigger = trigger.ok_or_else(|| format!("there is no action \"{name}\""))?;
            Remap::Key {
                usage: trigger.usage,
                modifiers: trigger.modifiers,
            }
        }
        ButtonAction::Special { name } => Remap::Special(match name.as_str() {
            HYPERSHIFT => Special::Hypershift,
            WHEEL_MODE => Special::WheelMode,
            "dpi-up" => Special::DpiUp,
            "dpi-down" => Special::DpiDown,
            "dpi-cycle" => Special::DpiCycle,
            "dpi-shift" => Special::Sniper(SNIPER_DPI),
            "wheel-left" => Special::TiltLeft,
            "wheel-right" => Special::TiltRight,
            _ => return Err(format!("this device has no \"{name}\"")),
        }),
        _ => return Err("this device's buttons cannot do that".to_owned()),
    })
}

/// What a small maker's mouse says that a button does; `Unknown`: something it cannot tell.
fn action_of(job: Option<Remap>) -> ButtonAction {
    let special = |name: &str| ButtonAction::Special { name: name.to_owned() };
    match job {
        None => ButtonAction::Unknown,
        Some(Remap::Nothing) => ButtonAction::Disabled,
        Some(Remap::Mouse(button)) => ButtonAction::Mouse {
            buttons: 1 << (button.clamp(1, 16) - 1),
        },
        Some(Remap::Key { usage: 0, modifiers }) if modifiers.count_ones() == 1 => ButtonAction::Key {
            usage: 0xE0 + modifiers.trailing_zeros() as u8,
            modifiers,
        },
        Some(Remap::Key { usage, modifiers }) => ButtonAction::Key { usage, modifiers },
        Some(Remap::Media(usage)) => ButtonAction::Media { usage },
        Some(Remap::Special(what)) => match what {
            Special::Hypershift => special(HYPERSHIFT),
            Special::WheelMode => special(WHEEL_MODE),
            Special::DpiUp => special("dpi-up"),
            Special::DpiDown => special("dpi-down"),
            Special::DpiCycle => special("dpi-cycle"),
            Special::Sniper(_) => special("dpi-shift"),
            Special::TiltLeft => special("wheel-left"),
            Special::TiltRight => special("wheel-right"),
        },
    }
}

/// Whether changing the setting `one` may change `other` on a Razer device.
fn go_together(one: &str, other: &str) -> bool {
    let both = |is: fn(&str) -> bool| is(one) && is(other);
    both(|id| id.starts_with("dpi")) || both(|id| id.ends_with("-height"))
}

/// Whether the device keeps in its own memory all it is given.
fn keeps(device: &Device) -> bool {
    matches!(device.maker, Maker::Small(_))
}

/// Whether Rigsapp draws its lights picture by picture: its own light comes back by itself.
fn is_drawn(device: &Device) -> bool {
    matches!(device.maker, Maker::Corsair | Maker::HyperX)
}

/// Whether its lights are drawn now: a scene, on a keyboard that has effects of its own, is too.
fn is_painted(device: &Device, light: &Light) -> bool {
    device.maker == Maker::HyperX
        || keeps(device)
        || (matches!(device.maker, Maker::Razer | Maker::Logitech) && light.kind() == LightKind::Painted)
}

/// On the devices' thread: a device no longer shows the light of every device.
fn light_as_before(
    device: &Device,
    light: Option<&Light>,
    settings: &[(String, OptionValue)],
) -> Result<(), rigsapp_devices::Error> {
    if device.lights.is_some() && !is_drawn(device) && !keeps(device) {
        devices::set_light(device, light)?;
    }
    for (id, value) in settings {
        let option = device.options.iter().find(|option| option.id == *id);
        // An effect Rigsapp does not know cannot be asked for: the device keeps the last one.
        if option.is_some_and(|option| option.accepts(*value)) {
            devices::set_option(device, id, *value)?;
        }
    }
    Ok(())
}

/// What such a device says it shows.
fn light_shown(light: &Light) -> DeviceLight {
    match light {
        Light::Off => DeviceLight::Off,
        Light::Colours { everywhere, keys } => {
            let mut light = DeviceLight::Fixed {
                color: everywhere.to_string(),
                keys: BTreeMap::new(),
            };
            for (key, colour) in keys {
                light.paint(&[*key], &colour.to_string());
            }
            light
        }
        Light::Breathing {
            colour,
            period_ms,
            brightness,
        } => DeviceLight::Breathing {
            color: colour.to_string(),
            period_ms: *period_ms,
            brightness: *brightness,
        },
        Light::Cycle { period_ms, brightness } => DeviceLight::Cycle {
            period_ms: *period_ms,
            brightness: *brightness,
        },
        Light::Wave {
            period_ms,
            brightness,
            direction,
        } => DeviceLight::Wave {
            period_ms: *period_ms,
            brightness: *brightness,
            direction: match direction {
                Direction::Right => "right",
                Direction::Left => "left",
                Direction::Up => "up",
                Direction::Down => "down",
                Direction::Outwards => "outwards",
            }
            .to_owned(),
        },
        Light::Ripple { colour } => DeviceLight::Ripple {
            color: colour.to_string(),
        },
        Light::Reactive { colour } => DeviceLight::Reactive {
            color: colour.to_string(),
        },
        Light::Starlight { colour } => DeviceLight::Starlight {
            color: colour.to_string(),
        },
        // Only ever shown with the other devices, never a device's own light.
        Light::Painted { .. } => DeviceLight::Unknown,
    }
}

/// What the device is asked to show.
fn light_of(light: &DeviceLight) -> Result<Light, String> {
    let colour = |text: &str| text.parse::<Rgb>();
    Ok(match light {
        DeviceLight::Off => Light::Off,
        DeviceLight::Fixed { color, keys } => {
            let mut painted = Vec::new();
            for (own, keys) in keys {
                let own = colour(own)?;
                painted.extend(keys.iter().map(|&key| (key, own)));
            }
            Light::Colours {
                everywhere: colour(color)?,
                keys: painted,
            }
        }
        DeviceLight::Breathing {
            color,
            period_ms,
            brightness,
        } => Light::Breathing {
            colour: colour(color)?,
            period_ms: *period_ms,
            brightness: *brightness,
        },
        DeviceLight::Cycle { period_ms, brightness } => Light::Cycle {
            period_ms: *period_ms,
            brightness: *brightness,
        },
        DeviceLight::Wave {
            period_ms,
            brightness,
            direction,
        } => Light::Wave {
            period_ms: *period_ms,
            brightness: *brightness,
            direction: match direction.as_str() {
                "right" => Direction::Right,
                "left" => Direction::Left,
                "up" => Direction::Up,
                "down" => Direction::Down,
                "outwards" => Direction::Outwards,
                other => return Err(format!("\"{other}\" is not a way a wave goes")),
            },
        },
        DeviceLight::Ripple { color } => Light::Ripple { colour: colour(color)? },
        DeviceLight::Reactive { color } => Light::Reactive { colour: colour(color)? },
        DeviceLight::Starlight { color } => Light::Starlight { colour: colour(color)? },
        DeviceLight::Unknown => return Err("this service does not know this light".to_owned()),
    })
}

fn kind_name(kind: LightKind) -> &'static str {
    match kind {
        LightKind::Off => "off",
        LightKind::Colours => "fixed",
        LightKind::Breathing => "breathing",
        LightKind::Cycle => "cycle",
        LightKind::Wave => "wave",
        LightKind::Ripple => "ripple",
        LightKind::Reactive => "reactive",
        LightKind::Starlight => "starlight",
        // Never proposed for one device alone.
        LightKind::Painted => "painted",
    }
}

/// Refuses what `device` cannot do, without asking it.
fn check(device: &Device, edit: &LogitechEdit) -> Result<(), String> {
    match edit {
        LogitechEdit::Setting { setting, value } => {
            let option = device.options.iter().find(|option| option.id == *setting);
            let option = option.ok_or_else(|| format!("the {} has no \"{setting}\"", device.name))?;
            if !option.accepts(device_settings::asked(value)?) {
                return Err(format!("the {} does not take this for \"{setting}\"", device.name));
            }
        }
        LogitechEdit::Lighting { light } => {
            let lights = device.lights.as_ref();
            let lights = lights.ok_or_else(|| format!("the {} has no such light", device.name))?;
            let asked = light.as_ref().map(light_of).transpose()?;
            if asked.is_some_and(|asked| !lights.accepts(&asked)) {
                return Err(format!("the {} cannot show this light", device.name));
            }
        }
        LogitechEdit::Depth { keys } => {
            let known = |key: u8| device.depths.iter().any(|depth| depth.key == key);
            if device.travel == 0 || keys.iter().any(|one| !known(one.key)) {
                return Err(format!("the {} does not set how deep this key acts", device.name));
            }
        }
        // Checked with the user's library.
        LogitechEdit::Control { .. } | LogitechEdit::Unknown => {}
    }
    Ok(())
}

/// Where the user's choices are read and written; elsewhere in the tests.
struct File {
    load: fn() -> io::Result<Choices>,
    save: fn(&Choices) -> io::Result<()>,
}

const USER_FILE: File = File {
    load: || match storage::load(&storage::folder()?.join(FILE), MAX_FILE) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Choices::default()),
        other => other,
    },
    save: |choices| storage::save(&storage::folder()?.join(FILE), choices),
};

type Client = (ClientId, u32);

enum Outcome {
    Scanned(Result<Scan, String>),
    /// `client`: who waits for it; none when the device came back by itself.
    Read {
        place: Place,
        key: Option<String>,
        client: Option<Client>,
        result: Box<Result<Option<Device>, String>>,
    },
    /// `client`: who waits for it; none for a change that was held back ([`Held`]).
    Set {
        key: String,
        client: Option<Client>,
        value: SettingValue,
        result: Result<Changed, String>,
    },
    Diverted {
        key: String,
        client: Client,
        control: u16,
        job: Option<ControlJob>,
        trigger: Option<Trigger>,
        /// The mouse as it now is, when it says it.
        now: Option<Box<Device>>,
        result: Result<(), String>,
    },
    /// `asked`: the keys changed; none: every key has its own depth again.
    Deepened {
        key: String,
        client: Option<Client>,
        asked: Vec<KeyTravel>,
        result: Result<Vec<KeyDepth>, String>,
    },
    Lit {
        key: String,
        client: Option<Client>,
        light: Option<DeviceLight>,
        /// The device as it now is, when it keeps its light itself.
        result: Result<Option<Box<Device>>, String>,
    },
    /// A Corsair device that is driven, or a HyperX one that is lit, by its key, says something.
    Driven(String, News),
    /// Something the service did by itself: only a failure is told, in the log.
    Done(Result<(), String>),
}

/// A change to a device that keeps everything in its memory: written a second after the last one
/// ([`Logitech::write_held`]), since each write wears that memory. A slider moved writes once.
struct Held {
    key: String,
    edit: LogitechEdit,
    /// Handed to the devices' thread.
    writing: bool,
}

impl Held {
    /// Whether `edit` replaces this one.
    fn is_replaced_by(&self, key: &str, edit: &LogitechEdit) -> bool {
        !self.writing
            && self.key == key
            && match (&self.edit, edit) {
                (LogitechEdit::Setting { setting, .. }, LogitechEdit::Setting { setting: other, .. }) => {
                    setting == other
                }
                (LogitechEdit::Lighting { .. }, LogitechEdit::Lighting { .. }) => true,
                (LogitechEdit::Depth { keys }, LogitechEdit::Depth { keys: others }) => {
                    keys.iter().all(|one| others.iter().any(|other| other.key == one.key))
                }
                _ => false,
            }
    }
}

/// Whether a change is one of many: a slider or a colour being dragged.
fn is_dragged(device: &Device, edit: &LogitechEdit) -> bool {
    match edit {
        LogitechEdit::Setting { setting, .. } => {
            let option = device.options.iter().find(|option| option.id == *setting);
            option.is_some_and(|option| matches!(option.kind, OptionKind::Range { .. } | OptionKind::Light(_)))
        }
        LogitechEdit::Lighting { .. } => true,
        // None: each key its own depth, which only the device knows.
        LogitechEdit::Depth { keys } => !keys.is_empty(),
        LogitechEdit::Control { .. } | LogitechEdit::Unknown => false,
    }
}

/// The control held now, on the way to a gesture.
#[derive(Debug, Default)]
struct Gesture {
    control: u16,
    x: i32,
    y: i32,
    done: bool,
}

struct Known {
    device: Device,
    connected: bool,
    /// The controls held, and what each did when it was pressed: undone when it is let go,
    /// whatever its job is by then.
    held: Vec<(u16, Option<ButtonAction>)>,
    gesture: Option<Gesture>,
    /// What the wheel turned since its last notch.
    turned: i32,
    /// The set of the G keys in use, from M1 to M3, and which of these keys are down.
    set: u8,
    game_keys_down: u32,
    /// Its lights are off: nobody touched it for a while.
    resting: bool,
    /// When what is known of it was last what it said; `None`: it may be otherwise.
    said_at: Option<Instant>,
}

impl Known {
    fn new(device: Device) -> Self {
        Self {
            device,
            connected: true,
            held: Vec::new(),
            gesture: None,
            turned: 0,
            set: 1,
            game_keys_down: 0,
            resting: false,
            said_at: Some(Instant::now()),
        }
    }

    fn is_fresh(&self) -> bool {
        self.connected && self.said_at.is_some_and(|at| at.elapsed() < FRESH)
    }

    fn shown(&self) -> LogitechDevice {
        LogitechDevice {
            key: self.device.key.clone(),
            maker: self.device.maker.name().to_owned(),
            name: self.device.name.clone(),
            kind: self.device.kind.and_then(kind),
            base: self.device.base.clone(),
            connected: self.connected,
        }
    }
}

fn kind(kind: DeviceType) -> Option<String> {
    match kind {
        DeviceType::Receiver | DeviceType::Other(_) => None,
        DeviceType::RemoteControl => Some("remote".to_owned()),
        known => Some(known.to_string()),
    }
}

pub struct Logitech {
    queue: DeviceQueue,
    wake: Wake,
    hands: Arc<dyn Hands>,
    file: File,
    choices: Choices,
    /// Why the user's file could not be read: it is not written over.
    broken: Option<String>,
    done: Sender<Outcome>,
    finished: Receiver<Outcome>,
    revision: u64,
    known: Vec<Known>,
    /// Those the last scan missed, being asked once more.
    asked_again: Vec<Place>,
    /// Actions of the user's library to do ([`Logitech::take_asked`]).
    asked: Vec<String>,
    drivers: Drivers,
    painters: Painters,
    stations: StationScreens,
    /// The light every device shows together.
    sync: Sync,
    /// By device that shows it: what its settings that are lights were set to.
    own_lights: BTreeMap<String, Vec<(String, OptionValue)>>,
    /// Changes on their way to devices that keep them, oldest first.
    held: Vec<Held>,
    /// By device: why its last change was not written, until the next one.
    not_written: BTreeMap<String, String>,
    /// The last [`Logitech::take_finished`] was about buttons only: there is nothing to show.
    only_presses: bool,
}

impl Logitech {
    pub fn start(queue: DeviceQueue, wake: Wake, hands: Arc<dyn Hands>) -> Self {
        Self::with(queue, wake, hands, USER_FILE)
    }

    fn with(queue: DeviceQueue, wake: Wake, hands: Arc<dyn Hands>, file: File) -> Self {
        let (choices, broken) = match (file.load)() {
            Ok(choices) => (choices, None),
            Err(error) => {
                log::line(format_args!("Logitech settings not read: {error}."));
                (Choices::default(), Some(error.to_string()))
            }
        };
        let (done, finished) = mpsc::channel();
        let (told, awaken) = (done.clone(), wake.clone());
        let sink: Sink = Arc::new(move |key, news| {
            if told.send(Outcome::Driven(key.to_owned(), news)).is_ok() {
                awaken();
            }
        });
        rigsapp_devices::kept_keyboards::lights_them();
        let (drivers, painters) = (Drivers::new(sink.clone()), Painters::new(sink));
        Self {
            queue,
            wake,
            hands,
            file,
            choices,
            broken,
            done,
            finished,
            revision: 0,
            known: Vec::new(),
            asked_again: Vec::new(),
            asked: Vec::new(),
            drivers,
            painters,
            stations: StationScreens::new(),
            sync: Sync::default(),
            own_lights: BTreeMap::new(),
            held: Vec::new(),
            not_written: BTreeMap::new(),
            only_presses: false,
        }
    }

    /// See [`State::logitech_revision`](rigsapp_ipc::protocol::State::logitech_revision).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn devices(&self) -> Vec<LogitechDevice> {
        self.known.iter().map(Known::shown).collect()
    }

    /// The features whose notifications `battery.rs` passes on.
    pub fn followed(&self) -> HashSet<Followed> {
        self.known
            .iter()
            .flat_map(|known| {
                let place = &known.device.place;
                known
                    .device
                    .events
                    .all()
                    .map(|feature| (place.endpoint.clone(), place.device_index, feature))
            })
            .collect()
    }

    /// The actions of the user's library that buttons asked for since the last call.
    pub fn take_asked(&mut self) -> Vec<String> {
        std::mem::take(&mut self.asked)
    }

    fn wanted(&self) -> AllWanted {
        self.choices
            .devices
            .iter()
            .map(|(key, choice)| {
                let set = self.find(key).map_or(1, |known| known.set);
                let mut wanted = choice.wanted(set);
                if self.sync.look_of(key).is_some() {
                    // Shown once it is read ([`Self::follow`]).
                    wanted.light = None;
                    wanted
                        .options
                        .retain(|(_, value)| !matches!(value, OptionValue::Light(_)));
                }
                (key.clone(), wanted)
            })
            .collect()
    }

    fn send(&self, job: impl FnOnce() -> Outcome + Send + 'static) {
        let (done, wake) = (self.done.clone(), self.wake.clone());
        self.queue.run(move || {
            if done.send(job()).is_ok() {
                wake();
            }
        });
    }

    /// Looks for the devices again, and gives them what the user chose.
    pub fn scan(&self) {
        let wanted = self.wanted();
        self.send(move || Outcome::Scanned(devices::scan(&wanted).map_err(|error| error.to_string())));
    }

    /// Reads one device; the reply comes at once (`Some`) when it was read just before, else
    /// through [`Logitech::take_finished`].
    pub fn read(&self, client: ClientId, id: u32, key: &str) -> Result<Option<ReplyBody>, String> {
        let known = self.find(key).ok_or(GONE)?;
        if known.is_fresh() {
            return Ok(Some(self.details(key)));
        }
        log::line(format_args!("{}: read again for a page.", known.device.name));
        self.read_place(known.device.place.clone(), Some(key.to_owned()), Some((client, id)));
        Ok(None)
    }

    /// Something was asked of this device: it is read again before it is shown.
    fn no_longer_fresh(&mut self, key: &str) {
        if let Some(known) = self.known.iter_mut().find(|known| known.device.key == key) {
            known.said_at = None;
        }
    }

    fn read_place(&self, place: Place, key: Option<String>, client: Option<Client>) {
        let wanted = self.wanted();
        self.send(move || Outcome::Read {
            result: Box::new(devices::read_at(&place, &wanted).map_err(|error| error.to_string())),
            place,
            key,
            client,
        });
    }

    /// Changes a setting or gives a control something to do, checked here first; the reply comes
    /// as for a reading, or at once (`Some`) when [`Logitech::write_held`] is to be called in a second.
    pub fn edit(
        &mut self,
        client: ClientId,
        id: u32,
        key: &str,
        edit: LogitechEdit,
        library: &Library,
    ) -> Result<Option<ReplyBody>, String> {
        if let Some(error) = &self.broken {
            return Err(format!("your Logitech settings could not be read: {error}"));
        }
        let device = &self.find(key).ok_or(GONE)?.device;
        if keeps(device) {
            let is_dragged = is_dragged(device, &edit);
            if is_dragged {
                check(device, &edit)?;
            }
            self.not_written.remove(key);
            if is_dragged {
                self.held.retain(|held| !held.is_replaced_by(key, &edit));
                self.held.push(Held {
                    key: key.to_owned(),
                    edit,
                    writing: false,
                });
                return Ok(Some(self.details(key)));
            }
            // It may depend on those before it: another profile of the device, for one.
            self.write_held();
        }
        self.change(Some((client, id)), key, edit, library)?;
        Ok(None)
    }

    /// Writes what was held back, now that nothing moves any more.
    pub fn write_held(&mut self) {
        let waiting: Vec<(String, LogitechEdit)> = self
            .held
            .iter_mut()
            .filter(|held| !held.writing)
            .map(|held| {
                held.writing = true;
                (held.key.clone(), held.edit.clone())
            })
            .collect();
        for (key, edit) in waiting {
            if let Err(error) = self.change(None, &key, edit, &Library::default()) {
                self.written(&key, Err(&error));
            }
        }
    }

    /// Before the service stops: writes what was held back. Returns what to wait on (one message,
    /// once it is written), or `None` when nothing is.
    pub fn flush(&mut self) -> Option<Receiver<()>> {
        self.write_held();
        if self.held.is_empty() {
            return None;
        }
        let (flushed, receiver) = mpsc::channel();
        // The jobs run in the order they were queued: this one after every write.
        self.queue.run(move || {
            let _ = flushed.send(());
        });
        Some(receiver)
    }

    /// The oldest change being written to this device is over.
    fn written(&mut self, key: &str, result: Result<(), &str>) {
        if let Some(index) = self.held.iter().position(|held| held.writing && held.key == key) {
            self.held.remove(index);
        }
        if let Err(error) = result {
            self.not_written.insert(key.to_owned(), error.to_owned());
        }
    }

    /// Hands a change to the devices' thread, checked here first.
    fn change(&self, client: Option<Client>, key: &str, edit: LogitechEdit, library: &Library) -> Result<(), String> {
        let known = self.find(key).ok_or(GONE)?;
        check(&known.device, &edit)?;
        let (device, set, resting) = (known.device.clone(), known.set, known.resting);
        let key = key.to_owned();
        match edit {
            LogitechEdit::Setting { setting, value } => {
                let asked = device_settings::asked(&value)?;
                self.send(move || Outcome::Set {
                    result: devices::set_option(&device, &setting, asked).map_err(|error| error.to_string()),
                    key,
                    client,
                    value,
                });
            }
            LogitechEdit::Control { control, job } => {
                let client = client.ok_or("a button is never held back")?;
                let job = job.filter(|job| !job.is_empty());
                check_job(&device, control, job.as_ref(), library)?;
                let press = job.as_ref().and_then(|job| job.press.as_ref());
                let trigger = press.and_then(|press| trigger_of(press, library));
                let remap = match press {
                    Some(press) if is_told_once(control) => Some(remap_of(press, trigger)?),
                    _ => None,
                };
                self.send(move || {
                    let on = job.is_some();
                    let mut now = None;
                    let result = if keeps(&device) {
                        devices::remap(&device, control, remap).map(|device| now = Some(Box::new(device)))
                    } else if device.maker == Maker::SteelSeries {
                        steelseries::remap(&device, control, remap)
                    } else if is_told_once(control) {
                        razer::remap(&device, control, remap)
                    } else if control == THUMB_WHEEL {
                        devices::divert_thumb_wheel(&device, on)
                    } else if is_game_key(control) {
                        // Given back once none of them has a job (`was_diverted`).
                        if on {
                            devices::divert_game_keys(&device, Some(set))
                        } else {
                            Ok(())
                        }
                    } else if control == RECORD_KEY {
                        // It tells its presses without being asked.
                        Ok(())
                    } else {
                        let moves = job.as_ref().is_some_and(ControlJob::has_gestures);
                        devices::divert(&device, control, on, moves)
                    };
                    Outcome::Diverted {
                        key,
                        client,
                        control,
                        job,
                        trigger,
                        now,
                        result: result.map_err(|error| error.to_string()),
                    }
                });
            }
            LogitechEdit::Lighting { light } => {
                let asked = light.as_ref().map(light_of).transpose()?;
                self.send(move || {
                    let result = match &asked {
                        Some(asked) if resting => devices::rest_lights(&device, Some(asked)).map(|()| None),
                        asked => devices::set_light(&device, asked.as_ref()),
                    };
                    Outcome::Lit {
                        key,
                        client,
                        light,
                        result: result.map_err(|error| error.to_string()),
                    }
                });
            }
            LogitechEdit::Depth { keys } => {
                self.send(move || {
                    let wanted: Vec<KeyDepth> = keys
                        .iter()
                        .map(|&KeyTravel { key, press, rapid }| KeyDepth { key, press, rapid })
                        .collect();
                    let result = devices::set_depths(&device, (!wanted.is_empty()).then_some(&wanted));
                    Outcome::Deepened {
                        key,
                        client,
                        asked: keys,
                        result: result.map_err(|error| error.to_string()),
                    }
                });
            }
            LogitechEdit::Unknown => return Err("this service does not know this Logitech setting".to_owned()),
        }
        Ok(())
    }

    /// The light every device shows together: from now on over what the user chose for each,
    /// which comes back when it no longer follows. Nothing is written in their memories.
    pub fn set_sync(&mut self, sync: &Sync) {
        let before = std::mem::replace(&mut self.sync, sync.clone());
        // Those that Rigsapp draws no longer: their own light comes after their last picture.
        self.drive();
        let changed = |key: &String| before.look_of(key) != self.sync.look_of(key);
        let keys = self.known.iter().map(|known| known.device.key.clone());
        for key in keys.filter(changed).collect::<Vec<_>>() {
            if self.sync.look_of(&key).is_some() {
                self.follow(&key);
            } else if let Some(known) = self.find(&key).filter(|known| known.connected) {
                let (device, light) = (known.device.clone(), self.own_light(&key));
                let settings = self.own_lights.remove(&key).unwrap_or_default();
                let last = self.painters.ending(&key);
                self.send_quietly(move || {
                    last.iter().for_each(wait_for);
                    light_as_before(&device, light.as_ref(), &settings)
                });
            }
        }
        // One that is away gets its own back when it returns.
        let sync = &self.sync;
        self.own_lights.retain(|key, _| sync.look_of(key).is_some());
        self.drive();
    }

    /// The devices with lights, as the light of every device sees them.
    pub fn followers(&self, look: &Look) -> Vec<Follower> {
        let follower = |known: &Known| {
            Some(Follower {
                id: known.device.key.clone(),
                name: known.device.name.clone(),
                kind: known.device.kind.and_then(kind),
                follows: light_sync::follower(look, &known.device)?,
                plays: light_sync::plays(&known.device),
                keeps_last: known.device.live.as_ref().is_some_and(|live| live.may_stay),
            })
        };
        self.known.iter().filter_map(follower).collect()
    }

    fn own_light(&self, key: &str) -> Option<Light> {
        self.choices.devices.get(key)?.light()
    }

    /// What a device's lights show now.
    fn light(&self, device: &Device) -> Option<Light> {
        let shared = self.sync.look_of(&device.key);
        match shared.and_then(|look| light_sync::on_device(&look, device)) {
            Some((light, _)) => Some(light),
            // It has its own light, and shows it by itself.
            None if keeps(device) => None,
            None => self.own_light(&device.key),
        }
    }

    /// Has a device show the light of every device, if it does. Those lit image by image are by
    /// [`Self::drive`].
    fn follow(&mut self, key: &str) {
        let Some(look) = self.sync.look_of(key) else { return };
        let Some(known) = self.find(key).filter(|known| known.connected && !keeps(&known.device)) else {
            return;
        };
        let device = known.device.clone();
        let settings: Vec<(String, OptionValue)> = light_sync::light_options(&device)
            .filter_map(|(option, ids)| {
                let (effect, _) = light_sync::effect(&look, ids)?;
                Some((option.id.clone(), OptionValue::Light(effect)))
            })
            .collect();
        if !settings.is_empty() && !self.own_lights.contains_key(key) {
            // What the user chose, or else what the device said before it followed.
            let chosen = self.choices.devices.get(key).map(|choice| &choice.settings);
            let own = light_sync::light_options(&device).map(|(option, _)| {
                let chosen = chosen.and_then(|chosen| device_settings::asked(chosen.get(&option.id)?).ok());
                (option.id.clone(), chosen.unwrap_or(option.value))
            });
            let own = own.collect();
            self.own_lights.insert(key.to_owned(), own);
        }
        let light = self.light(&device).filter(|_| !is_drawn(&device));
        if light.is_none() && settings.is_empty() {
            return;
        }
        let last = self.painters.ending(key);
        self.send_quietly(move || {
            last.iter().for_each(wait_for);
            if let Some(light) = &light {
                devices::set_light(&device, Some(light))?;
            }
            settings
                .iter()
                .try_for_each(|(id, value)| devices::set_option(&device, id, *value).map(drop))
        });
    }

    fn find(&self, key: &str) -> Option<&Known> {
        self.known.iter().find(|known| known.device.key == key)
    }

    fn details(&self, key: &str) -> ReplyBody {
        let Some(known) = self.find(key) else {
            return ReplyBody::Error {
                message: GONE.to_owned(),
            };
        };
        let choice = self.choices.devices.get(key);
        let job = |control: u16| {
            let chosen = choice.and_then(|choice| choice.controls.get(&control)).cloned();
            if !keeps(&known.device) {
                return chosen;
            }
            let (_, says) = known.device.jobs.iter().find(|(known, _)| *known == control)?;
            // An action of the library, while the button still is the key that stands for it.
            let trigger = choice.and_then(|choice| choice.triggers.get(&control)).copied();
            let is_chosen = |job: &ControlJob| {
                let action = job.press.as_ref();
                says.is_some() && action.and_then(|action| remap_of(action, trigger).ok()) == *says
            };
            chosen.filter(is_chosen).or_else(|| {
                Some(ControlJob {
                    press: Some(action_of(*says)),
                    ..ControlJob::default()
                })
            })
        };
        let mut controls: Vec<DeviceControl> = known
            .device
            .controls
            .iter()
            .map(|control| DeviceControl {
                control: control.id,
                gestures: control.gestures,
                job: job(control.id),
            })
            .collect();
        if known.device.thumb_wheel_notch.is_some() {
            controls.push(DeviceControl {
                control: THUMB_WHEEL,
                gestures: false,
                job: job(THUMB_WHEEL),
            });
        }
        let plain = |control: u16| DeviceControl {
            control,
            gestures: false,
            job: job(control),
        };
        controls.extend(game_controls(&known.device).into_iter().map(plain));
        controls.extend(known.device.remappable.iter().copied().map(plain));
        let lighting = known.device.lights.as_ref().map(|lights| DeviceLighting {
            effects: lights.kinds().iter().map(|&kind| kind_name(kind).to_owned()).collect(),
            paced: lights.is_paced(),
            keys: lights.keys.clone(),
            country: lights.country,
            light: if keeps(&known.device) {
                Some(known.device.light.as_ref().map_or(DeviceLight::Unknown, light_shown))
            } else {
                choice.and_then(|choice| choice.light.clone())
            },
        });
        // Its own lights, not the one it shows with the others.
        let own = self.own_lights.get(key).map_or(&[][..], Vec::as_slice);
        let setting = |option: &DeviceOption| {
            let mut option = option.clone();
            if let Some((_, value)) = own.iter().find(|(id, _)| *id == option.id) {
                option.value = *value;
            }
            device_settings::shown(&option)
        };
        let mut details = LogitechDetails {
            lighting,
            device: known.shown(),
            settings: known.device.options.iter().map(setting).collect(),
            controls,
            depth: (known.device.travel > 0).then(|| DeviceDepth {
                travel: known.device.travel,
                keys: known
                    .device
                    .depths
                    .iter()
                    .map(|&KeyDepth { key, press, rapid }| KeyTravel { key, press, rapid })
                    .collect(),
            }),
            keeps: keeps(&known.device),
            clicks_only: !known.device.takes_keys,
            single_keys: known.device.maker == Maker::SteelSeries && !known.device.remappable.is_empty(),
            guessed: !known.device.guessed.is_empty(),
            read_only: known.device.read_only,
            actions: known.device.can.iter().map(|job| action_of(Some(*job))).collect(),
            vendor_app: devices::running_maker_app(known.device.maker).map(str::to_owned),
            pending: false,
            not_written: self.not_written.get(key).cloned(),
        };
        for held in self.held.iter().filter(|held| held.key == key) {
            details.pending = true;
            details.show_ahead(&held.edit);
        }
        ReplyBody::Logitech(details)
    }

    /// What the devices' thread finished since the last call: the replies to send.
    pub fn take_finished(&mut self) -> Vec<Reply> {
        let mut replies = Vec::new();
        self.only_presses = true;
        while let Ok(outcome) = self.finished.try_recv() {
            self.only_presses &= matches!(outcome, Outcome::Driven(_, News::Held(_) | News::Turned(_)));
            let reply = self.finish(outcome);
            replies.extend(reply.map(|((client, id), body)| Reply { client, id, body }));
        }
        if !self.only_presses {
            self.drive();
        }
        replies
    }

    pub fn only_presses(&self) -> bool {
        self.only_presses
    }

    /// Moving lights stop while nobody can see them.
    pub fn screen_seen(&mut self, seen: bool) {
        self.drivers.screen_seen(seen);
        self.painters.screen_seen(seen);
        self.stations.screen_seen(seen);
    }

    /// For the stations whose screen shows them.
    pub fn batteries(&mut self, batteries: &[BatteryFact]) {
        self.stations.batteries(batteries);
    }

    /// Has each Corsair device driven, and those Rigsapp draws lit, as the user wants now.
    fn drive(&mut self) {
        let driven = |known: &&Known| known.device.maker == Maker::Corsair;
        let keys: Vec<&str> = (self.known.iter().filter(driven))
            .map(|known| known.device.key.as_str())
            .collect();
        self.drivers.keep(&keys);
        for known in self.known.iter().filter(driven) {
            let choice = self.choices.devices.get(&known.device.key);
            let mut wanted = choice.map(|choice| choice.wanted(known.set)).unwrap_or_default();
            wanted.light = self.light(&known.device);
            self.drivers.give(&known.device, wanted);
        }
        let lit: Vec<(&Device, Light)> = (self.known.iter())
            .filter(|known| known.connected && !known.resting)
            .filter_map(|known| Some((&known.device, self.light(&known.device)?)))
            .filter(|(device, light)| is_painted(device, light))
            .collect();
        let keys: Vec<&str> = lit.iter().map(|(device, _)| device.key.as_str()).collect();
        self.painters.keep(&keys);
        for (device, light) in lit {
            self.painters.give(device, Some(light));
        }
        // Its station is there even when the headset is off.
        self.stations.follow(self.known.iter().map(|known| &known.device));
    }

    fn driven(&mut self, key: &str, news: News) {
        let Some(known) = self.known.iter_mut().find(|known| known.device.key == key) else {
            return;
        };
        let choice = self.choices.devices.get(key);
        let job = |control: u16| {
            let chosen = choice.and_then(|choice| choice.controls.get(&control)).cloned();
            chosen.or_else(|| {
                let usage = corsair::own_media(control)?;
                Some(ControlJob {
                    press: Some(ButtonAction::Media { usage }),
                    ..ControlJob::default()
                })
            })
        };
        let mut doer = Doer {
            hands: &*self.hands,
            asked: &mut self.asked,
        };
        match news {
            News::Held(held) => {
                let before = known.held.clone();
                let jobs: BTreeMap<u16, ControlJob> = (held.iter())
                    .filter_map(|&control| Some((control, job(control)?)))
                    .collect();
                known.press(&held, |control| jobs.get(&control), &mut doer);
                let moves = |from: &[(u16, Option<ButtonAction>)], to: &[(u16, Option<ButtonAction>)], down| {
                    (from.iter())
                        .filter(|(control, _)| !to.iter().any(|(other, _)| other == control))
                        .filter_map(|(_, action)| dpi_move(action.as_ref()?, down))
                        .collect::<Vec<_>>()
                };
                let released = moves(&before, &known.held, false);
                for to in released.into_iter().chain(moves(&known.held, &before, true)) {
                    self.drivers.move_dpi(key, to);
                }
            }
            News::Turned(control) => {
                let action = job(control).and_then(|job| job.press);
                doer.tap(action.as_ref());
                if let Some(to) = action.and_then(|action| dpi_move(&action, true)) {
                    self.drivers.move_dpi(key, to);
                }
            }
            News::Said(said) => {
                log::line(format_args!(
                    "{} {}: {said}.",
                    known.device.maker.name(),
                    known.device.name
                ));
            }
            News::There(true) => {
                let place = known.device.place.clone();
                self.read_place(place, None, None);
            }
            News::There(false) => {
                let place = known.device.place.clone();
                self.lost(|known| *known == place);
            }
        }
    }

    fn finish(&mut self, outcome: Outcome) -> Option<(Client, ReplyBody)> {
        let (key, client, result) = match outcome {
            Outcome::Scanned(result) => {
                self.scanned(result);
                return None;
            }
            Outcome::Read {
                place,
                key,
                client,
                result,
            } => {
                let result = (*result).map(|device| self.read_again(&place, device));
                let was_missed = self.asked_again.contains(&place);
                self.asked_again.retain(|missed| *missed != place);
                if was_missed && result.is_err() {
                    self.lost(|known| *known == place);
                }
                if let (None, Err(error)) = (client, &result) {
                    log::line(format_args!("Logitech: a device that came back was not read: {error}."));
                }
                (key.unwrap_or_default(), Some(client?), result)
            }
            Outcome::Set {
                key,
                client,
                value,
                result,
            } => {
                self.revision += 1;
                self.no_longer_fresh(&key);
                let result = result.map(|changed| self.was_set(&key, changed, value));
                (key, client, result)
            }
            Outcome::Diverted {
                key,
                client,
                control,
                job,
                trigger,
                now,
                result,
            } => {
                self.revision += 1;
                self.no_longer_fresh(&key);
                if let Some(now) = now {
                    self.put(*now);
                }
                let result = result.map(|()| self.was_diverted(&key, control, job, trigger));
                (key, Some(client), result)
            }
            Outcome::Deepened {
                key,
                client,
                asked,
                result,
            } => {
                self.revision += 1;
                self.no_longer_fresh(&key);
                let result = result.map(|depths| self.was_deepened(&key, &asked, depths));
                (key, client, result)
            }
            Outcome::Lit {
                key,
                client,
                light,
                result,
            } => {
                self.revision += 1;
                self.no_longer_fresh(&key);
                let result = result.map(|now| self.was_lit(&key, light, now));
                (key, client, result)
            }
            Outcome::Driven(key, news) => {
                self.driven(&key, news);
                return None;
            }
            Outcome::Done(result) => {
                if let Err(error) = result {
                    log::line(format_args!("Logitech: {error}."));
                }
                return None;
            }
        };
        let Some(client) = client else {
            if let Err(error) = &result {
                log::line(format_args!("Device settings not written: {error}."));
            }
            self.written(&key, result.as_ref().copied().map_err(String::as_str));
            return None;
        };
        let body = match result {
            Ok(()) => self.details(&key),
            Err(message) => {
                log::line(format_args!("Device settings: {message}."));
                ReplyBody::Error { message }
            }
        };
        Some((client, body))
    }

    fn scanned(&mut self, result: Result<Scan, String>) {
        let scan = match result {
            Ok(scan) => scan,
            Err(error) => return log::line(format_args!("Logitech devices not looked for: {error}.")),
        };
        for unread in &scan.unread {
            log::line(format_args!("Not read, off perhaps: {unread}."));
        }
        let before = self.devices();
        let mut connected_before = Vec::new();
        for known in &mut self.known {
            if std::mem::take(&mut known.connected) {
                connected_before.push(known.device.key.clone());
            }
        }
        // The same device by its cable and behind its receiver: by the cable, read last.
        let (paired, direct): (Vec<Device>, Vec<Device>) = scan
            .devices
            .into_iter()
            .partition(|device| RECEIVER_SLOTS.contains(&device.place.device_index));
        for device in paired.into_iter().chain(direct) {
            let key = device.key.clone();
            self.put(device);
            self.follow(&key);
        }
        self.known
            .retain(|known| known.connected || scan.endpoints.contains(&known.device.place.endpoint));
        // Its endpoint is there and it is not: a lost answer, perhaps. Asked once more before it
        // is said to be asleep.
        let mut missed = Vec::new();
        for known in self.known.iter_mut().filter(|known| !known.connected) {
            if connected_before.contains(&known.device.key) {
                known.connected = true;
                missed.push(known.device.place.clone());
            } else {
                let_go(&*self.hands, &std::mem::take(&mut known.held));
            }
        }
        for place in &missed {
            self.read_place(place.clone(), None, None);
        }
        self.asked_again = missed;
        if self.devices() != before {
            self.revision += 1;
        }
    }

    /// A device answered at `place`, or none did. The clients that show it are told only if it is
    /// not as they know it: they read it again when they are, without end otherwise.
    fn read_again(&mut self, place: &Place, device: Option<Device>) {
        match device {
            Some(device) => {
                let key = device.key.clone();
                let is_known = |known: &Known| known.connected && known.device == device;
                if !self.find(&key).is_some_and(is_known) {
                    self.revision += 1;
                }
                self.put(device);
                self.follow(&key);
            }
            None => self.lost(|known| known == place),
        }
    }

    fn put(&mut self, device: Device) {
        for refused in &device.refused {
            log::line(format_args!("{}: {refused}.", device.name));
        }
        // Whoever was there is not any more.
        self.known
            .retain(|known| known.device.key == device.key || known.device.place != device.place);
        match self.known.iter_mut().find(|known| known.device.key == device.key) {
            Some(known) => {
                known.device = device;
                known.connected = true;
                known.said_at = Some(Instant::now());
                // Its lights were just given back to it.
                known.resting = false;
            }
            None => {
                let settings: Vec<&str> = device.options.iter().map(|option| option.id.as_str()).collect();
                let controls: Vec<String> = device
                    .controls
                    .iter()
                    .map(|control| format!("{:04X}", control.id))
                    .collect();
                log::line(format_args!(
                    "{} {} ({}): settings {}; buttons {}; {} others; {} G and {} M keys; {} depths; lights {}.",
                    device.maker.name(),
                    device.name,
                    device.kind.map_or_else(|| "?".to_owned(), |kind| kind.to_string()),
                    settings.join(" "),
                    controls.join(" "),
                    device.remappable.len(),
                    device.game_keys.g,
                    device.game_keys.m,
                    device.depths.len(),
                    match &device.lights {
                        Some(lights) => format!(
                            "{:?}, {} keys, country {:?}",
                            lights.kinds(),
                            lights.keys.len(),
                            lights.country
                        ),
                        None => "none of its own".to_owned(),
                    }
                ));
                self.known.push(Known::new(device));
            }
        }
    }

    fn lost(&mut self, is: impl Fn(&Place) -> bool) {
        for known in &mut self.known {
            if known.connected && is(&known.device.place) {
                known.connected = false;
                let_go(&*self.hands, &std::mem::take(&mut known.held));
                known.gesture = None;
                self.revision += 1;
            }
        }
    }

    fn was_set(&mut self, key: &str, changed: Changed, value: SettingValue) {
        let Changed { option, all, device } = changed;
        let Some(known) = self.known.iter_mut().find(|known| known.device.key == key) else {
            return;
        };
        log::line(format_args!("{}: {} {:?}.", known.device.name, option.id, option.value));
        if let Some(device) = device {
            known.device = *device;
            return;
        }
        if known.device.kind == Some(DeviceType::Headset) {
            // Nothing else moves with it: a volume being dragged asks its dongle nothing more.
            known.said_at = Some(Instant::now());
        }
        let id = option.id.clone();
        let remembered = option.is_remembered() && !keeps(&known.device);
        // What moved with it, for the settings the user chose too.
        let mut moved = Vec::new();
        if let Some(all) = all {
            let others = all.iter().filter(|other| other.id != id && go_together(&id, &other.id));
            moved.extend(others.filter_map(|other| Some((other.id.clone(), other.value.number()?))));
            known.device.options = all;
        } else if let Some(shown) = known.device.options.iter_mut().find(|shown| shown.id == id) {
            *shown = option;
        }
        if remembered {
            let name = known.device.name.clone();
            self.remember(key, &name, |choice| {
                for (id, value) in moved {
                    if let Some(chosen) = choice.settings.get_mut(&id) {
                        *chosen = SettingValue::Number(value);
                    }
                }
                choice.settings.insert(id, value);
            });
        }
    }

    fn was_deepened(&mut self, key: &str, asked: &[KeyTravel], depths: Vec<KeyDepth>) {
        let Some(known) = self.known.iter_mut().find(|known| known.device.key == key) else {
            return;
        };
        known.device.depths = depths;
        let name = known.device.name.clone();
        log::line(format_args!(
            "{name}: depth of {} keys (0: all their own).",
            asked.len()
        ));
        if keeps(&known.device) {
            return;
        }
        self.remember(key, &name, |choice| {
            if asked.is_empty() {
                choice.depths.clear();
            }
            choice
                .depths
                .extend(asked.iter().map(|one| (one.key, (one.press, one.rapid))));
        });
    }

    fn was_diverted(&mut self, key: &str, control: u16, job: Option<ControlJob>, trigger: Option<Trigger>) {
        let Some(known) = self.find(key) else { return };
        let name = known.device.name.clone();
        log::line(format_args!(
            "{name}: button {control:04X} {}.",
            if job.is_some() { "set" } else { "back to its own work" }
        ));
        let is_kept = keeps(&known.device);
        // The mouse has the rest in its memory.
        let job = job.filter(|_| !is_kept || trigger.is_some());
        let has_one = || {
            self.choices
                .devices
                .get(key)
                .is_some_and(|choice| choice.controls.contains_key(&control))
        };
        if is_kept && job.is_none() && !has_one() {
            return;
        }
        self.remember(key, &name, |choice| {
            match trigger.filter(|_| is_told_once(control)) {
                Some(trigger) => choice.triggers.insert(control, trigger),
                None => choice.triggers.remove(&control),
            };
            match job {
                Some(job) => choice.controls.insert(control, job),
                None => choice.controls.remove(&control),
            };
        });
        let left = self.choices.devices.get(key).is_some_and(Choice::has_game_keys);
        if is_game_key(control)
            && !left
            && let Some(known) = self.find(key)
        {
            let device = known.device.clone();
            self.send_quietly(move || devices::divert_game_keys(&device, None));
        }
    }

    fn was_lit(&mut self, key: &str, light: Option<DeviceLight>, now: Option<Box<Device>>) {
        let Some(known) = self.known.iter_mut().find(|known| known.device.key == key) else {
            return;
        };
        known.resting = false;
        let name = known.device.name.clone();
        log::line(format_args!(
            "{name}: light {}.",
            light.as_ref().map_or("its own", DeviceLight::kind)
        ));
        if let Some(now) = now {
            return self.put(*now);
        }
        self.remember(key, &name, |choice| choice.light = light);
    }

    fn send_quietly(&self, job: impl FnOnce() -> Result<(), rigsapp_devices::Error> + Send + 'static) {
        self.send(move || Outcome::Done(job().map_err(|error| error.to_string())));
    }

    fn remember(&mut self, key: &str, name: &str, change: impl FnOnce(&mut Choice)) {
        let choice = self.choices.devices.entry(key.to_owned()).or_default();
        name.clone_into(&mut choice.name);
        change(choice);
        if let Err(error) = (self.file.save)(&self.choices) {
            log::line(format_args!(
                "Logitech settings not saved, forgotten at the next start: {error}."
            ));
        }
    }

    /// What the battery listeners heard.
    pub fn heard(&mut self, news: Vec<LogitechNews>) {
        for one in news {
            match one {
                LogitechNews::Event(endpoint, message) => self.event(&endpoint, &message),
                LogitechNews::Back(key) => self.read_place(
                    Place {
                        endpoint: key.endpoint,
                        device_index: key.index,
                    },
                    None,
                    None,
                ),
                LogitechNews::Lost(key) => {
                    self.lost(|place| place.endpoint == key.endpoint && place.device_index == key.index);
                }
                LogitechNews::Unplugged(endpoint) => self.unplugged(&endpoint),
            }
        }
    }

    /// What was at this path (as Windows writes it) is no longer there.
    pub fn unplugged(&mut self, path: &str) {
        let is = |place: &Place| place.endpoint.eq_ignore_ascii_case(path);
        self.lost(is);
        self.known.retain(|known| !is(&known.device.place));
        self.drive();
    }

    fn event(&mut self, endpoint: &str, message: &Message) {
        let at = |known: &Known| {
            known.device.place.endpoint == endpoint && known.device.place.device_index == message.device_index()
        };
        let Some(index) = self.known.iter().position(at) else {
            return;
        };
        if let Some(event) = GameKeyEvent::decode(message, self.known[index].device.events.game_keys) {
            return self.game_key_event(index, event);
        }
        if let Some(lights) = self.known[index].device.events.lights
            && let Some(there) = user_activity(message, lights)
        {
            return self.activity(index, there);
        }
        let known = &mut self.known[index];
        let feature = Some(message.feature_index());
        let events = known.device.events;
        if feature == events.status {
            // It was turned off and on again: it wants its settings back.
            let (place, key) = (known.device.place.clone(), known.device.key.clone());
            let_go(&*self.hands, &std::mem::take(&mut known.held));
            return self.read_place(place, Some(key), None);
        }
        let jobs = self
            .choices
            .devices
            .get(&known.device.key)
            .map(|choice| &choice.controls);
        let job = |control: u16| jobs.and_then(|jobs| jobs.get(&control));
        let mut doer = Doer {
            hands: &*self.hands,
            asked: &mut self.asked,
        };
        if feature == events.thumb_wheel {
            let turn = thumb_wheel_turn(message, message.feature_index());
            if let (Some(turn), Some(job)) = (turn, job(THUMB_WHEEL)) {
                known.turn(turn, job, &mut doer);
            }
        } else if feature == events.controls {
            match ControlEvent::decode(message, message.feature_index()) {
                Some(ControlEvent::Held(held)) => known.press(&held, job, &mut doer),
                Some(ControlEvent::Moved { x, y }) => known.moved(x, y, job, &mut doer),
                None => {}
            }
        }
    }

    fn game_key_event(&mut self, index: usize, event: GameKeyEvent) {
        let known = &mut self.known[index];
        let Some(choice) = self.choices.devices.get(&known.device.key) else {
            return;
        };
        // The keys of this kind that stay held, and those of the other kinds.
        let held = known.held.iter().map(|&(control, _)| control);
        let held: Vec<u16> = match event {
            GameKeyEvent::M(down) => {
                // The lowest one held: they are pressed one at a time.
                let set = u8::try_from(down.trailing_zeros() + 1).unwrap_or(u8::MAX);
                if set > GAME_KEY_SETS || set == known.set || !choice.has_game_keys() {
                    return;
                }
                known.set = set;
                let device = known.device.clone();
                return self.send_quietly(move || devices::divert_game_keys(&device, Some(set)));
            }
            GameKeyEvent::Record(down) => held
                .filter(|&control| control != RECORD_KEY)
                .chain(down.then_some(RECORD_KEY))
                .collect(),
            GameKeyEvent::G(down) => {
                let before = std::mem::replace(&mut known.game_keys_down, down);
                let is_down = |key: u8, keys: u32| keys & (1 << (key - 1)) != 0;
                let new = (1..=32).filter(|&key| is_down(key, down) && !is_down(key, before));
                // One pressed before the set changed is still what it was.
                held.filter(|&control| game_key_of(control).is_none_or(|(_, key)| is_down(key, down)))
                    .chain(new.map(|key| game_key(known.set, key)))
                    .collect()
            }
        };
        let mut doer = Doer {
            hands: &*self.hands,
            asked: &mut self.asked,
        };
        known.press(&held, |control| choice.controls.get(&control), &mut doer);
    }

    /// Somebody touches the device again (`there`), or nobody did for a while.
    fn activity(&mut self, index: usize, there: bool) {
        let light = self.light(&self.known[index].device);
        let known = &mut self.known[index];
        // By its cable, there is no battery to spare.
        let Some(light) = light.filter(|_| known.device.place.device_index != DEVICE_INDEX_CORDED) else {
            return;
        };
        // It says each several times over.
        if known.resting != there {
            return;
        }
        known.resting = !there;
        let device = known.device.clone();
        self.send_quietly(move || devices::rest_lights(&device, there.then_some(&light)));
    }

    /// Lets go of what is held and gives every button back to its device. The devices' thread
    /// has stopped: this talks to them itself.
    pub fn shutdown(&mut self) {
        self.drivers.stop_all();
        self.painters.stop_all();
        self.stations.stop_all();
        for known in self.known.iter().filter(|known| known.connected) {
            let_go(&*self.hands, &known.held);
            let key = &known.device.key;
            if self.sync.look_of(key).is_some() {
                let settings = self.own_lights.get(key).map_or(&[][..], Vec::as_slice);
                if let Err(error) = light_as_before(&known.device, self.own_light(key).as_ref(), settings) {
                    log::line(format_args!(
                        "{}: its own light is not back: {error}.",
                        known.device.name
                    ));
                }
            }
            let Some(choice) = self.choices.devices.get(&known.device.key) else {
                continue;
            };
            if let Err(error) = devices::release(&known.device, &choice.wanted(known.set)) {
                log::line(format_args!(
                    "Logitech: the buttons of the {} do nothing until it is turned off and on: {error}.",
                    known.device.name
                ));
            }
        }
    }
}

/// What carries out the work of a button.
struct Doer<'a> {
    hands: &'a dyn Hands,
    asked: &'a mut Vec<String>,
}

impl Doer<'_> {
    fn press(&mut self, action: &ButtonAction) {
        match action {
            ButtonAction::Pc { name } => self.asked.push(name.clone()),
            other => send(self.hands, &strokes_of(other, true)),
        }
    }

    fn tap(&mut self, action: Option<&ButtonAction>) {
        if let Some(action) = action {
            self.press(action);
            send(self.hands, &strokes_of(action, false));
        }
    }
}

fn send(hands: &dyn Hands, strokes: &[Stroke]) {
    if strokes.is_empty() {
        return;
    }
    if let Err(error) = hands.send(strokes) {
        log::line(format_args!("Logitech: a button did nothing: {error}."));
    }
}

fn let_go(hands: &dyn Hands, held: &[(u16, Option<ButtonAction>)]) {
    for action in held.iter().filter_map(|(_, action)| action.as_ref()) {
        send(hands, &strokes_of(action, false));
    }
}

impl Known {
    /// `held`: every control held now.
    fn press<'a>(&mut self, held: &[u16], job: impl Fn(u16) -> Option<&'a ControlJob>, doer: &mut Doer) {
        let (still, released): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|(control, _)| held.contains(control));
        self.held = still;
        for (control, action) in released {
            if let Some(gesture) = self.gesture.take_if(|gesture| gesture.control == control) {
                // It did not go anywhere: a plain press.
                if !gesture.done {
                    doer.tap(job(control).and_then(|job| job.press.as_ref()));
                }
            }
            let_go(doer.hands, &[(control, action)]);
        }
        for &control in held {
            if self.held.iter().any(|&(known, _)| known == control) {
                continue;
            }
            let Some(job) = job(control) else { continue };
            // With gestures, what a press does is known when the button is let go.
            let now = if job.has_gestures() {
                self.gesture = Some(Gesture {
                    control,
                    ..Gesture::default()
                });
                None
            } else {
                job.press.clone()
            };
            if let Some(action) = &now {
                doer.press(action);
            }
            self.held.push((control, now));
        }
    }

    fn moved<'a>(&mut self, x: i16, y: i16, job: impl Fn(u16) -> Option<&'a ControlJob>, doer: &mut Doer) {
        let Some(gesture) = self.gesture.as_mut().filter(|gesture| !gesture.done) else {
            return;
        };
        gesture.x += i32::from(x);
        gesture.y += i32::from(y);
        if gesture.x.abs().max(gesture.y.abs()) < GESTURE {
            return;
        }
        gesture.done = true;
        let action = job(gesture.control).and_then(|job| {
            let (toward, back) = if gesture.x.abs() > gesture.y.abs() {
                (&job.right, &job.left)
            } else {
                (&job.down, &job.up)
            };
            let forward = if gesture.x.abs() > gesture.y.abs() {
                gesture.x > 0
            } else {
                gesture.y > 0
            };
            if forward { toward } else { back }.as_ref()
        });
        doer.tap(action);
    }

    fn turn(&mut self, turn: i16, job: &ControlJob, doer: &mut Doer) {
        let turn = i32::from(turn);
        // Turned back: what was left of the last notch does not count against it.
        if self.turned.signum() == -turn.signum() {
            self.turned = 0;
        }
        self.turned += turn;
        let notch = i32::from(self.device.thumb_wheel_notch.unwrap_or(1)).max(1);
        let action = if turn > 0 { &job.right } else { &job.left };
        for _ in 0..(self.turned / notch).abs() {
            doer.tap(action.as_ref());
        }
        self.turned %= notch;
    }
}

/// What this action does to the DPI of a Corsair mouse, pressed (`down`) or let go.
fn dpi_move(action: &ButtonAction, down: bool) -> Option<DpiMove> {
    let ButtonAction::Special { name } = action else {
        return None;
    };
    match name.as_str() {
        "dpi-shift" => Some(DpiMove::Sniper(down)),
        "dpi-cycle" if down => Some(DpiMove::Next),
        "dpi-up" if down => Some(DpiMove::Up),
        "dpi-down" if down => Some(DpiMove::Down),
        _ => None,
    }
}

/// What pressing (`down`) or letting go of an action is for Windows; nothing for an action of the
/// library, which the tray does.
fn strokes_of(action: &ButtonAction, down: bool) -> Vec<Stroke> {
    let steps: Vec<Step> = match *action {
        ButtonAction::Key { usage, modifiers } => (0..8)
            .filter(|bit| modifiers & (1 << bit) != 0)
            .map(|bit| 0xE0 + bit)
            .filter(|&modifier| modifier != usage)
            .chain([usage])
            .map(|usage| Step::Key { usage, down })
            .collect(),
        ButtonAction::Media { usage } => vec![Step::Media { usage, down }],
        ButtonAction::Mouse { buttons } => (0..5)
            .filter(|bit| buttons & (1 << bit) != 0)
            .map(|bit| Step::Button { button: bit + 1, down })
            .collect(),
        _ => Vec::new(),
    };
    let mut strokes: Vec<Stroke> = steps.into_iter().filter_map(strokes::of).collect();
    if !down {
        strokes.reverse();
    }
    strokes
}

/// The keys of a gaming keyboard that tell their presses, one per set for the G keys.
fn game_controls(device: &Device) -> Vec<u16> {
    let keys = device.game_keys;
    (1..=keys.m.clamp(1, GAME_KEY_SETS))
        .flat_map(|set| (1..=keys.g).map(move |key| game_key(set, key)))
        .chain(keys.record.then_some(RECORD_KEY))
        .collect()
}

/// The key that stands for an action of the library.
fn trigger_of(action: &ButtonAction, library: &Library) -> Option<Trigger> {
    let ButtonAction::Pc { name } = action else { return None };
    let known = library.actions.iter().find(|action| action.name == *name)?;
    Some(known.trigger)
}

fn is_key(action: &ButtonAction) -> bool {
    matches!(
        action,
        ButtonAction::Key { .. } | ButtonAction::Media { .. } | ButtonAction::Pc { .. }
    )
}

fn check_job(device: &Device, control: u16, job: Option<&ControlJob>, library: &Library) -> Result<(), String> {
    let known = device.controls.iter().find(|known| known.id == control);
    let wheel = control == THUMB_WHEEL && device.thumb_wheel_notch.is_some();
    if device.remappable.contains(&control) {
        // The rest is what the device accepts.
        return match job {
            Some(job) if !device.takes_keys && job.actions().any(is_key) => {
                Err("this mouse's buttons can only click or change the DPI".to_owned())
            }
            Some(job) if job.has_gestures() => Err("this button cannot follow the moves of the mouse".to_owned()),
            _ => Ok(()),
        };
    }
    if known.is_none() && !wheel && !game_controls(device).contains(&control) {
        return Err(format!("the {} has no button {control:04X} to change", device.name));
    }
    let Some(job) = job else { return Ok(()) };
    if job.has_gestures() && !wheel && !known.is_some_and(|known| known.gestures) {
        return Err("this button cannot follow the moves of the mouse".to_owned());
    }
    if wheel && (job.press.is_some() || job.up.is_some() || job.down.is_some()) {
        return Err("the wheel under the thumb only turns to the front and to the back".to_owned());
    }
    for action in job.actions() {
        match action {
            ButtonAction::Disabled => {}
            special
                if device.maker == Maker::Corsair
                    && device.options.iter().any(|option| option.id == "dpi")
                    && dpi_move(special, true).is_some() => {}
            ButtonAction::Pc { name } => {
                if !library.actions.iter().any(|action| action.name == *name) {
                    return Err(format!("there is no action \"{name}\""));
                }
            }
            other if strokes_of(other, true).is_empty() => {
                return Err("this device's buttons cannot do that".to_owned());
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
