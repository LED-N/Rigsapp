use std::error::Error;
use std::time::{Duration, Instant};

use rigsapp_hid::logitech_hidpp20::format_rate;
use rigsapp_hid::logitech_hidpp20::onboard::{ButtonBinding, KeyModifiers, MouseButtons, SpecialAction};
use rigsapp_ipc::{
    ButtonAction, Client, Event, LightingEffect, MouseDetails, MouseEdit, MouseSleep, MouseTuning, ReplyBody,
    RequestBody,
};

use super::logitech::print_settings;
use super::{connect, current_state, done, unexpected};
use crate::buttons::parse_action;
use crate::device::print_field;
use crate::{CliResult, usage_error};

/// How long reading a mouse may take: about a hundred requests, plus its factory profiles the
/// first time.
const READ_TIME: Duration = Duration::from_secs(30);
/// How long the service may take to write a change: a second after it, then the write.
const WRITE_TIME: Duration = Duration::from_secs(10);

/// `service mouse [--onboard <n>] [dpi <slot> <dpi> | button <button> <action> [--shift] | name
/// <name> | set <setting> <value> | snapping on|off | sleep <s> <s> | mark | undo]`.
pub fn run(args: &[&str], device: Option<&str>) -> CliResult {
    let mut profile = None;
    let mut g_shift = false;
    let mut words = Vec::new();
    let mut args = args.iter();
    while let Some(&arg) = args.next() {
        match arg {
            "--shift" => g_shift = true,
            "--onboard" => {
                let number: u8 = args
                    .next()
                    .ok_or_else(usage_error)?
                    .parse()
                    .map_err(|_| "--onboard takes a profile number")?;
                profile = Some(number);
            }
            word => words.push(word),
        }
    }
    let mut client = connect()?;
    let device = match device {
        Some(device) => device.to_owned(),
        None => current_state(&mut client)?
            .devices
            .into_iter()
            .find(|device| device.kind == "mouse")
            .map(|device| device.id)
            .ok_or("no mouse of Rigsapp's device base is plugged in")?,
    };
    let details = read(&mut client, &device, profile)?;
    let edit = match words.as_slice() {
        [] => {
            print_details(&details);
            return Ok(());
        }
        ["mark"] => {
            done(client.request(RequestBody::MarkMouse { device })?)?;
            println!("\"Undo\" now goes back to the mouse's profiles as they are.");
            return Ok(());
        }
        ["undo"] => {
            let request = RequestBody::UndoMouseChanges {
                device: device.clone(),
                profile: Some(details.profile),
            };
            return change(&mut client, &device, details.profile, request);
        }
        ["dpi", slot, dpi] => {
            let slot: u8 = slot.parse().map_err(|_| "the slot is a number from 1 to 5")?;
            MouseEdit::Dpi {
                slot: slot.checked_sub(1).ok_or("the slot is a number from 1 to 5")?,
                dpi: dpi.parse().map_err(|_| "the DPI is a number")?,
            }
        }
        ["button", button, "factory"] => MouseEdit::ButtonFactory {
            button: (*button).to_owned(),
            g_shift,
        },
        ["button", button, action @ ..] if !action.is_empty() => MouseEdit::Button {
            button: (*button).to_owned(),
            g_shift,
            action: button_action(action)?,
        },
        ["set", setting, value] => MouseEdit::Setting {
            setting: (*setting).to_owned(),
            value: match *value {
                "on" => 1,
                "off" => 0,
                number => number.parse().map_err(|_| "a setting takes on, off or a number")?,
            },
        },
        ["name", name] => MouseEdit::ProfileName {
            name: (*name).to_owned(),
        },
        ["snapping", state] => MouseEdit::AngleSnapping {
            on: super::switch(state)?,
        },
        ["sleep", save_power, switch_off] => {
            let seconds = |text: &str| text.parse().map_err(|_| "the delays are in seconds");
            MouseEdit::Sleep(MouseSleep {
                save_power_s: seconds(save_power)?,
                switch_off_s: seconds(switch_off)?,
            })
        }
        _ => return Err(usage_error()),
    };
    let request = RequestBody::EditMouse {
        device: device.clone(),
        profile: Some(details.profile),
        ram: false,
        edit,
    };
    change(&mut client, &device, details.profile, request)
}

/// The words of `button set`, and `macro <name>` or `pc <name>` of the user's library.
pub fn button_action(words: &[&str]) -> Result<ButtonAction, String> {
    Ok(match words {
        ["macro", name] => ButtonAction::Macro {
            name: Some((*name).to_owned()),
        },
        ["pc", name] => ButtonAction::Pc {
            name: (*name).to_owned(),
        },
        [name] if SpecialAction::from_name(name).is_some() => ButtonAction::Special {
            name: name.to_ascii_lowercase(),
        },
        _ => match parse_action(words)? {
            ButtonBinding::Mouse(buttons) => ButtonAction::Mouse { buttons: buttons.0 },
            ButtonBinding::Key { modifiers, usage } => ButtonAction::Key {
                usage,
                modifiers: modifiers.0,
            },
            ButtonBinding::Consumer(usage) => ButtonAction::Media { usage },
            _ => ButtonAction::Disabled,
        },
    })
}

fn read(client: &mut Client, device: &str, profile: Option<u8>) -> Result<MouseDetails, Box<dyn Error>> {
    let request = RequestBody::Mouse {
        device: device.to_owned(),
        profile,
    };
    mouse_details(client.request_waiting(request, READ_TIME)?)
}

fn mouse_details(reply: ReplyBody) -> Result<MouseDetails, Box<dyn Error>> {
    match reply {
        ReplyBody::Mouse(details) => Ok(details),
        ReplyBody::Error { message } => Err(message.into()),
        other => Err(unexpected(&other)),
    }
}

/// Sends a change, shows the page as the service answers it, then waits for the write (the
/// service's mouse revision changes once it is done).
fn change(client: &mut Client, device: &str, profile: u8, request: RequestBody) -> CliResult {
    let before = current_state(client)?.mouse_revision;
    client.request(RequestBody::Subscribe { meters: false })?;
    // A macro goes in the mouse's memory before the answer.
    let at_once = matches!(
        &request,
        RequestBody::EditMouse {
            edit: MouseEdit::Button {
                action: ButtonAction::Macro { .. },
                ..
            },
            ..
        }
    );
    let details = mouse_details(client.request_waiting(request, READ_TIME)?)?;
    if at_once {
        print_details(&details);
        return Ok(());
    }
    if !details.pending {
        println!("The mouse already has this: nothing to write.");
        return Ok(());
    }
    println!("Changed; the service writes it to the mouse a second after the last change.");
    let deadline = Instant::now() + WRITE_TIME;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match client.next_event(Some(left))? {
            Some(Event::State(state)) if state.mouse_revision != before => {
                let details = read(client, device, Some(profile))?;
                if !details.pending {
                    print_details(&details);
                    return match details.not_written {
                        // The page shows the mouse as it is: without the change.
                        Some(error) => Err(format!("the change was not written to the mouse: {error}").into()),
                        None => Ok(()),
                    };
                }
            }
            Some(_) => {}
            None => {
                return Err("the service did not write the change in time (its log, service.log, says why)".into());
            }
        }
    }
}

fn print_details(details: &MouseDetails) {
    let mode = if details.onboard {
        "runs on its onboard profiles"
    } else {
        "driven by a program (G HUB?): its onboard profiles are not used"
    };
    print_field("Mouse", format!("{} ({}), {mode}", details.name, details.device));
    let profiles: Vec<String> = details
        .profiles
        .iter()
        .map(|profile| {
            let mut tags = Vec::new();
            if profile.active {
                tags.push("active");
            }
            tags.push(if profile.enabled { "enabled" } else { "disabled" });
            if !profile.valid {
                tags.push("empty or damaged");
            }
            format!("{} ({})", profile.number, tags.join(", "))
        })
        .collect();
    print_field("Profiles", profiles.join(", "));
    print_field("Profile", details.profile);
    let slots: Vec<String> = details
        .dpi_slots
        .iter()
        .enumerate()
        .map(|(slot, dpi)| {
            let dpi = dpi.map_or_else(|| "-".to_owned(), |dpi| dpi.to_string());
            if details.dpi_slot_in_use.map(usize::from) == Some(slot) {
                format!("[{dpi}]")
            } else {
                dpi
            }
        })
        .collect();
    let mut dpi = format!("{} (default: slot {}", slots.join(", "), details.default_dpi_slot + 1);
    if let Some(shift) = details.shift_dpi_slot {
        dpi.push_str(&format!(", DPI shift: slot {}", shift + 1));
    }
    dpi.push(')');
    print_field("DPI", dpi);
    if let Some(in_use) = details.dpi_in_use {
        print_field("DPI in use", in_use);
    }
    match &details.tuning {
        Some(tuning) => print_tuning(tuning),
        None => print_field("Report rate", format_rate(details.report_interval_ms)),
    }
    if let Some(on) = details.angle_snapping {
        print_field("Snapping", if on { "on" } else { "off" });
    }
    if let Some(sleep) = details.sleep {
        print_field(
            "Left alone",
            format!(
                "saves power after {} s, switches off after {} s",
                sleep.save_power_s, sleep.switch_off_s
            ),
        );
    }
    print_settings(&details.settings);
    if details.untested {
        print_field("Note", "nobody has tried Rigsapp with this model yet");
    }
    // Wider than `print_field`'s labels: "Button tilt-right".
    for zone in &details.zones {
        println!("{:<18}{}", format!("Lighting {}", zone.zone), effect_text(&zone.effect));
    }
    for button in &details.buttons {
        let mut text = action_text(&button.action);
        if let Some(shift) = &button.g_shift_action {
            text.push_str(&format!(" (G-shift: {})", action_text(shift)));
        }
        println!("{:<18}{text}", format!("Button {}", button.button));
    }
    if details.pending {
        print_field("Pending", "changes not written yet");
    }
}

fn print_tuning(tuning: &MouseTuning) {
    let on = |on: bool| if on { "on" } else { "off" };
    print_field("Report rate", format!("{} Hz", tuning.report_rate_hz));
    print_field("Debounce", format!("{} ms", tuning.debounce_ms));
    print_field(
        "Lift-off",
        format!("{}.{} mm", tuning.lift_off_tenths / 10, tuning.lift_off_tenths % 10),
    );
    print_field("Ripple", on(tuning.ripple_control));
    if let Some(sync) = tuning.motion_sync {
        print_field("Motion sync", on(sync));
    }
    for delay in &tuning.delays {
        println!("{:<18}after {} s", format!("Sleep {}", delay.delay), delay.seconds);
    }
    print_field("DPI colours", tuning.dpi_colours.join(", "));
}

pub fn action_text(action: &ButtonAction) -> String {
    let binding = match action {
        ButtonAction::Mouse { buttons } => ButtonBinding::Mouse(MouseButtons(*buttons)),
        ButtonAction::Key { usage, modifiers } => ButtonBinding::Key {
            modifiers: KeyModifiers(*modifiers),
            usage: *usage,
        },
        ButtonAction::Media { usage } => ButtonBinding::Consumer(*usage),
        ButtonAction::Special { name } => match SpecialAction::from_name(name) {
            Some(special) => ButtonBinding::Special(special),
            None => return name.clone(),
        },
        ButtonAction::Macro { name: Some(name) } => return format!("the macro \"{name}\", in the mouse"),
        ButtonAction::Macro { name: None } => return "a macro in the mouse".to_owned(),
        ButtonAction::Pc { name } => return format!("\"{name}\", done by the PC"),
        ButtonAction::Disabled => ButtonBinding::Disabled,
        ButtonAction::Unknown => return "not understood by Rigsapp (kept as it is)".to_owned(),
    };
    binding.to_string()
}

pub fn effect_text(effect: &LightingEffect) -> String {
    match effect {
        LightingEffect::Off => "off".to_owned(),
        LightingEffect::Fixed { color } => format!("fixed {color}"),
        LightingEffect::Breathing {
            color,
            period_ms,
            brightness,
        } => format!("breathing {color}, {period_ms} ms, {brightness} %"),
        LightingEffect::Cycle { period_ms, brightness } => format!("colour cycle, {period_ms} ms, {brightness} %"),
        LightingEffect::Unknown => "not understood by Rigsapp (kept as it is)".to_owned(),
    }
}
