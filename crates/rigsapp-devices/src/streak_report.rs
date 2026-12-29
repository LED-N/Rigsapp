//! What a Fnatic STREAK keyboard answers, in full, for a model Rigsapp has not been tried on.
//! Questions only: nothing is written, nothing is shown on its keys.

use std::fmt::{Debug, Display, Write as _};

use rigsapp_core::device_db::{DeviceDb, DeviceSpec, Protocol};
use rigsapp_hid::Transport;
use rigsapp_hid::fnatic_streak::keys::{FN_LAYER, usage_of_key};
use rigsapp_hid::fnatic_streak::{self as streak, PROFILES, StreakDevice};
use rigsapp_hid::listing::{HidList, Wanted};

use crate::Error;
use crate::onboard_keyboard::{Onboard, Unit};
use crate::safeguards::Safeguards;

const VENDOR: u16 = 0x2F0E;

/// A text to send to whoever works on Rigsapp. It holds no serial number and no path.
/// `guards`: where the complete copy of the profiles is kept, on this PC.
pub fn read_all(db: &DeviceDb, guards: &Safeguards) -> Result<String, Error> {
    let list = HidList::of([Wanted::vendor(VENDOR)])?;
    let mut text = String::from("Rigsapp keyboard report (nothing was written to the keyboard)\n");
    // Writing to a `String` cannot fail.
    for collection in list.collections() {
        let _ = writeln!(
            text,
            "{:04X}:{:04X} interface {} usage {:04X}:{:04X} {}",
            collection.vendor_id,
            collection.product_id,
            collection.interface_number,
            collection.usage_page,
            collection.usage,
            collection.product.as_deref().unwrap_or("-"),
        );
    }
    let mut asked = false;
    for spec in db
        .devices()
        .iter()
        .filter(|spec| matches!(spec.protocol, Protocol::FnaticStreak {}))
    {
        for endpoint in streak::find_endpoints(&list, spec.vendor_id, spec.product_id) {
            asked = true;
            let usb = endpoint.usb_version();
            let _ = writeln!(text, "\n{}, USB version {}", spec.name, usb.as_deref().unwrap_or("-"));
            match endpoint.open() {
                Ok(transport) => {
                    let mut keyboard = StreakDevice::new(transport);
                    one(&mut keyboard, spec, &mut text);
                    let unit = Unit {
                        spec,
                        id: endpoint.serial.as_deref().filter(|serial| !serial.is_empty()),
                    };
                    // The way back, should anything be written one day. Its path names the user.
                    let kept = keyboard.backup(unit, guards).map(|_| "kept on this PC");
                    line(&mut text, "backup", kept);
                }
                Err(error) => line::<&str, _>(&mut text, "not opened", Err(error)),
            }
        }
    }
    if !asked {
        text.push_str("No keyboard Rigsapp knows how to ask.\n");
    }
    Ok(text)
}

fn line<T: Display, E: Display>(text: &mut String, name: &str, answer: Result<T, E>) {
    let _ = match answer {
        Ok(answer) => writeln!(text, "{name}: {answer}"),
        Err(error) => writeln!(text, "{name}: error: {error}"),
    };
}

fn debug<T: Debug>(answer: T) -> String {
    format!("{answer:?}")
}

/// Every answer missing is said and the next question asked.
fn one<T: Transport>(keyboard: &mut StreakDevice<T>, spec: &DeviceSpec, text: &mut String) {
    line(text, "firmware", keyboard.firmware());
    line(text, "layout", keyboard.shape().map(debug));
    line(text, "profile in use", keyboard.active_profile());
    // Every number a key is said to have, not only those of the device file.
    let keys: Vec<u8> = (0..FN_LAYER).filter(|&key| usage_of_key(key).is_some()).collect();
    for profile in 1..=PROFILES {
        let read = keyboard.read(spec, Some(profile));
        line(
            text,
            &format!("\nprofile {profile}"),
            read.map(|read| debug(read.content)),
        );
        match keyboard.read_profile(profile, &keys) {
            Ok(image) => {
                let _ = writeln!(text, "lighting {:02X?}", image.lighting);
                let _ = writeln!(text, "competition {:02X?}", image.competition);
                for (key, action) in &image.keys {
                    let _ = writeln!(text, "key {key:02X} {action:02X?}");
                }
            }
            Err(error) => line::<&str, _>(text, "raw", Err(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::fake::SimulatedStreak;

    use super::*;

    #[test]
    fn a_report_tells_the_four_profiles_and_writes_nothing() {
        let db = DeviceDb::builtin().unwrap();
        let spec = db.find_id("ministreak").unwrap();
        let mut keyboard = StreakDevice::new(SimulatedStreak::mini());
        let mut text = String::new();
        one(&mut keyboard, spec, &mut text);
        for part in [
            "firmware: ",
            "layout: ",
            "profile 4: OnboardContent",
            "competition [",
            "key ",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        assert!(!text.contains("error"), "{text}");
        let simulated = keyboard.transport();
        assert_eq!((simulated.stored, simulated.unknown.len()), (0, 0));
        assert!(simulated.shown.is_none());
    }
}
