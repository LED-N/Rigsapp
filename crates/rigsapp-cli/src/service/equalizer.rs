//! `rigsapp-cli service equalizer …`: the equalizer of the headphones, through the service, as the
//! interface shows it.

use rigsapp_audio::equalizer::{BANDS, DELAY_MS, FREQUENCIES, MOST_DB, detours};
use rigsapp_audio::{DeviceInfo, Direction, default_device, find_device, list_devices};
use rigsapp_ipc::{EqualizerState, RequestBody};

use super::{connect, current_state, done};
use crate::device::print_field;
use crate::{CliResult, usage_error};

pub fn run(args: &[&str]) -> CliResult {
    let mut client = connect()?;
    let state = current_state(&mut client)?.equalizer;
    let bands = kept(&state);
    let (on, headphones, through, bands) = match args {
        [] => return print(&state),
        ["off"] => (false, String::new(), String::new(), bands),
        ["on", names @ ..] => {
            let devices = list_devices()?;
            let headphones = match &state.headphones {
                // While it plays, Windows' own output is only on the way.
                Some(headphones) if state.on => headphones.id.clone(),
                _ => default_device(&devices, Direction::Render)?.id.clone(),
            };
            let through = match names {
                [name] => find_device(&devices, Direction::Render, name)?.id.clone(),
                [] => detours(&devices, &headphones)
                    .first()
                    .ok_or("the PC has no other output for the sound to go through")?
                    .id
                    .clone(),
                _ => return Err(usage_error()),
            };
            (true, headphones, through, bands)
        }
        ["bands", gains @ ..] => {
            if state.headphones.is_none() {
                return Err("turn it on first: `rigsapp-cli service equalizer on`".into());
            }
            let gains: Vec<i8> = gains
                .iter()
                .map(|gain| {
                    gain.parse()
                        .ok()
                        .filter(|gain: &i8| gain.unsigned_abs() <= MOST_DB.unsigned_abs())
                })
                .collect::<Option<_>>()
                .filter(|gains: &Vec<i8>| gains.len() == BANDS)
                .ok_or_else(|| format!("{BANDS} gains, each from -{MOST_DB} to {MOST_DB} dB"))?;
            (state.on, String::new(), String::new(), gains)
        }
        _ => return Err(usage_error()),
    };
    done(client.request(RequestBody::SetEqualizer {
        on,
        headphones,
        through,
        bands,
    })?)?;
    if on {
        println!("What you hear is about {DELAY_MS} ms late while it is on.");
    }
    print(&current_state(&mut client)?.equalizer)
}

fn kept(state: &EqualizerState) -> Vec<i8> {
    if state.bands.is_empty() {
        vec![0; BANDS]
    } else {
        state.bands.clone()
    }
}

fn print(state: &EqualizerState) -> CliResult {
    let says = match (state.on, &state.waiting, &state.problem) {
        (false, ..) if state.left => "off: another output was chosen in Windows".to_owned(),
        (false, ..) => "off".to_owned(),
        (_, Some(name), _) => format!("waiting for {name}"),
        (_, _, Some(problem)) => format!("cannot play: {problem}"),
        _ if state.playing && state.alone => "playing, the output it goes through muted".to_owned(),
        _ if state.playing => "playing, in the output it goes through too".to_owned(),
        _ => "starting".to_owned(),
    };
    print_field("Equalizer", says);
    for (what, output) in [("Headphones", &state.headphones), ("Through", &state.through)] {
        if let Some(output) = output {
            print_field(what, &output.name);
        }
    }
    let gains: Vec<String> = FREQUENCIES
        .iter()
        .zip(kept(state))
        .map(|(frequency, gain)| format!("{frequency} Hz {gain:+}"))
        .collect();
    print_field("Bands", gains.join(", "));
    let devices: Vec<DeviceInfo> = list_devices()?;
    let headphones = match &state.headphones {
        Some(headphones) if state.on => headphones.id.clone(),
        _ => default_device(&devices, Direction::Render)?.id.clone(),
    };
    for way in detours(&devices, &headphones) {
        print_field("Can go through", &way.name);
    }
    Ok(())
}
