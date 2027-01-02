use std::error::Error;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_audio::dsp::DISGUISES;
use rigsapp_audio::{DeviceInfo, Direction, find_device};
use rigsapp_core::{console, process_list};
use rigsapp_ipc::{
    Client, ClientError, Disguise, Event, Meter, Microphone, MicrophoneState, ReplyBody, RequestBody, State, Status,
};

use crate::audio::live::{bar, level};
use crate::battery::battery_text;
use crate::device::print_field;
use crate::{CliResult, usage_error};

mod case;
mod cooling;
mod decks;
mod equalizer;
mod keyboard;
pub mod keyboard_setup;
mod lamps;
mod library;
mod lights;
mod logitech;
mod mouse;
mod sounds;

/// Built next to `rigsapp-cli.exe`.
const SERVICE_PROGRAM: &str = "rigsapp-service.exe";
/// Where the service writes what happens to it.
const SERVICE_LOG: &str = r"%LOCALAPPDATA%\Rigsapp\service.log";
/// How long a change of the voice may take to show (streams opening).
const SETTLE_TIME: Duration = Duration::from_secs(5);
/// How long the service may take to open its channel once started, or to end once asked.
const START_TIME: Duration = Duration::from_secs(5);
const STOP_TIME: Duration = Duration::from_secs(5);
/// While the service starts: how often to look for its channel (nothing tells when it opens).
const START_RETRY: Duration = Duration::from_millis(50);
/// Width the meter line is padded to (as in `audio monitor`).
const METER_WIDTH: usize = 72;

/// `device`: what `--device` names, for the commands about one.
pub fn run(args: &[&str], device: Option<&str>) -> CliResult {
    match args {
        [] | ["status"] => status(),
        ["inventory"] => {
            let mut client = connect()?;
            // Same read-only device checks as the home page.
            match client.request(RequestBody::Devices)? {
                ReplyBody::Devices { devices } => {
                    for detail in devices {
                        if let Some(error) = detail.error {
                            eprintln!("{}: {error}", detail.device.name);
                        }
                    }
                }
                ReplyBody::Error { message } => return Err(message.into()),
                _ => return Err("unexpected devices reply".into()),
            }
            crate::info::print_inventory(current_state(&mut client)?.inventory);
            Ok(())
        }
        ["mic" | "microphone"] => microphones(),
        ["mic" | "microphone", "use", name] => use_microphone(name),
        ["mic" | "microphone", "enable"] => microphone_used(true),
        ["mic" | "microphone", "disable"] => microphone_used(false),
        ["mic" | "microphone", "mute", value] => mute(switch(value)?),
        ["mic" | "microphone", value] => microphone_on(switch(value)?),
        ["bypass", value] => bypass(switch(value)?),
        ["own-voice", value] => own_voice(switch(value)?, None),
        ["own-voice", "on", volume] => own_voice(true, Some(volume)),
        ["equalizer", rest @ ..] => equalizer::run(rest),
        ["voice", rest @ ..] => voice(rest),
        ["autostart", value] => autostart(switch(value)?),
        ["taskbar", value] => taskbar_battery(switch(value)?),
        ["watch"] => watch(false),
        ["watch", "--meters"] => watch(true),
        ["start"] => start(),
        ["stop"] => stop(),
        ["mouse", rest @ ..] => mouse::run(rest, device),
        [
            "logitech" | "razer" | "corsair" | "steelseries" | "hyperx" | "mice" | "keyboards" | "pads",
            rest @ ..,
        ] => logitech::run(rest),
        ["cooling", rest @ ..] => cooling::run(rest),
        ["case", rest @ ..] => case::run(rest),
        ["lamps", rest @ ..] => lamps::run(rest),
        ["lights", rest @ ..] => lights::run(rest),
        ["decks", rest @ ..] => decks::run(rest),
        ["keyboard", rest @ ..] => keyboard::run(rest, device),
        ["actions", rest @ ..] => library::actions(rest),
        ["sounds", rest @ ..] => sounds::run(rest),
        ["macros", rest @ ..] => library::macros(rest),
        _ => Err(usage_error()),
    }
}

fn switch(value: &str) -> Result<bool, Box<dyn Error>> {
    match value {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(usage_error()),
    }
}

/// How this program introduces itself (the service's log shows it).
pub(crate) fn client_name() -> String {
    format!("rigsapp-cli {}", env!("CARGO_PKG_VERSION"))
}

/// The service, if it runs. One from another build is an error (restart it), not a reason to
/// act behind its back.
pub(crate) fn running() -> Result<Option<Client>, Box<dyn Error>> {
    match Client::connect(&client_name()) {
        Ok(client) => Ok(Some(client)),
        Err(ClientError::NotRunning) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn connect() -> Result<Client, Box<dyn Error>> {
    Client::connect(&client_name()).map_err(|error| match error {
        ClientError::NotRunning => match silent_service() {
            Some(error) => error,
            None => "Rigsapp's service is not running (start it with `rigsapp-cli service start`)".into(),
        },
        other => other.into(),
    })
}

fn silent_service() -> Option<Box<dyn Error>> {
    let process = process_list::running_processes()
        .ok()?
        .into_iter()
        .find(|process| process.name.eq_ignore_ascii_case(SERVICE_PROGRAM))?;
    Some(
        format!(
            "Rigsapp's service runs (process {}) but does not answer on its local channel: it is still \
             starting, or an older version without one (quit it from its tray icon, then `rigsapp-cli service \
             start`)",
            process.id
        )
        .into(),
    )
}

fn status() -> CliResult {
    let mut client = connect()?;
    let state = current_state(&mut client)?;
    let process = client
        .service_process_id()
        .map(|id| format!(", process {id}"))
        .unwrap_or_default();
    print_field(
        "Service",
        format!("running (version {}{process})", client.service_version()),
    );
    for (label, value) in state_lines(&state) {
        print_field(label, value);
    }
    Ok(())
}

fn microphones() -> CliResult {
    let mut client = connect()?;
    let microphones = list_microphones(&mut client)?;
    if microphones.is_empty() {
        println!("No microphone plugged in.");
        return Ok(());
    }
    for microphone in &microphones {
        println!(
            "{} {}{}",
            if microphone.chosen { "*" } else { " " },
            microphone.name,
            if microphone.plugged { "" } else { " (unplugged)" }
        );
    }
    println!();
    println!("* the service's microphone; `rigsapp-cli service mic use <name>` chooses another.");
    Ok(())
}

fn use_microphone(name: &str) -> CliResult {
    let mut client = connect()?;
    let microphones = list_microphones(&mut client)?;
    let devices: Vec<DeviceInfo> = microphones
        .iter()
        .map(|microphone| DeviceInfo::known(Direction::Capture, &microphone.id, &microphone.name))
        .collect();
    let device = find_device(&devices, Direction::Capture, name)?;
    // Subscribed first, to see the change happen.
    client.request(RequestBody::Subscribe { meters: false })?;
    let reply = client.request(RequestBody::ChooseMicrophone {
        microphone_id: device.id.clone(),
    })?;
    print_warnings(done(reply)?);
    let state = settle(&mut client, |microphone| {
        microphone.chosen.as_deref() == Some(device.name.as_str())
            && !matches!(&microphone.status, Status::Running { input, .. } if *input != device.name)
    })?;
    print_field("Microphone", chosen_text(&state.microphone));
    print_field("Voice", voice_text(&state.microphone));
    Ok(())
}

/// Whether the service handles a microphone at all: none (it opens none, warns about nothing),
/// or the Windows default one, on.
fn microphone_used(used: bool) -> CliResult {
    let mut client = connect()?;
    client.request(RequestBody::Subscribe { meters: false })?;
    print_warnings(done(client.request(RequestBody::SetMicrophoneUsed { used })?)?);
    let state = settle(&mut client, |microphone| (microphone.status != Status::Unused) == used)?;
    if used {
        print_field("Microphone", chosen_text(&state.microphone));
    }
    print_field("Voice", voice_text(&state.microphone));
    Ok(())
}

fn microphone_on(on: bool) -> CliResult {
    let mut client = connect()?;
    client.request(RequestBody::Subscribe { meters: false })?;
    print_warnings(done(client.request(RequestBody::SetMicrophoneOn { on })?)?);
    let state = settle(&mut client, |microphone| microphone.on == on)?;
    print_field("Voice", voice_text(&state.microphone));
    Ok(())
}

fn bypass(on: bool) -> CliResult {
    let mut client = connect()?;
    done(client.request(RequestBody::SetBypass { on })?)?;
    let state = current_state(&mut client)?;
    print_field("Bypass", bypass_text(on));
    if !state.microphone.on {
        println!("The microphone is off: this applies once it is on.");
    }
    Ok(())
}

fn mute(on: bool) -> CliResult {
    let mut client = connect()?;
    done(client.request(RequestBody::SetMicrophoneMuted { on })?)?;
    print_field("Muted", muted_text(current_state(&mut client)?.microphone.muted));
    Ok(())
}

/// The user hears their microphone in their headphones; `volume`: 5 to 100 (as it was, without).
fn own_voice(on: bool, volume: Option<&str>) -> CliResult {
    let volume = match volume {
        Some(volume) => Some(
            volume
                .parse()
                .ok()
                .filter(|volume| (5..=100).contains(volume))
                .ok_or("the volume goes from 5 to 100")?,
        ),
        None => None,
    };
    let mut client = connect()?;
    let kept = current_state(&mut client)?
        .microphone
        .headset
        .map_or(50, |headset| headset.own_voice.volume);
    let volume = volume.unwrap_or(kept);
    print_warnings(done(client.request(RequestBody::SetOwnVoice { on, volume })?)?);
    print_field("Own voice", own_voice_text(&current_state(&mut client)?.microphone));
    Ok(())
}

/// `service voice [<voice>|off [<pitch> <timbre> [<strength>]]]`: the voice changer.
fn voice(words: &[&str]) -> CliResult {
    let number = |word: &str| word.parse::<i8>().map_err(|_| "semitones go from -12 to 12");
    let (voice, moved) = match words {
        [] => {
            println!("off (the user's own voice), {}", DISGUISES.join(", "));
            print_field("Fun voice", disguise_text(&current_state(&mut connect()?)?.microphone));
            return Ok(());
        }
        [voice] => (*voice, (0, 0, 100)),
        [voice, pitch, timbre] => (*voice, (number(pitch)?, number(timbre)?, 100)),
        [voice, pitch, timbre, strength] => {
            let strength = strength.parse().map_err(|_| "the strength goes from 20 to 150")?;
            (*voice, (number(pitch)?, number(timbre)?, strength))
        }
        _ => return Err(usage_error()),
    };
    let (pitch, timbre, strength) = moved;
    let disguise = (voice != "off").then(|| Disguise {
        voice: voice.to_owned(),
        pitch,
        timbre,
        strength,
    });
    let mut client = connect()?;
    print_warnings(done(client.request(RequestBody::SetDisguise { disguise })?)?);
    print_field("Fun voice", disguise_text(&current_state(&mut client)?.microphone));
    Ok(())
}

fn disguise_text(microphone: &MicrophoneState) -> String {
    match &microphone.disguise {
        Some(worn) => format!(
            "{} (pitch {:+}, timbre {:+}, strength {} %)",
            worn.voice, worn.pitch, worn.timbre, worn.strength
        ),
        None => "the user's own".to_owned(),
    }
}

fn autostart(on: bool) -> CliResult {
    let mut client = connect()?;
    done(client.request(RequestBody::SetAutostart { on })?)?;
    print_field("Autostart", autostart_text(on));
    Ok(())
}

fn taskbar_battery(on: bool) -> CliResult {
    let mut client = connect()?;
    done(client.request(RequestBody::SetTaskbarBattery { on })?)?;
    print_field("Batteries", taskbar_battery_text(on));
    Ok(())
}

/// To the main thread of `watch`. A state is a few hundred bytes, and only a few go through the
/// queue per second: boxing them would gain nothing.
#[allow(clippy::large_enum_variant)]
enum Watched {
    Service(Result<Event, ClientError>),
    Key(char),
    /// Ctrl+C.
    Quit,
}

/// Prints each change of the service's state as it comes (and its levels, with `meters`) until
/// q, Esc or Ctrl+C, or until the service stops. The main thread sleeps on one queue, fed by a
/// thread reading the channel, a thread reading the keys and Ctrl+C.
fn watch(meters: bool) -> CliResult {
    let mut client = connect()?;
    client.request(RequestBody::Subscribe { meters })?;
    println!(
        "Rigsapp's service (version {}): its changes as they come. q quits.",
        client.service_version()
    );

    let (sender, events) = mpsc::channel();
    let service = sender.clone();
    // The thread owns the client (moved into it); it ends with the channel, or with the
    // program (a thread still blocked on a read does not keep the program running).
    thread::spawn(move || {
        loop {
            let event = match client.next_event(None) {
                Ok(Some(event)) => Ok(event),
                Ok(None) => continue,
                Err(error) => Err(error),
            };
            let gone = event.is_err();
            if service.send(Watched::Service(event)).is_err() || gone {
                return;
            }
        }
    });
    let keys = sender.clone();
    thread::spawn(move || {
        while let Ok(Some(key)) = console::read_key() {
            if keys.send(Watched::Key(key)).is_err() {
                return;
            }
        }
    });
    console::on_ctrl_c(move || {
        let _ = sender.send(Watched::Quit);
    })?;

    let started = Instant::now();
    let mut previous: Option<State> = None;
    // The service said it stops (Quit…): the pipe closing next is not a crash.
    let mut stopping = false;
    // A meter line on screen, waiting to be rewritten: a change starts a new line.
    let mut meter_line_open = false;
    fn end_meter_line(open: &mut bool) {
        if std::mem::take(open) {
            println!();
        }
    }
    let result = loop {
        match events.recv() {
            Ok(Watched::Service(Ok(Event::State(state)))) => {
                let lines = changes(previous.as_ref(), &state);
                if !lines.is_empty() {
                    end_meter_line(&mut meter_line_open);
                    let time = format!("+{:.1} s", started.elapsed().as_secs_f64());
                    for (label, value) in lines {
                        println!("{time:>9}  {label:<12}{value}");
                    }
                }
                previous = Some(*state);
            }
            Ok(Watched::Service(Ok(Event::Meter(meter)))) => {
                print!("\r{:<METER_WIDTH$}", meter_text(&meter));
                let _ = std::io::stdout().flush();
                meter_line_open = true;
            }
            Ok(Watched::Service(Ok(Event::Stopping))) => stopping = true,
            Ok(Watched::Service(Err(ClientError::Closed))) => {
                end_meter_line(&mut meter_line_open);
                if stopping {
                    println!("Rigsapp's service stopped.");
                } else {
                    println!("Rigsapp's service is gone without saying it stops (a crash? its log may say).");
                }
                break Ok(());
            }
            Ok(Watched::Service(Err(error))) => break Err(error.into()),
            Ok(Watched::Key('q' | 'Q' | '\u{1b}') | Watched::Quit) | Err(_) => break Ok(()),
            // The quick levels are for a level meter on screen (Rigsapp's window).
            Ok(Watched::Service(Ok(Event::Levels(_) | Event::Unknown)) | Watched::Key(_)) => {}
        }
    };
    console::clear_ctrl_c();
    end_meter_line(&mut meter_line_open);
    result
}

fn start() -> CliResult {
    match Client::connect(&client_name()) {
        Ok(client) => {
            println!("Rigsapp's service already runs ({}).", running_text(&client));
            return Ok(());
        }
        Err(ClientError::NotRunning) => {
            if let Some(error) = silent_service() {
                return Err(error);
            }
        }
        Err(error) => return Err(error.into()),
    }
    let program = std::env::current_exe()?.with_file_name(SERVICE_PROGRAM);
    if !program.is_file() {
        return Err(format!("{} not found: it is built next to rigsapp-cli.exe", program.display()).into());
    }
    // Its own process: it keeps running once this one ends (it has no console to share).
    let mut child = Command::new(&program)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("cannot start {}: {error}", program.display()))?;
    let deadline = Instant::now() + START_TIME;
    loop {
        match Client::connect(&client_name()) {
            Ok(client) => {
                println!("Rigsapp's service started ({}).", running_text(&client));
                return Ok(());
            }
            Err(ClientError::NotRunning) => {}
            Err(error) => return Err(error.into()),
        }
        if let Some(exit) = child.try_wait()? {
            return Err(format!("the service stopped at once ({exit}): see its log, {SERVICE_LOG}").into());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "the service runs (process {}) but did not open its local channel in {} s: see its log, \
                 {SERVICE_LOG}",
                child.id(),
                START_TIME.as_secs()
            )
            .into());
        }
        thread::sleep(START_RETRY);
    }
}

fn stop() -> CliResult {
    // Any version: `quit` reads the same in all of them (a service from an older build is
    // stopped before the new one starts).
    let mut client = match Client::connect_any_version(&client_name()) {
        Ok(client) => client,
        Err(ClientError::NotRunning) => {
            if let Some(error) = silent_service() {
                return Err(error);
            }
            println!("Rigsapp's service is not running.");
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    let process_id = client.service_process_id();
    match client.request(RequestBody::Quit) {
        // Closed: it stopped before its reply came through.
        Ok(_) | Err(ClientError::Closed) => {}
        Err(error) => return Err(error.into()),
    }
    // It closes the channel first, then stops the voice: the process' end is the real one (a
    // `service start` right after would otherwise find the old one still there).
    match process_id {
        Some(id) => {
            drop(client);
            if !process_list::wait_for_exit(id, STOP_TIME)? {
                return Err(format!(
                    "the service (process {id}) still runs {} s after being asked to stop",
                    STOP_TIME.as_secs()
                )
                .into());
            }
        }
        None => loop {
            match client.next_event(Some(STOP_TIME)) {
                Err(ClientError::Closed) => break,
                Ok(Some(_)) => {}
                Ok(None) => return Err("the service did not stop in time".into()),
                Err(error) => return Err(error.into()),
            }
        },
    }
    println!("Rigsapp's service stopped.");
    Ok(())
}

fn running_text(client: &Client) -> String {
    match client.service_process_id() {
        Some(id) => format!("version {}, process {id}", client.service_version()),
        None => format!("version {}", client.service_version()),
    }
}

fn current_state(client: &mut Client) -> Result<State, Box<dyn Error>> {
    match client.request(RequestBody::State)? {
        ReplyBody::State(state) => Ok(state),
        other => Err(unexpected(&other)),
    }
}

fn list_microphones(client: &mut Client) -> Result<Vec<Microphone>, Box<dyn Error>> {
    match client.request(RequestBody::Microphones)? {
        ReplyBody::Microphones { microphones } => Ok(microphones),
        other => Err(unexpected(&other)),
    }
}

/// The warnings of a `Done` reply.
fn done(reply: ReplyBody) -> Result<Vec<String>, Box<dyn Error>> {
    match reply {
        ReplyBody::Done { warnings } => Ok(warnings),
        other => Err(unexpected(&other)),
    }
}

fn unexpected(reply: &ReplyBody) -> Box<dyn Error> {
    format!("unexpected answer from the service: {reply:?}").into()
}

fn print_warnings(warnings: Vec<String>) {
    for warning in warnings {
        println!("warning: {warning}");
    }
}

/// The state once a change shows: the first one `wanted` accepts that is not opening the
/// streams, or the last one received after [`SETTLE_TIME`]. Needs a subscription (its first
/// state, the one before the change, comes first).
fn settle(client: &mut Client, wanted: impl Fn(&MicrophoneState) -> bool) -> Result<State, Box<dyn Error>> {
    let deadline = Instant::now() + SETTLE_TIME;
    let mut last = None;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match client.next_event(Some(left))? {
            Some(Event::State(state)) => {
                if wanted(&state.microphone) && state.microphone.status != Status::Starting {
                    return Ok(*state);
                }
                last = Some(*state);
            }
            Some(_) => {}
            None => return last.ok_or_else(|| "the service sent no state".into()),
        }
    }
}

/// The state as labelled lines, the same for `status` and `watch`.
fn state_lines(state: &State) -> Vec<(&'static str, String)> {
    let microphone = &state.microphone;
    let preset = microphone
        .preset
        .as_deref()
        .unwrap_or("(known once the microphone runs)");
    let mut lines = vec![
        ("Microphone", chosen_text(microphone)),
        ("Voice", voice_text(microphone)),
        ("Preset", preset.to_owned()),
        ("Bypass", bypass_text(microphone.bypass)),
        ("Muted", muted_text(microphone.muted)),
        ("Fun voice", disguise_text(microphone)),
        ("Own voice", own_voice_text(microphone)),
        ("Autostart", autostart_text(state.autostart)),
        ("Batteries", taskbar_battery_text(state.taskbar_battery)),
        ("Profile", profile_text(state)),
        ("Devices", devices_text(&state.devices)),
    ];
    for battery in &state.batteries {
        lines.push(("Battery", format!("{}: {}", battery.name, battery_text(battery))));
    }
    lines
}

/// The active profile, and the one of the game in front.
fn profile_text(state: &State) -> String {
    let active = state.profile.as_deref().unwrap_or("(none)");
    match &state.game_profile {
        Some(game) => format!("{game} while its program is in front, then {active}"),
        None => active.to_owned(),
    }
}

/// The lines that differ from `previous` (all of them without one).
fn changes(previous: Option<&State>, state: &State) -> Vec<(&'static str, String)> {
    let before = previous.map(state_lines).unwrap_or_default();
    state_lines(state)
        .into_iter()
        .filter(|line| !before.contains(line))
        .collect()
}

/// The devices of the device base plugged in: "Logitech G502 HERO, Corsair K70 LUX RGB".
fn devices_text(devices: &[rigsapp_ipc::Device]) -> String {
    if devices.is_empty() {
        return "(none)".to_owned();
    }
    devices
        .iter()
        .map(|device| device.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn chosen_text(microphone: &MicrophoneState) -> String {
    microphone.chosen.clone().unwrap_or_else(|| "(none chosen)".to_owned())
}

fn voice_text(microphone: &MicrophoneState) -> String {
    match &microphone.status {
        Status::Unused => "not used: Rigsapp handles no microphone (`rigsapp-cli service mic enable`)".to_owned(),
        Status::Off => "off".to_owned(),
        Status::Starting => "starting".to_owned(),
        Status::Running { input, output } => format!("on: {input} → {output}"),
        Status::Problem { problem } => format!("not running: {problem}"),
        Status::Unknown => "unknown (the service is newer than this program)".to_owned(),
    }
}

fn bypass_text(on: bool) -> String {
    if on {
        "on: the microphone goes out untouched".to_owned()
    } else {
        "off".to_owned()
    }
}

fn muted_text(muted: bool) -> String {
    if muted {
        "yes: no program hears the microphone".to_owned()
    } else {
        "no".to_owned()
    }
}

fn own_voice_text(microphone: &MicrophoneState) -> String {
    match microphone.headset.as_deref() {
        Some(headset) if headset.own_voice.on => {
            let own = &headset.own_voice;
            let how = match (&own.problem, own.playing) {
                (Some(problem), _) => format!("not playing: {problem}"),
                (None, true) => format!("to {}", headset.output.as_deref().unwrap_or("the headphones")),
                (None, false) => "not playing now".to_owned(),
            };
            format!("on at {} %, {how}", own.volume)
        }
        _ => "off".to_owned(),
    }
}

fn taskbar_battery_text(on: bool) -> String {
    if on {
        "written in the taskbar".to_owned()
    } else {
        "an icon each".to_owned()
    }
}

fn autostart_text(on: bool) -> String {
    if on {
        "on: starts with Windows".to_owned()
    } else {
        "off".to_owned()
    }
}

fn meter_text(meter: &Meter) -> String {
    format!(
        "  in {:>6}  out {:>6} {}  buffer {:>3.0} ms  CPU {:>4.1} %",
        level(meter.input_dbfs),
        level(meter.output_dbfs),
        bar(meter.output_dbfs),
        meter.buffer_ms,
        meter.load * 100.0,
    )
}

#[cfg(test)]
mod tests {
    use rigsapp_ipc::protocol::SILENCE_DBFS;

    use super::*;

    fn state(status: Status) -> State {
        State {
            microphone: MicrophoneState {
                on: status != Status::Off,
                bypass: false,
                chosen: Some("Microphone (Yeti Classic)".to_owned()),
                preset: Some("voice-clean".to_owned()),
                preset_revision: 0,
                status,
                can_undo: false,
                muted: false,
                disguise: None,
                headset: None,
            },
            autostart: false,
            taskbar_battery: false,
            profile: None,
            game_profile: None,
            batteries: Vec::new(),
            devices: Vec::new(),
            inventory: Vec::new(),
            mouse_revision: 0,
            keyboard_revision: 0,
            headset_revision: 0,
            setup_revision: 0,
            logitech: Vec::new(),
            logitech_revision: 0,
            cooling: false,
            decks: Vec::new(),
            deck_revision: 0,
            sounds_revision: 0,
            sounds_playing: Vec::new(),
            lamps: rigsapp_ipc::LampsState::default(),
            equalizer: rigsapp_ipc::EqualizerState::default(),
            mix_rules: rigsapp_core::mix_rules::MixRules::default(),
            habits: rigsapp_core::habits::Habits::default(),
            lights: rigsapp_ipc::protocol::LightsState::default(),
        }
    }

    fn running() -> Status {
        Status::Running {
            input: "Microphone (Yeti Classic)".to_owned(),
            output: "CABLE Input (VB-Audio Virtual Cable)".to_owned(),
        }
    }

    #[test]
    fn batteries_get_a_line_each() {
        let mut state = state(running());
        state.batteries = vec![rigsapp_ipc::Battery {
            name: "G502 X LIGHTSPEED".to_owned(),
            kind: Some("mouse".to_owned()),
            via: "USB Receiver, slot 1".to_owned(),
            twin: false,
            connected: true,
            percent: Some(87),
            estimated: false,
            coarse: None,
            charging: rigsapp_ipc::Charge::Discharging,
        }];
        assert_eq!(
            state_lines(&state).last(),
            Some(&("Battery", "G502 X LIGHTSPEED: 87%, discharging".to_owned()))
        );
    }

    #[test]
    fn the_state_reads_as_lines() {
        assert_eq!(
            state_lines(&state(running())),
            [
                ("Microphone", "Microphone (Yeti Classic)".to_owned()),
                (
                    "Voice",
                    "on: Microphone (Yeti Classic) → CABLE Input (VB-Audio Virtual Cable)".to_owned()
                ),
                ("Preset", "voice-clean".to_owned()),
                ("Bypass", "off".to_owned()),
                ("Muted", "no".to_owned()),
                ("Fun voice", "the user's own".to_owned()),
                ("Own voice", "off".to_owned()),
                ("Autostart", "off".to_owned()),
                ("Batteries", "an icon each".to_owned()),
                ("Profile", "(none)".to_owned()),
                ("Devices", "(none)".to_owned()),
            ]
        );
        let mut plugged = state(Status::Off);
        plugged.devices = vec![rigsapp_ipc::Device {
            id: "g502".to_owned(),
            name: "Logitech G502 HERO".to_owned(),
            kind: "mouse".to_owned(),
        }];
        assert!(state_lines(&plugged).contains(&("Devices", "Logitech G502 HERO".to_owned())));
        let mut first_start = state(Status::Problem {
            problem: "VB-CABLE is not installed".to_owned(),
        });
        first_start.microphone.chosen = None;
        first_start.microphone.preset = None;
        let lines = state_lines(&first_start);
        assert_eq!(lines[0].1, "(none chosen)");
        assert_eq!(lines[1].1, "not running: VB-CABLE is not installed");
        assert_eq!(lines[2].1, "(known once the microphone runs)");
        assert_eq!(voice_text(&state(Status::Off).microphone), "off");
        assert_eq!(voice_text(&state(Status::Starting).microphone), "starting");
        assert!(voice_text(&state(Status::Unused).microphone).starts_with("not used"));
    }

    #[test]
    fn only_what_changed_is_shown() {
        let off = state(Status::Off);
        assert_eq!(changes(None, &off).len(), 11, "everything the first time");
        assert!(changes(Some(&off), &off).is_empty());

        let mut bypassed = state(running());
        bypassed.microphone.bypass = true;
        assert_eq!(
            changes(Some(&off), &bypassed),
            [
                (
                    "Voice",
                    "on: Microphone (Yeti Classic) → CABLE Input (VB-Audio Virtual Cable)".to_owned()
                ),
                ("Bypass", "on: the microphone goes out untouched".to_owned()),
            ]
        );
    }

    #[test]
    fn levels_read_like_audio_monitor() {
        let meter = Meter {
            input_dbfs: -25.04,
            output_dbfs: SILENCE_DBFS,
            buffer_ms: 25.2,
            load: 0.017,
        };
        assert_eq!(
            meter_text(&meter),
            "  in  -25.0  out   -inf [..........]  buffer  25 ms  CPU  1.7 %"
        );
        assert!(meter_text(&meter).len() <= METER_WIDTH);
    }
}
