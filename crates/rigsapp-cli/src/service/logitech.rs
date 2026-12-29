//! `rigsapp-cli service logitech …`: the settings and the buttons of a Logitech, Razer, Corsair,
//! SteelSeries or HyperX device, of a small maker's mouse or keyboard, whatever its model, through the service, as the interface shows them.

use std::collections::BTreeMap;
use std::error::Error;
use std::time::{Duration, Instant};

use rigsapp_hid::hid_usage;
use rigsapp_ipc::logitech::{
    CORSAIR_BUTTONS, CORSAIR_KEYS, ControlJob, DeviceDepth, DeviceLight, DeviceLighting, DeviceSetting, HYPERSHIFT,
    KEPT_FN_KEYS, KEPT_KEYS, KEPT_KNOB_LEFT, KEPT_KNOB_RIGHT, KeyTravel, LogitechDetails, LogitechDevice, LogitechEdit,
    RAZER_HYPERSHIFT, RAZER_KEYS, RECORD_KEY, SMALL_BUTTONS, STEELSERIES_BUTTONS, SettingKind, SettingValue,
    THUMB_WHEEL, WHEEL_MODE, game_key, game_key_of, key_usage,
};
use rigsapp_ipc::{ButtonAction, Client, Event, LightingEffect, ReplyBody, RequestBody};

use super::mouse::{action_text, button_action, effect_text};
use super::{connect, current_state, unexpected};
use crate::device::print_field;
use crate::{CliResult, usage_error};

/// Reading a device behind a receiver takes about a hundred requests; one asleep, two seconds.
const READ_TIME: Duration = Duration::from_secs(30);

/// `service logitech [--on <n>] [set <setting> <value> | button <n|wheel|G1|M2-G1|MR> [press|up|
/// down|left|right] <action>|own | light <light> | light keys <key,key…> <RRGGBB> |
/// depth <key,key…|all> <mm> [<rapid mm>] | depth own]`.
pub fn run(args: &[&str]) -> CliResult {
    let (chosen, words) = match args {
        ["--on", number, rest @ ..] => {
            let number: usize = number
                .parse()
                .map_err(|_| "--on takes a number of `service logitech`")?;
            (Some(number), rest)
        }
        _ => (None, args),
    };
    let mut client = connect()?;
    let devices = current_state(&mut client)?.logitech;
    let Some(device) = pick(&devices, chosen)? else {
        for (index, device) in devices.iter().enumerate() {
            print_field(&format!("{}", index + 1), describe(device));
        }
        return Ok(());
    };
    let key = device.key.clone();
    let edit = match words {
        [] => {
            let request = RequestBody::Logitech { key };
            print_details(&details(&mut client, request)?);
            return Ok(());
        }
        ["set", setting, value @ ..] if !value.is_empty() => LogitechEdit::Setting {
            setting: (*setting).to_owned(),
            value: setting_value(value)?,
        },
        ["button", control, job @ ..] if !job.is_empty() => {
            let control = parse_control(control)?;
            let request = RequestBody::Logitech { key: key.clone() };
            let now = details(&mut client, request)?;
            let known = now.controls.into_iter().find(|known| known.control == control);
            let before = known.and_then(|known| known.job).unwrap_or_default();
            LogitechEdit::Control {
                control,
                job: new_job(before, job)?,
            }
        }
        ["light", "keys", keys, colour] => {
            let request = RequestBody::Logitech { key: key.clone() };
            let now = details(&mut client, request)?.lighting;
            let lighting = now.ok_or("this device has no light of this kind")?;
            LogitechEdit::Lighting {
                light: Some(painted(&lighting, keys, colour)?),
            }
        }
        ["light", light @ ..] => LogitechEdit::Lighting {
            light: new_light(light)?,
        },
        ["depth", "own"] => LogitechEdit::Depth { keys: Vec::new() },
        ["depth", keys, press, rapid @ ..] if rapid.len() < 2 => {
            let request = RequestBody::Logitech { key: key.clone() };
            let now = details(&mut client, request)?.depth;
            let depth = now.ok_or("the keys of this device always act at the same depth")?;
            LogitechEdit::Depth {
                keys: new_depths(&depth, keys, press, rapid.first().copied())?,
            }
        }
        _ => return Err(usage_error()),
    };
    client.request(RequestBody::Subscribe { meters: false })?;
    let mut now = details(&mut client, RequestBody::EditLogitech { key: key.clone(), edit })?;
    // A device that keeps everything is written a second after the last change.
    let deadline = Instant::now() + READ_TIME;
    while now.pending {
        let left = deadline.saturating_duration_since(Instant::now());
        match client.next_event(Some(left))? {
            Some(Event::State(_)) => now = details(&mut client, RequestBody::Logitech { key: key.clone() })?,
            Some(_) => {}
            None => return Err("the service did not write the change in time (see service.log)".into()),
        }
    }
    print_details(&now);
    match now.not_written {
        Some(error) => Err(format!("the change was not written to the device: {error}").into()),
        None => Ok(()),
    }
}

/// The device meant; `None`: several, to be listed.
fn pick(devices: &[LogitechDevice], chosen: Option<usize>) -> Result<Option<&LogitechDevice>, Box<dyn Error>> {
    match (devices, chosen) {
        ([], _) => {
            Err("no Logitech, Razer, Corsair, SteelSeries or HyperX device, nor small maker's mouse or keyboard, with such settings is connected".into())
        }
        ([only], None) => Ok(Some(only)),
        (_, None) => Ok(None),
        (_, Some(number)) => number
            .checked_sub(1)
            .and_then(|index| devices.get(index))
            .map(Some)
            .ok_or_else(|| format!("there are {} devices: --on 1 to {0}", devices.len()).into()),
    }
}

fn details(client: &mut Client, request: RequestBody) -> Result<LogitechDetails, Box<dyn Error>> {
    match client.request_waiting(request, READ_TIME)? {
        ReplyBody::Logitech(details) => Ok(details),
        ReplyBody::Error { message } => Err(message.into()),
        other => Err(unexpected(&other)),
    }
}

fn setting_value(words: &[&str]) -> Result<SettingValue, Box<dyn Error>> {
    Ok(match words {
        ["on"] => SettingValue::Number(1),
        ["off"] => SettingValue::Number(0),
        ["light", "off"] => SettingValue::Light(LightingEffect::Off),
        ["light", color] => SettingValue::Light(LightingEffect::Fixed {
            color: color.to_ascii_uppercase(),
        }),
        [number] => SettingValue::Number(number.parse().map_err(|_| "a setting takes on, off or a number")?),
        _ => return Err(usage_error()),
    })
}

fn parse_control(text: &str) -> Result<u16, String> {
    if text.eq_ignore_ascii_case("wheel") {
        return Ok(THUMB_WHEEL);
    }
    if text.eq_ignore_ascii_case("MR") {
        return Ok(RECORD_KEY);
    }
    let upper = text.to_ascii_uppercase();
    let (set, key) = upper.split_once('-').unwrap_or(("M1", &upper));
    if let Some(key) = key.strip_prefix('G') {
        let number = |text: Option<&str>| text.and_then(|text| text.parse::<u8>().ok());
        if let (Some(set), Some(key)) = (number(set.strip_prefix('M')), number(Some(key))) {
            let control = game_key(set.min(15), key);
            if game_key_of(control).is_some() {
                return Ok(control);
            }
        }
    }
    u16::from_str_radix(text.trim_start_matches("0x"), 16)
        .map_err(|_| "a button is \"wheel\", G1, M2-G1, MR or its number, as `service logitech` lists them".to_owned())
}

/// The work of a button once `words` changed it; `None`: its own.
fn new_job(mut job: ControlJob, words: &[&str]) -> Result<Option<ControlJob>, Box<dyn Error>> {
    if words == ["own"] {
        return Ok(None);
    }
    let (place, action) = match words {
        ["press", rest @ ..] => (&mut job.press, rest),
        ["up", rest @ ..] => (&mut job.up, rest),
        ["down", rest @ ..] => (&mut job.down, rest),
        ["left", rest @ ..] => (&mut job.left, rest),
        ["right", rest @ ..] => (&mut job.right, rest),
        rest => (&mut job.press, rest),
    };
    *place = match action {
        ["none"] => None,
        [name] if [HYPERSHIFT, WHEEL_MODE].contains(name) => Some(ButtonAction::Special {
            name: (*name).to_owned(),
        }),
        words => Some(button_action(words)?),
    };
    Ok((!job.is_empty()).then_some(job))
}

fn describe(device: &LogitechDevice) -> String {
    let kind = device.kind.as_deref().unwrap_or("device");
    let asleep = if device.connected { "" } else { ", asleep" };
    let base = device
        .base
        .as_ref()
        .map_or_else(String::new, |base| format!(", --device {base} for its profiles"));
    format!("{} {} ({kind}{asleep}{base})", device.maker, device.name)
}

fn print_details(details: &LogitechDetails) {
    print_field("Device", describe(&details.device));
    if let Some(app) = &details.vendor_app {
        print_field("Note", format!("{app} runs, and may set it back its own way"));
    }
    if details.guessed {
        print_field(
            "Note",
            "it does not say all its settings: those never chosen here are shown as on a new one",
        );
    }
    print_settings(&details.settings);
    if let Some(lighting) = &details.lighting {
        print_lighting(lighting);
    }
    if let Some(depth) = &details.depth {
        print_depth(depth);
    }
    // Once one of the G keys has a job, the others do nothing.
    let told = details
        .controls
        .iter()
        .any(|control| game_key_of(control.control).is_some() && control.job.is_some());
    for control in &details.controls {
        let label = match (control.control, game_key_of(control.control)) {
            (THUMB_WHEEL, _) => "Button wheel".to_owned(),
            (RECORD_KEY, _) => "Key MR".to_owned(),
            (_, Some((set, key))) => format!("Key M{set}-G{key}"),
            // A hundred keys: only those that were changed.
            (CORSAIR_BUTTONS..CORSAIR_KEYS, None) => format!("Button {:04X}", control.control),
            (button @ STEELSERIES_BUTTONS.., None) => format!("Button {button:04X}"),
            (KEPT_KEYS.., None) if control.job.is_none() => continue,
            (key @ KEPT_KEYS.., None) => {
                let layer = if key < KEPT_FN_KEYS { "" } else { "Fn + " };
                let name = match key as u8 {
                    KEPT_KNOB_LEFT => "knob to the left".to_owned(),
                    KEPT_KNOB_RIGHT => "knob to the right".to_owned(),
                    key => key_name(key),
                };
                format!("Key {key:04X} {layer}{name}")
            }
            (button @ SMALL_BUTTONS.., None) => format!("Button {button:04X}"),
            (RAZER_KEYS.., None) if control.job.is_none() => continue,
            (key @ CORSAIR_KEYS.., None) => format!("Key {key:04X} {}", key_name((key - CORSAIR_KEYS) as u8)),
            (key @ RAZER_KEYS.., None) => format!("Key {key:04X} {}", key_name((key - RAZER_KEYS) as u8)),
            (other @ RAZER_HYPERSHIFT.., None) => format!("Button {other:04X} (Hypershift)"),
            (other, None) => format!("Button {other:04X}"),
        };
        let nothing = if game_key_of(control.control).is_some() && told {
            "nothing"
        } else {
            "its own work"
        };
        let text = control.job.as_ref().map_or_else(|| nothing.to_owned(), job_text);
        println!("{label:<26}{text}");
    }
}

/// `off`, `own`, `fixed <RRGGBB>`, `breathing <RRGGBB> [<ms>]`, `cycle [<ms>]`, `wave [<ms>
/// [<way>]]`, `ripple <RRGGBB>`, `reactive <RRGGBB>` or `starlight <RRGGBB>`.
fn new_light(words: &[&str]) -> Result<Option<DeviceLight>, Box<dyn Error>> {
    let period = |word: Option<&&str>| match word {
        None => Ok(5000),
        Some(text) => text
            .parse::<u16>()
            .map_err(|_| "the time of a turn is in milliseconds, 1000 to 20000"),
    };
    let brightness = 100;
    Ok(Some(match words {
        ["own"] => return Ok(None),
        ["off"] => DeviceLight::Off,
        ["fixed", color] => DeviceLight::Fixed {
            color: color.to_ascii_uppercase(),
            keys: BTreeMap::new(),
        },
        ["breathing", color, rest @ ..] if rest.len() < 2 => DeviceLight::Breathing {
            color: color.to_ascii_uppercase(),
            period_ms: period(rest.first())?,
            brightness,
        },
        ["cycle", rest @ ..] if rest.len() < 2 => DeviceLight::Cycle {
            period_ms: period(rest.first())?,
            brightness,
        },
        ["wave", rest @ ..] if rest.len() < 3 => DeviceLight::Wave {
            period_ms: period(rest.first())?,
            brightness,
            direction: (*rest.get(1).unwrap_or(&"right")).to_owned(),
        },
        ["reactive", color] => DeviceLight::Reactive {
            color: color.to_ascii_uppercase(),
        },
        ["starlight", color] => DeviceLight::Starlight {
            color: color.to_ascii_uppercase(),
        },
        ["ripple", color] => DeviceLight::Ripple {
            color: color.to_ascii_uppercase(),
        },
        _ => return Err(usage_error()),
    }))
}

/// The light with some keys in `colour`; the others keep theirs (unlit when the keyboard showed
/// something else).
fn painted(lighting: &DeviceLighting, keys: &str, colour: &str) -> Result<DeviceLight, Box<dyn Error>> {
    let mut light = match &lighting.light {
        Some(light @ DeviceLight::Fixed { .. }) => light.clone(),
        _ => DeviceLight::Fixed {
            color: "000000".to_owned(),
            keys: BTreeMap::new(),
        },
    };
    light.paint(&keys_named(keys, &lighting.keys)?, &colour.to_ascii_uppercase());
    Ok(light)
}

/// Keys written `a,f1,#200`, among those of a device.
fn keys_named(names: &str, among: &[u8]) -> Result<Vec<u8>, String> {
    let named = |name: &str| {
        let usage = hid_usage::keyboard_usage(name);
        let known = among.iter().find(|&&key| {
            usage.is_some_and(|usage| key_usage(key) == Some(usage)) || name.strip_prefix('#') == Some(&key.to_string())
        });
        known
            .copied()
            .ok_or_else(|| format!("no such key \"{name}\": a name such as a or f1, or #<number>"))
    };
    names.split(',').map(named).collect()
}

fn key_name(key: u8) -> String {
    let name = key_usage(key).and_then(hid_usage::keyboard_name);
    name.map_or_else(|| format!("#{key}"), str::to_owned)
}

fn new_depths(depth: &DeviceDepth, keys: &str, press: &str, rapid: Option<&str>) -> Result<Vec<KeyTravel>, String> {
    let tenths = |text: &str| match text.replace(',', ".").parse::<f32>() {
        Ok(depth) if (0.0..=10.0).contains(&depth) => Ok((depth * 10.0).round() as u8),
        _ => Err(format!("\"{text}\" is not a depth in millimetres, such as 1.5")),
    };
    let (press, rapid) = (tenths(press)?, rapid.map_or(Ok(0), tenths)?);
    let all: Vec<u8> = depth.keys.iter().map(|one| one.key).collect();
    let keys = if keys == "all" { all } else { keys_named(keys, &all)? };
    Ok(keys.into_iter().map(|key| KeyTravel { key, press, rapid }).collect())
}

/// The keys by depth: most have the same.
fn print_depth(depth: &DeviceDepth) {
    let mut by_depth: BTreeMap<(u8, u8), Vec<String>> = BTreeMap::new();
    for one in &depth.keys {
        by_depth
            .entry((one.press, one.rapid))
            .or_default()
            .push(key_name(one.key));
    }
    for ((press, rapid), keys) in by_depth {
        let rapid = if rapid == 0 {
            String::new()
        } else {
            format!(", rapid trigger {:.1} mm", f32::from(rapid) / 10.0)
        };
        let depth = f32::from(press) / 10.0;
        println!("{:<26}{depth:.1} mm{rapid}: {}", "Depth", keys.join(","));
    }
}

fn print_lighting(lighting: &DeviceLighting) {
    let shown = match &lighting.light {
        None => "its own".to_owned(),
        Some(DeviceLight::Fixed { color, keys }) => {
            let own: usize = keys.values().map(Vec::len).sum();
            format!("fixed {color}, {own} keys in another colour")
        }
        Some(light) => light.kind().to_owned(),
    };
    println!("{:<26}{shown} (of own, {})", "Light", lighting.effects.join(", "));
    if !lighting.keys.is_empty() {
        let keys: Vec<String> = lighting.keys.iter().map(|&key| key_name(key)).collect();
        println!("{:<26}{}", "Lit keys", keys.join(","));
    }
}

pub fn print_settings(settings: &[DeviceSetting]) {
    for setting in settings {
        println!("{:<26}{}", setting.setting, setting_text(&setting.kind));
    }
}

fn setting_text(kind: &SettingKind) -> String {
    match kind {
        SettingKind::Switch { on } => if *on { "on" } else { "off" }.to_owned(),
        SettingKind::Choice { values, value } => {
            let values: Vec<String> = values.iter().map(ToString::to_string).collect();
            format!("{value} (of {})", values.join(", "))
        }
        SettingKind::Range { min, max, step, value } => format!("{value} ({min} to {max} by {step})"),
        SettingKind::Light { effects, effect } => format!("{} (of {})", effect_text(effect), effects.join(", ")),
        SettingKind::Unknown => "not understood by this rigsapp-cli".to_owned(),
    }
}

fn job_text(job: &ControlJob) -> String {
    let part = |name: &str, action: &Option<ButtonAction>| {
        action.as_ref().map(|action| format!("{name}: {}", action_text(action)))
    };
    [
        part("press", &job.press),
        part("up", &job.up),
        part("down", &job.down),
        part("left", &job.left),
        part("right", &job.right),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}
