//! `rigsapp-cli audio clip`: records a take of the microphone (into memory only, never to
//! disk), then plays it in a loop through a preset to the headphones. Saving the preset file
//! is heard at once on the same words; `b` compares with the take as it was recorded.
//!
//! The main thread blocks on one queue, fed by the recorder, the player, the key thread, the
//! folder watch and Ctrl+C: nothing polls.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use rigsapp_audio::clip::{self, Clip, ClipPlayer, MAX_CLIP, PlayerEvent};
use rigsapp_audio::preset::{DEFAULT_PRESET, Origin, Preset, PresetSource, find_preset, user_preset_dir};
use rigsapp_audio::settings::Settings;
use rigsapp_audio::{DeviceInfo, Direction, SAMPLE_RATE, default_device, find_device, list_devices};
use rigsapp_core::console;
use rigsapp_core::folder_watch::FolderWatch;

use crate::CliResult;
use crate::device::print_field;

/// Without `--seconds`.
const DEFAULT_SECONDS: f64 = 5.0;
/// The shortest take worth playing.
const MIN_SECONDS: f64 = 1.0;
/// Below this, the take is most likely silence (a muted microphone).
const QUIET_PEAK_DBFS: f32 = -50.0;
/// An editor writes a file in several steps: one reload once they are done.
const SAVE_SETTLE: Duration = Duration::from_millis(300);

/// To the main thread.
enum Event {
    Recorded(Result<Clip, rigsapp_audio::Error>),
    Player(PlayerEvent),
    PresetSaved,
    Key(char),
    /// Ctrl+C.
    Quit,
}

pub(super) fn clip(
    seconds: Option<f64>,
    input: Option<&str>,
    output: Option<&str>,
    preset_query: Option<&str>,
) -> CliResult {
    let seconds = seconds.unwrap_or(DEFAULT_SECONDS);
    let longest = MAX_CLIP.as_secs_f64();
    if !(MIN_SECONDS..=longest).contains(&seconds) {
        return Err(format!("--seconds: from {MIN_SECONDS} to {longest}").into());
    }
    let devices = list_devices()?;
    let microphone = match input {
        Some(query) => find_device(&devices, Direction::Capture, query)?,
        None => default_device(&devices, Direction::Capture)?,
    };
    let headphones = match output {
        Some(query) => find_device(&devices, Direction::Render, query)?,
        None => default_device(&devices, Direction::Render)?,
    };
    if headphones.is_virtual_cable() {
        return Err(format!(
            "{} carries sound to other programs: the take is for your ears. Choose headphones with --output <name>.",
            headphones.name
        )
        .into());
    }
    let query = preset_query.map_or_else(|| microphone_preset(microphone), str::to_owned);
    let user_dir = user_preset_dir();
    let source = find_preset(&query, user_dir.as_deref())?;
    let mut preset = source.load(SAMPLE_RATE as f32)?;

    print_field("Microphone", &microphone.name);
    print_field("Output", &headphones.name);
    print_field("Preset", format!("{} ({})", source.name, source.origin));
    println!();

    let (sender, events) = mpsc::channel::<Event>();
    let quit = sender.clone();
    console::on_ctrl_c(move || {
        let _ = quit.send(Event::Quit);
    })?;
    spawn_key_reader(sender.clone());

    let take = match record(microphone, seconds, &sender, &events) {
        Ok(Some(take)) => take,
        ended => {
            console::clear_ctrl_c();
            return ended.map(drop).map_err(Into::into);
        }
    };
    let peak = take.peak_dbfs();
    println!(
        "Recorded {:.1} s (loudest: {peak:.0} dBFS).",
        take.duration().as_secs_f64()
    );
    if peak < QUIET_PEAK_DBFS {
        println!("Almost nothing was heard: is the microphone muted, or turned down?");
    }

    let player_events = sender.clone();
    let started = ClipPlayer::start(Arc::new(take), headphones, &preset, false, move |event| {
        let _ = player_events.send(Event::Player(event));
    });
    let mut player = started.inspect_err(|_| console::clear_ctrl_c())?;
    if let Some(folder) = watched_folder(&source, user_dir.as_deref()) {
        spawn_folder_watcher(&folder, sender.clone());
    }

    let mut bypassed = false;
    let mut result = Ok(());
    while let Ok(event) = events.recv() {
        match event {
            Event::Player(PlayerEvent::Playing { output }) => {
                println!("Playing it in a loop to {output}.");
                println!("Keys: b bypass (the take as recorded), r reload the preset, q quit.");
                println!("Saving the preset file reloads it: the change is heard at once on the take.");
            }
            Event::Player(PlayerEvent::Failed(error)) => {
                result = Err(error.into());
                break;
            }
            Event::Key('b' | 'B') => {
                bypassed = !bypassed;
                player.set_bypass(bypassed);
                println!(
                    "{}",
                    if bypassed {
                        "Bypass on: the take as recorded."
                    } else {
                        "Bypass off: the take through the preset."
                    }
                );
            }
            Event::Key('r' | 'R') | Event::PresetSaved => match reload(&query, user_dir.as_deref()) {
                Ok(new) if new == preset => {}
                Ok(new) => match player.apply_preset(&new) {
                    Ok(()) => {
                        println!("Preset reloaded.");
                        preset = new;
                    }
                    Err(error) => println!("Preset not reloaded: {error}"),
                },
                Err(error) => println!("Preset not reloaded (the take goes on as before): {error}"),
            },
            Event::Key('q' | 'Q' | '\u{1b}') | Event::Quit => break,
            Event::Key(_) | Event::Recorded(_) => {}
        }
    }
    console::clear_ctrl_c();
    // Stops the player; the take goes with it (nothing else holds it).
    drop(player);
    println!("The take is gone: it was only ever in memory.");
    result
}

/// Records on a thread of its own, while this one waits for a key (stop sooner) or the end:
/// `None` if Ctrl+C or q ended it.
fn record(
    microphone: &DeviceInfo,
    seconds: f64,
    sender: &mpsc::Sender<Event>,
    events: &mpsc::Receiver<Event>,
) -> Result<Option<Clip>, rigsapp_audio::Error> {
    println!("Recording {seconds:.0} s: speak now (any key stops sooner)…");
    let stop = Arc::new(AtomicBool::new(false));
    let recorder = {
        let microphone = microphone.clone();
        let stop = Arc::clone(&stop);
        let sender = sender.clone();
        thread::spawn(move || {
            let take = clip::record(&microphone, Duration::from_secs_f64(seconds), &stop);
            let _ = sender.send(Event::Recorded(take));
        })
    };
    let mut cancelled = false;
    let take = loop {
        match events.recv() {
            Ok(Event::Recorded(take)) => break take,
            Ok(Event::Key(key)) => {
                cancelled |= matches!(key, 'q' | 'Q' | '\u{1b}');
                stop.store(true, Ordering::Relaxed);
            }
            Ok(Event::Quit) => {
                cancelled = true;
                stop.store(true, Ordering::Relaxed);
            }
            Ok(_) => {}
            Err(_) => return Ok(None),
        }
    };
    let _ = recorder.join();
    let take = take?;
    if cancelled {
        return Ok(None);
    }
    if take.duration().as_secs_f64() < MIN_SECONDS * 0.5 {
        return Err(rigsapp_audio::Error::NoData(
            "the take is too short to be played".to_owned(),
        ));
    }
    Ok(Some(take))
}

/// The preset chosen for this microphone (`audio use`), else the default.
fn microphone_preset(microphone: &DeviceInfo) -> String {
    Settings::path()
        .and_then(|path| Settings::load(&path).ok())
        .and_then(|settings| settings.choice_for(microphone).map(|chosen| chosen.preset.clone()))
        .unwrap_or_else(|| DEFAULT_PRESET.to_owned())
}

fn reload(query: &str, user_dir: Option<&Path>) -> Result<Preset, rigsapp_audio::Error> {
    find_preset(query, user_dir)?.load(SAMPLE_RATE as f32)
}

/// Where saving changes the preset: its file's folder, or the user's preset folder (where a
/// preset of the same name would replace a built-in one).
fn watched_folder(source: &PresetSource, user_dir: Option<&Path>) -> Option<PathBuf> {
    let folder = match &source.origin {
        Origin::File(path) | Origin::User(path) => path.parent().map(Path::to_path_buf),
        Origin::BuiltIn(_) => user_dir.map(Path::to_path_buf),
    }?;
    folder.is_dir().then_some(folder)
}

fn spawn_folder_watcher(folder: &Path, events: mpsc::Sender<Event>) {
    let Ok(mut watch) = FolderWatch::new(folder) else {
        return;
    };
    thread::spawn(move || {
        while watch.wait_settled(SAVE_SETTLE).is_ok() {
            if events.send(Event::PresetSaved).is_err() {
                return;
            }
        }
    });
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
