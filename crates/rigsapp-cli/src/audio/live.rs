//! `rigsapp-cli audio monitor` and `rigsapp-cli audio run`: the microphone through a preset, live.
//!
//! The voice itself (its threads, devices that go away and come back, preset reloads) is
//! `rigsapp_audio::voice`, shared with the service: this module shows what happens and reads
//! the keys. Its main thread blocks on one queue, fed by the voice, the key thread and Ctrl+C,
//! so nothing polls.

use std::fmt::Display;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;

use rigsapp_audio::level::SILENCE_DBFS;
use rigsapp_audio::live::Meter;
use rigsapp_audio::voice::{
    Glitch, PresetChoice, Voice, VoiceConfig, VoiceEvent, VoiceSetup, VoiceSummary, Waiting, Watched,
};
use rigsapp_audio::{
    DeviceInfo, Direction, OutputMode, SessionWatch, default_device, feeds_back, find_device, list_devices,
    virtual_cable_input,
};
use rigsapp_core::{console, process_list};

use crate::CliResult;
use crate::device::print_field;

/// The service's executable: it may already play the voice into the output.
const SERVICE_PROGRAM: &str = "rigsapp-service.exe";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    /// Hear yourself: the Windows default output (headphones).
    Monitor,
    /// Feed other programs: VB-CABLE's "CABLE Input".
    Run,
}

/// To the main thread.
enum Event {
    Voice(VoiceEvent),
    Key(char),
    /// Ctrl+C.
    Quit,
}

pub(super) fn live(mode: Mode, input: Option<&str>, output: Option<&str>, preset_query: Option<&str>) -> CliResult {
    let devices = list_devices()?;
    let microphone = match input {
        Some(query) => find_device(&devices, Direction::Capture, query)?,
        None => default_device(&devices, Direction::Capture)?,
    };
    let speaker = match (output, mode) {
        (Some(query), _) => find_device(&devices, Direction::Render, query)?,
        (None, Mode::Monitor) => default_device(&devices, Direction::Render)?,
        (None, Mode::Run) => virtual_cable_input(&devices).ok_or(
            "VB-CABLE is not installed (www.vb-cable.com): it carries the processed voice to other programs. \
             Choose another output with --output <name>, or hear yourself with `rigsapp-cli audio monitor`.",
        )?,
    };
    if feeds_back(microphone, speaker) {
        return Err("the output would feed the microphone back into itself (CABLE Input → CABLE Output)".into());
    }
    refuse_if_the_service_plays_into(speaker)?;

    let (sender, events) = mpsc::channel::<Event>();
    let voice_events = sender.clone();
    let config = VoiceConfig {
        microphone: microphone.clone(),
        output: speaker.clone(),
        // --preset, else the one chosen for this microphone (`audio use`), else the default.
        preset: preset_query.map_or(PresetChoice::ForMicrophone, |query| {
            PresetChoice::Fixed(query.to_owned())
        }),
        disguise: None,
        watch_players: mode == Mode::Run,
        // VB-CABLE alone: a program recording every program's sound (Discord sharing a whole
        // screen) does not send the voice twice. Never a real output (it would silence the
        // other programs).
        exclusive_output: mode == Mode::Run && speaker.is_virtual_cable(),
        low_delay: false,
        on: true,
        // The line of meters, once a second, is enough here.
        levels_wanted: None,
    };
    // The channel has no bound: the voice never waits for this thread.
    let (voice, setup) = Voice::start(config, move |event| {
        let _ = voice_events.send(Event::Voice(event));
    })?;
    // The first outcome: the streams open, or the command fails as they do.
    let (input_name, output_name, output_buffer_ms, output_mode) = loop {
        match events.recv() {
            Ok(Event::Voice(VoiceEvent::Started {
                input_name,
                output_name,
                output_buffer_ms,
                output_mode,
                output_holders,
                ..
            })) => {
                break (
                    input_name,
                    output_name,
                    output_buffer_ms,
                    mode_text(&output_mode, &output_holders),
                );
            }
            Ok(Event::Voice(VoiceEvent::Waiting(waiting))) => {
                drop(voice);
                return Err(match waiting {
                    Waiting::NotStarted(reason) => reason,
                    waiting => waiting_message(&waiting),
                }
                .into());
            }
            // The watchers start with the first outcome: nothing else comes before.
            Ok(_) => {}
            Err(_) => return Err("the audio stopped unexpectedly".into()),
        }
    };
    let quit = sender.clone();
    console::on_ctrl_c(move || {
        let _ = quit.send(Event::Quit);
    })?;

    print_header(&setup, &input_name, &output_name, output_buffer_ms);
    if let Some(text) = output_mode {
        print_field("Output mode", text);
    }
    match mode {
        Mode::Monitor => println!("Use headphones: with speakers, the microphone would pick up its own output."),
        Mode::Run => {
            println!("Programs (Discord, OBS…) get the processed voice by recording \"CABLE Output\".")
        }
    }
    println!();

    spawn_key_reader(sender);
    let mut bypassed = false;
    while let Ok(event) = events.recv() {
        match event {
            Event::Voice(event) => show(&event, &speaker.name),
            Event::Key('b' | 'B') => {
                bypassed = !bypassed;
                voice.set_bypass(bypassed);
                say(if bypassed {
                    "Bypass on: the microphone untouched."
                } else {
                    "Bypass off: the processed voice."
                });
            }
            Event::Key('r' | 'R') => voice.reload(),
            Event::Key('q' | 'Q' | '\u{1b}') | Event::Quit => break,
            Event::Key(_) => {}
        }
    }
    console::clear_ctrl_c();
    let summary = voice.stop();
    end_meter_line();
    print_summary(&summary);
    summary.result.map_err(Into::into)
}

/// The service may already play the voice into this output: whoever records it would get the
/// two voices mixed.
fn refuse_if_the_service_plays_into(output: &DeviceInfo) -> CliResult {
    let Ok(sessions) = SessionWatch::new(&output.id).and_then(|watch| watch.sessions()) else {
        return Ok(());
    };
    if !sessions.iter().any(|session| session.playing) {
        return Ok(());
    }
    let processes = process_list::running_processes().unwrap_or_default();
    let service_plays = sessions.iter().filter(|session| session.playing).any(|session| {
        processes
            .iter()
            .any(|process| process.id == session.process_id && process.name.eq_ignore_ascii_case(SERVICE_PROGRAM))
    });
    if service_plays {
        return Err(format!(
            "Rigsapp's service already sends your voice into {}: turn its microphone off first (`rigsapp-cli service \
             mic off`, or the menu of its tray icon), or hear yourself with `rigsapp-cli audio monitor`.",
            output.name
        )
        .into());
    }
    Ok(())
}

fn print_header(setup: &VoiceSetup, input_name: &str, output_name: &str, output_buffer_ms: f64) {
    let channels_note = |count: u16| match count {
        1 => "mono".to_owned(),
        count => format!("{count} ch"),
    };
    print_field(
        "Microphone",
        format!("{input_name} ({}, mixed to mono)", channels_note(setup.input_channels)),
    );
    print_field(
        "Output",
        format!("{output_name} ({})", channels_note(setup.output_channels)),
    );
    print_field(
        "Preset",
        format!("{} ({})", setup.preset_source.name, setup.preset_source.origin),
    );
    let enabled: Vec<_> = setup.preset.effects.iter().filter(|effect| effect.enabled()).collect();
    if enabled.is_empty() {
        print_field("", "no effect: the voice is left as it is");
    }
    for (index, effect) in enabled.iter().enumerate() {
        print_field("", format!("{}. {}", index + 1, effect.summary()));
    }
    if setup.chosen_for_microphone {
        print_field("", "(chosen for this microphone: `rigsapp-cli audio use` changes it)");
    }
    print_field(
        "Delay",
        format!(
            "about {:.0} ms: chain {:.0} ms, buffer {:.0} ms{}, output {output_buffer_ms:.0} ms, plus Windows",
            setup.chain_latency_ms + setup.buffer_target_ms + output_buffer_ms,
            setup.chain_latency_ms,
            setup.buffer_target_ms,
            if setup.irregular_output {
                " (irregular output)"
            } else {
                ""
            }
        ),
    );
    print_field(
        "Unplugged",
        "the audio waits for these two devices to come back, never takes others",
    );
    print_field(
        "Keys",
        "b bypass (the microphone untouched, to compare), r reload the preset,",
    );
    print_field("", "q quit (or Ctrl+C)");
    if let Some(folder) = &setup.preset_folder {
        print_field("", format!("Saving a preset in {} reloads it.", folder.display()));
    }
}

/// How the output was opened, when exclusive mode was asked for.
fn mode_text(mode: &OutputMode, holders: &[String]) -> Option<String> {
    match mode {
        OutputMode::Shared => None,
        OutputMode::Exclusive { format } => Some(format!(
            "exclusive ({format}): a whole-screen share in Discord does not send your voice again"
        )),
        OutputMode::SharedInstead { reason, .. } => {
            let mut text = format!("shared ({reason}");
            if !holders.is_empty() {
                text.push_str(&format!(": {}", holders.join(", ")));
            }
            text.push_str("): a whole-screen share in Discord also sends your voice");
            Some(text)
        }
    }
}

/// Prints what the voice reports. `output`: the output's name.
fn show(event: &VoiceEvent, output: &str) {
    match event {
        VoiceEvent::Meter(meter) => print_meter(meter),
        VoiceEvent::Started {
            input_name,
            output_name,
            back_after: Some(after),
            output_mode,
            output_holders,
            ..
        } => {
            let mode = mode_text(output_mode, output_holders)
                .map(|text| format!(" Output {text}."))
                .unwrap_or_default();
            say(format!(
                "Audio back after {:.1} s: {input_name} → {output_name}.{mode}",
                after.as_secs_f64()
            ));
        }
        VoiceEvent::Started { .. } | VoiceEvent::Off | VoiceEvent::Levels(_) | VoiceEvent::SoundEnded(_) => {}
        VoiceEvent::AutoGain { gain_db, was_db, .. } => say(match was_db {
            Some(was) => format!("Automatic level: gain {gain_db:+.1} dB (was {was:+.1} dB)."),
            None => format!("Automatic level: gain {gain_db:+.1} dB."),
        }),
        VoiceEvent::Glitch { kind, new, total } => say(format!(
            "Glitch: {} ({new}, {total} since the start)",
            glitch_text(*kind)
        )),
        VoiceEvent::BufferRaised {
            target_ms,
            later_ms,
            remembered,
        } => {
            let remembered = match remembered {
                Ok(()) => "remembered for the next time".to_owned(),
                Err(error) => format!("not remembered: {error}"),
            };
            say(format!(
                "The output takes audio irregularly: buffer raised to {target_ms:.0} ms (the voice {later_ms:.0} ms later), {remembered}."
            ));
        }
        VoiceEvent::Reopening(reason) => say(format!("The audio stopped ({reason}): reopening.")),
        VoiceEvent::Waiting(waiting) => say(format!("{} (q quits).", waiting_message(waiting))),
        VoiceEvent::PresetReloaded { name, origin, effects } => {
            say(format!("Preset reloaded: {name} ({origin}), {effects} effects."));
        }
        VoiceEvent::PresetNotReloaded {
            error,
            while_building: true,
        } => say(format!("Preset not reloaded, the previous one keeps playing: {error}")),
        VoiceEvent::PresetNotReloaded { error, .. } => say(format!("Preset not reloaded: {error}")),
        VoiceEvent::Player { session, name } => {
            if session.playing {
                say(format!(
                    "Warning: {output} also gets sound from {name}, mixed with your voice."
                ));
            } else {
                say(format!(
                    "Note: {output} is also open in {name} (silent for now): what it plays there would be mixed with your voice."
                ));
            }
        }
        VoiceEvent::Recorded(true) => say("A program records the voice: the effects run.".to_owned()),
        VoiceEvent::Recorded(false) => say("No program records the voice: the effects rest until one does.".to_owned()),
        VoiceEvent::Unwatched(what, reason) => say(match what {
            Watched::Devices => {
                format!("Devices coming back will not be noticed ({reason}): run the command again then.")
            }
            Watched::Presets => format!("Saved presets will not reload by themselves ({reason}): press r."),
            Watched::Settings => {
                format!("A preset chosen with `rigsapp-cli audio use` will not apply by itself ({reason}): press r.")
            }
            Watched::Players => format!("Other programs playing into {output} will not be noticed ({reason})."),
            Watched::Recorders => format!("The effects always run: who records the voice is not known ({reason})."),
        }),
    }
}

/// What the audio waits for, without the final period.
fn waiting_message(waiting: &Waiting) -> String {
    match waiting {
        Waiting::Gone(names) => {
            let (is, it) = if names.len() > 1 { ("are", "them") } else { ("is", "it") };
            format!(
                "{} {is} gone (unplugged or disabled): waiting for {it} to come back",
                names.join(" and ")
            )
        }
        Waiting::CannotList(error) => format!("The audio devices cannot be listed ({error}): waiting"),
        Waiting::NotStarted(reason) => {
            format!("The audio did not start again ({reason}): waiting for a device to come or go")
        }
        Waiting::Silent(name) => format!("{name} sends no sound: unplug it, then plug it in again"),
    }
}

fn glitch_text(kind: Glitch) -> &'static str {
    match kind {
        Glitch::OutputShort => "the output ran short (a click, then a short silence)",
        Glitch::OutputStalled => "audio dropped: the output had stopped taking it",
        Glitch::MicrophoneGap => {
            "Windows flagged a gap in the microphone's audio (before Rigsapp: its audio engine or the driver)"
        }
    }
}

fn spawn_key_reader(events: mpsc::Sender<Event>) {
    thread::spawn(move || {
        while let Ok(Some(key)) = console::read_key() {
            if events.send(Event::Key(key)).is_err() {
                return;
            }
        }
    });
}

/// Whether a meter line is on screen, waiting to be rewritten (a message must start a new line).
static METER_LINE_OPEN: AtomicBool = AtomicBool::new(false);

/// Width the meter line is padded to: short enough for a narrow terminal, where a longer line
/// would wrap and stop being rewritten in place.
const METER_WIDTH: usize = 72;

/// One line, rewritten every second (`\r` returns to its start).
fn print_meter(meter: &Meter) {
    print!("\r{:<METER_WIDTH$}", meter_line(meter));
    let _ = std::io::stdout().flush();
    METER_LINE_OPEN.store(true, Ordering::Relaxed);
}

fn meter_line(meter: &Meter) -> String {
    format!(
        "  in {:>6}  out {:>6} {}  buffer {:>3.0} ms  CPU {:>4.1} %{}",
        level(meter.input_peak_dbfs),
        level(meter.output_peak_dbfs),
        bar(meter.output_peak_dbfs),
        meter.buffer_ms,
        meter.load * 100.0,
        if meter.bypassed { "  BYPASS" } else { "" },
    )
}

/// A message on a line of its own.
fn say(message: impl Display) {
    end_meter_line();
    println!("{message}");
}

/// Ends the meter line, if one is on screen, so that a message gets a line of its own.
fn end_meter_line() {
    if METER_LINE_OPEN.swap(false, Ordering::Relaxed) {
        println!();
    }
}

/// A level in dBFS, `-inf` for silence (as `audio monitor` and `service watch` show it).
pub(crate) fn level(dbfs: f32) -> String {
    if dbfs <= SILENCE_DBFS {
        "-inf".to_owned()
    } else {
        format!("{dbfs:.1}")
    }
}

/// A level as a bar of 10 characters, from -60 to 0 dBFS.
pub(crate) fn bar(dbfs: f32) -> String {
    const WIDTH: usize = 10;
    let filled = (((dbfs + 60.0) / 60.0).clamp(0.0, 1.0) * WIDTH as f32).round() as usize;
    format!("[{}{}]", "#".repeat(filled), ".".repeat(WIDTH - filled))
}

fn print_summary(summary: &VoiceSummary) {
    print_field("Ran", format!("{:.0} s", summary.elapsed.as_secs_f64()));
    if summary.interruptions > 0 {
        print_field(
            "Interrupted",
            format!(
                "{} time{}, {:.0} s without audio in all (devices away)",
                summary.interruptions,
                if summary.interruptions > 1 { "s" } else { "" },
                summary.away.as_secs_f64()
            ),
        );
    }
    let Some(meter) = &summary.meter else {
        return;
    };
    print_field(
        "Clock drift",
        format!("{:+.0} ppm (microphone against output)", meter.drift_ppm),
    );
    let glitches = meter.underruns + meter.overruns + meter.discontinuities;
    if glitches == 0 {
        print_field("Glitches", "none");
    } else {
        print_field(
            "Glitches",
            format!(
                "{} output ran short, {} audio dropped (output stalled), {} flagged by Windows in the microphone (before Rigsapp)",
                meter.underruns, meter.overruns, meter.discontinuities
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_the_audio_waits_for() {
        let yeti = "Microphone (Yeti Classic)".to_owned();
        let headset = "Headset Earphone (HyperX 7.1 Audio)".to_owned();
        assert_eq!(
            format!("{} (q quits).", waiting_message(&Waiting::Gone(vec![yeti.clone()]))),
            "Microphone (Yeti Classic) is gone (unplugged or disabled): waiting for it to come back (q quits)."
        );
        assert_eq!(
            waiting_message(&Waiting::Gone(vec![yeti, headset])),
            "Microphone (Yeti Classic) and Headset Earphone (HyperX 7.1 Audio) are gone (unplugged or disabled): \
             waiting for them to come back"
        );
    }

    #[test]
    fn the_meter_line_fits_a_narrow_terminal() {
        let worst = Meter {
            input_peak_dbfs: -100.0,
            output_peak_dbfs: -100.0,
            buffer_ms: 999.0,
            drift_ppm: -3000.0,
            underruns: 9999,
            overruns: 9999,
            discontinuities: 9999,
            load: 1.0,
            bypassed: true,
            buffer_target_ms: 75.0,
            auto_gain_db: Some(-15.0),
            memory: Default::default(),
        };
        let line = meter_line(&worst);
        assert!(
            line.chars().count() <= METER_WIDTH,
            "{} characters: {line}",
            line.chars().count()
        );
    }
}
