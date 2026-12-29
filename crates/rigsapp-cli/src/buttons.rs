//! `button`: what each button does in an onboard profile, and changing it.

use rigsapp_devices::mouse::{self, Edit, Layer};
use rigsapp_hid::hid_usage;
use rigsapp_hid::logitech_hidpp20::onboard::{ButtonBinding, KeyModifiers, MouseButtons, SpecialAction};

use crate::args::{Args, Persistence};
use crate::device::{OpenDevice, print_field};
use crate::memory::{OnboardState, onboard_option, print_bindings};
use crate::writes::write_and_apply;
use crate::{CliResult, usage_error};

pub fn run(device: &mut OpenDevice, words: &[&str]) -> CliResult {
    order_untested(device)?;
    let mut args = Args::new(words);
    let requested = onboard_option(&mut args)?;
    let shift = args.flag("--shift");
    let persistence = args.persistence();
    match args.positionals()?.as_slice() {
        ["list"] => list(device, requested),
        ["set", button, action @ ..] if !action.is_empty() => {
            if persistence == Persistence::Ram {
                return Err("buttons only exist in the profiles stored in the mouse: --ram is not possible".into());
            }
            let binding = parse_action(action)?;
            set(device, requested, button, shift, binding)
        }
        ["actions"] => {
            print_actions();
            Ok(())
        }
        _ => Err(usage_error()),
    }
}

/// As the service does: a model nobody has tried shows where its buttons are by what they do in
/// its factory profile.
fn order_untested(device: &mut OpenDevice) -> CliResult {
    if device.spec.untested {
        let state = OnboardState::read(&mut device.hidpp)?;
        let factory = mouse::factory_profiles(&mut device.hidpp, &state.description, 1);
        if let Some(factory) = factory.iter().flatten().next() {
            mouse::order_buttons(&mut device.spec, factory);
        }
    }
    Ok(())
}

fn list(device: &mut OpenDevice, requested: Option<u8>) -> CliResult {
    let state = OnboardState::read(&mut device.hidpp)?;
    let number = state.resolve(requested)?;
    let profile = state.read_profile(&mut device.hidpp, number)?;
    print_field("Profile", state.label(number));
    println!();
    print_bindings(&device.spec, &state.description, &profile);
    Ok(())
}

/// What `button set` accepts, in the words `button list` prints.
///
/// `left` … `forward`, `mouse<N>`, `disabled`, a special function (`dpi-up`, `g-shift`…),
/// `key [modifiers+]<key>` (`key ctrl+c`) or `media <name>` (`media volumeup`).
pub fn parse_action(words: &[&str]) -> Result<ButtonBinding, String> {
    let binding = match words {
        ["disabled"] => ButtonBinding::Disabled,
        ["left"] => ButtonBinding::Mouse(MouseButtons::LEFT),
        ["right"] => ButtonBinding::Mouse(MouseButtons::RIGHT),
        ["middle"] => ButtonBinding::Mouse(MouseButtons::MIDDLE),
        ["back"] => ButtonBinding::Mouse(MouseButtons::BACK),
        ["forward"] => ButtonBinding::Mouse(MouseButtons::FORWARD),
        ["key", combo] => parse_key(combo)?,
        ["media", name] => ButtonBinding::Consumer(
            hid_usage::consumer_usage(name)
                .ok_or_else(|| format!("unknown media key \"{name}\" (rigsapp-cli button actions lists them)"))?,
        ),
        [name] => {
            if let Some(action) = SpecialAction::from_name(name) {
                ButtonBinding::Special(action)
            } else if let Some(buttons) = name
                .strip_prefix("mouse")
                .and_then(|number| number.parse().ok())
                .and_then(MouseButtons::button)
            {
                ButtonBinding::Mouse(buttons)
            } else {
                return Err(format!(
                    "unknown action \"{name}\" (rigsapp-cli button actions lists them)"
                ));
            }
        }
        _ => return Err("invalid action (rigsapp-cli button actions lists them)".to_owned()),
    };
    Ok(binding)
}

/// `ctrl+shift+t` → modifiers and key.
fn parse_key(combo: &str) -> Result<ButtonBinding, String> {
    let mut parts: Vec<&str> = combo.split('+').collect();
    let key = parts.pop().unwrap_or_default();
    let usage = hid_usage::keyboard_usage(key)
        .ok_or_else(|| format!("unknown key \"{key}\" (rigsapp-cli button actions lists them)"))?;
    let mut modifiers = 0;
    for part in parts {
        modifiers |= KeyModifiers::bit(part).ok_or_else(|| format!("unknown modifier \"{part}\""))?;
    }
    Ok(ButtonBinding::key(usage, KeyModifiers(modifiers)))
}

fn print_actions() {
    println!("Mouse:    left, right, middle, back, forward, mouse6 … mouse16, disabled");
    println!("Special:  {}", SpecialAction::names().collect::<Vec<_>>().join(", "));
    println!("Keys:     key [ctrl+][shift+][alt+][win+]<key>, e.g. key ctrl+c. Key names are");
    println!("          positions on a US QWERTY keyboard (HID usages): on a French AZERTY keyboard,");
    println!("          `key q` types a and `key a` types q. Keys:");
    print_wrapped(hid_usage::keyboard_names());
    println!("Media:    media <name>, e.g. media volumeup. Names:");
    print_wrapped(hid_usage::consumer_names());
}

fn print_wrapped<'a>(names: impl Iterator<Item = &'a str>) {
    let mut line = String::from("         ");
    for name in names {
        if line.len() + name.len() > 90 {
            println!("{line}");
            line = String::from("         ");
        }
        line.push(' ');
        line.push_str(name);
    }
    println!("{line}");
}

/// Writes `binding` on `button` of a profile (permanent: buttons only live in the profile).
/// The library refuses a button the mouse does not report, G-shift on a mouse without it,
/// and a profile left without a left click.
fn set(device: &mut OpenDevice, requested: Option<u8>, id: &str, shift: bool, binding: ButtonBinding) -> CliResult {
    let button = device.spec.button(id).cloned().ok_or_else(|| {
        let known: Vec<&str> = device.spec.buttons.iter().map(|button| button.id.as_str()).collect();
        format!("unknown button \"{id}\" (buttons: {})", known.join(", "))
    })?;
    let number = OnboardState::read(&mut device.hidpp)?.resolve(requested)?;
    let slot = usize::from(button.index);
    let layer = if shift { Layer::GShift } else { Layer::Normal };
    if let Some(after) = write_and_apply(device, number, &[Edit::Button { slot, layer, binding }])? {
        let stored = if shift {
            after.shift_binding(slot)
        } else {
            after.binding(slot)
        };
        let layer = if shift { " with G-shift" } else { "" };
        if let Some(stored) = stored {
            print_field(&button.id, format!("{stored}{layer} (profile {number})"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_actions() {
        assert_eq!(parse_action(&["back"]), Ok(ButtonBinding::Mouse(MouseButtons::BACK)));
        assert_eq!(
            parse_action(&["mouse6"]),
            Ok(ButtonBinding::Mouse(MouseButtons(0x0020)))
        );
        assert_eq!(
            parse_action(&["dpi-shift"]),
            Ok(ButtonBinding::Special(SpecialAction::DpiShift))
        );
        assert_eq!(
            parse_action(&["key", "ctrl+c"]),
            Ok(ButtonBinding::Key {
                modifiers: KeyModifiers(KeyModifiers::CTRL),
                usage: 0x06
            })
        );
        assert_eq!(parse_action(&["disabled"]), Ok(ButtonBinding::Disabled));
        assert!(matches!(
            parse_action(&["media", "volumeup"]),
            Ok(ButtonBinding::Consumer(_))
        ));
        for bad in [
            &["mouse17"][..],
            &["jump"],
            &["key", "ctrl+"],
            &["key", "hyper+c"],
            &["media", "louder"],
            &["key"],
        ] {
            assert!(parse_action(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn what_is_written_reads_back_the_same() {
        // Every action shown by `button list` must be accepted back by `button set`.
        for words in [
            &["key", "ctrl+shift+t"][..],
            &["media", "volumeup"],
            &["g-shift"],
            &["right"],
        ] {
            let binding = parse_action(words).unwrap();
            assert_eq!(ButtonBinding::decode(binding.encode()), binding);
        }
    }
}
