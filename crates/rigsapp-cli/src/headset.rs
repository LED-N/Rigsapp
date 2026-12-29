//! `headset`: the own settings of the wireless headset plugged in (HyperX Cloud Alpha
//! Wireless), read and changed through its dongle by `rigsapp_devices::headset`.
//!
//! Straight to the dongle even when the service runs: two programs may ask it at once, each
//! knows its replies by their command. The raw replies are shown: this is how a headset tried
//! from afar is understood.

use rigsapp_devices::battery::report_hex;
use rigsapp_devices::headset::{self, Headset, MAX_AUTO_OFF, Setting};

use crate::{CliResult, usage_error};

pub fn run(args: &[&str]) -> CliResult {
    let setting = match args {
        [] => {
            let headset = headset::read()?.ok_or("no headset that Rigsapp can set is plugged in")?;
            print(&headset);
            return Ok(());
        }
        ["sidetone", state] => Setting::Sidetone(on_off(state)?),
        ["voice", state] => Setting::VoicePrompts(on_off(state)?),
        ["mute", state] => Setting::MicrophoneMuted(on_off(state)?),
        ["auto-off", "never"] => Setting::AutoOff(0),
        ["auto-off", minutes] => match minutes.parse() {
            Ok(minutes @ 0..=MAX_AUTO_OFF) => Setting::AutoOff(minutes),
            _ => return Err(format!("auto-off takes `never`, or 1 to {MAX_AUTO_OFF} minutes").into()),
        },
        _ => return Err(usage_error()),
    };
    let changed = headset::change(setting)?;
    if changed.sent {
        println!("Changed: {setting}.\n");
    } else {
        println!("Already so: {setting}. Nothing was sent.\n");
    }
    print(&changed.headset);
    Ok(())
}

fn on_off(word: &str) -> Result<bool, Box<dyn std::error::Error>> {
    match word {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(usage_error()),
    }
}

fn print(headset: &Headset) {
    println!("Headset     {}", headset.name);
    match &headset.settings {
        None => println!("            switched off or out of range: nothing can be read"),
        Some(settings) => {
            let switch = |value: Option<bool>, on, off| match value {
                Some(true) => on,
                Some(false) => off,
                None => "not said",
            };
            let volume = settings
                .sidetone_volume
                .map(|volume| format!(" (volume {volume})"))
                .unwrap_or_default();
            println!("Sidetone    {}{volume}", switch(settings.sidetone, "on", "off"));
            let auto_off = match settings.auto_off {
                Some(0) => "never".to_owned(),
                Some(minutes) => format!("after {minutes} min without sound"),
                None => "not said".to_owned(),
            };
            println!("Auto-off    {auto_off}");
            println!("Voice       {}", switch(settings.voice_prompts, "on", "off"));
            println!(
                "Microphone  {}, {}",
                switch(settings.microphone_plugged, "plugged in", "unplugged"),
                switch(settings.microphone_muted, "muted", "not muted")
            );
            if settings.microphone_plugged == Some(false) {
                println!(
                    "            the sidetone and the mute act on the headset's own microphone: \
                     without it, they change nothing"
                );
            }
        }
    }
    let raw: Vec<String> = headset.replies.iter().map(|reply| report_hex(reply)).collect();
    println!("Raw         {}", raw.join(" | "));
}
