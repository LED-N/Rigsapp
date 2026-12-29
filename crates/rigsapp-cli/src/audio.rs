//! `rigsapp-cli audio …`: microphones and outputs, recordings, the voice processing chain and its
//! presets, the live voice (`live`) and a take played in a loop (`clip`).

mod clip;
pub(crate) mod live;

use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rigsapp_audio::analysis::{self, Analysis, OCTAVE_BANDS, mono_mix};
use rigsapp_audio::capture_check::{PlayMode, Verdict};
use rigsapp_audio::chain::Chain;
use rigsapp_audio::headphones::Surround;
use rigsapp_audio::level::{LevelMeter, SILENCE_DBFS};
use rigsapp_audio::preset::{
    self, BUILTIN_PRESETS, DEFAULT_PRESET, Origin, PresetSource, find_preset, list_presets, user_preset_dir,
};
use rigsapp_audio::settings::Settings;
use rigsapp_audio::wav::{self, SampleFormat, WavSpec, WavWriter};
use rigsapp_audio::{
    Capture, DeviceInfo, Direction, SAMPLE_RATE, SessionWatch, Volume, check_program_capture, default_device,
    device_volume, find_device, list_devices, set_device_muted, set_device_volume, set_sidetone, set_surround,
    sidetone, surround, virtual_cable_input,
};
use rigsapp_core::process_list;

use crate::args::Args;
use crate::device::print_field;
use crate::{CliResult, usage_error};

/// Longest recording `audio record` accepts.
const MAX_RECORD_SECONDS: f64 = 3600.0;

/// Audio Windows keeps for the recorder if it falls behind (writing to disk, printing).
const RECORD_BUFFER: Duration = Duration::from_millis(200);

/// Window over which the noise floor is measured.
const NOISE_WINDOW_MS: u32 = 50;

/// Block size of `audio process`: 10 ms, what Windows usually hands over live.
const PROCESS_BLOCK: usize = 480;

pub fn run(words: &[&str]) -> CliResult {
    let mut args = Args::new(words);
    let ids = args.flag("--ids");
    let overwrite = args.flag("--overwrite");
    let input: Option<String> = args.option("--input")?;
    let output: Option<String> = args.option("--output")?;
    let preset_name: Option<String> = args.option("--preset")?;
    let seconds: Option<f64> = args.option("--seconds")?;
    let preset_name = preset_name.as_deref();
    match args.positionals()?.as_slice() {
        [] | ["devices"] => devices(ids),
        ["record", seconds, file] => record(seconds, Path::new(file), input.as_deref()),
        ["process", file] => process(Path::new(file), None, preset_name, overwrite),
        ["process", file, output] => process(Path::new(file), Some(Path::new(output)), preset_name, overwrite),
        ["analyze" | "analyse", file] => analyze(Path::new(file)),
        ["presets"] => presets(),
        ["presets", "show", name] => show_preset(name),
        ["presets", "copy", name, new_name] => copy_preset(name, new_name),
        ["use"] => show_choices(),
        ["use", preset] => choose_preset(preset, input.as_deref()),
        ["monitor"] => live::live(live::Mode::Monitor, input.as_deref(), output.as_deref(), preset_name),
        ["run"] => live::live(live::Mode::Run, input.as_deref(), output.as_deref(), preset_name),
        ["clip"] => clip::clip(seconds, input.as_deref(), output.as_deref(), preset_name),
        ["surround", change @ ..] => surround_of(output.as_deref(), change),
        ["sidetone", change @ ..] => sidetone_of(output.as_deref(), change),
        ["volume", change @ ..] => volume(input.as_deref(), output.as_deref(), change),
        ["capture-check"] => capture_check(output.as_deref()),
        _ => Err(usage_error()),
    }
}

fn output_named(name: Option<&str>) -> Result<DeviceInfo, Box<dyn std::error::Error>> {
    let devices = list_devices()?;
    let device = match name {
        Some(name) => find_device(&devices, Direction::Render, name)?,
        None => default_device(&devices, Direction::Render)?,
    };
    Ok(device.clone())
}

const SURROUNDS: [(&str, Surround); 4] = [
    ("off", Surround::Off),
    ("sonic", Surround::Sonic),
    ("dolby", Surround::Dolby),
    ("dts", Surround::Dts),
];

/// Windows' own spatial sound for one output, shown or changed.
fn surround_of(output: Option<&str>, change: &[&str]) -> CliResult {
    let device = output_named(output)?;
    match change {
        [] => {}
        [name] => {
            let (_, wanted) = SURROUNDS
                .into_iter()
                .find(|(known, _)| known == name)
                .ok_or_else(usage_error)?;
            set_surround(&device.id, wanted)?;
        }
        _ => return Err(usage_error()),
    }
    let state = surround(&device.id)?;
    println!(
        "{}: {:?} (offered by Windows: {:?})",
        device.name, state.now, state.offered
    );
    Ok(())
}

/// The own voice of a USB headset, by the control Windows found in it.
fn sidetone_of(output: Option<&str>, change: &[&str]) -> CliResult {
    let device = output_named(output)?;
    let now = sidetone(&device.id)?.ok_or("Windows finds no own-voice level in this output")?;
    let wanted = match change {
        [] => None,
        ["mute"] => Some(Volume { muted: true, ..now }),
        ["unmute"] => Some(Volume { muted: false, ..now }),
        [level] => Some(Volume {
            level: level
                .parse()
                .ok()
                .filter(|level| *level <= 100)
                .ok_or("the volume goes from 0 to 100")?,
            muted: false,
        }),
        _ => return Err(usage_error()),
    };
    if let Some(wanted) = wanted {
        set_sidetone(&device.id, wanted)?;
    }
    let now = sidetone(&device.id)?.unwrap_or(now);
    println!(
        "{}: {}%{}",
        device.name,
        now.level,
        if now.muted { ", muted" } else { "" }
    );
    Ok(())
}

/// The volume of a whole microphone or output (default: the Windows default output), shown or
/// changed for every program. Without a name nor a change: all of them.
fn volume(input: Option<&str>, output: Option<&str>, change: &[&str]) -> CliResult {
    let devices = list_devices()?;
    let chosen = match (input, output) {
        (Some(_), Some(_)) => return Err("--input or --output, not both".into()),
        (Some(name), None) => vec![find_device(&devices, Direction::Capture, name)?],
        (None, Some(name)) => vec![find_device(&devices, Direction::Render, name)?],
        (None, None) if change.is_empty() => devices.iter().collect(),
        (None, None) => vec![default_device(&devices, Direction::Render)?],
    };
    for device in &chosen {
        match change {
            [] => {}
            ["mute"] => set_device_muted(&device.id, true)?,
            ["unmute"] => set_device_muted(&device.id, false)?,
            [level] => {
                let level = level.parse().ok().filter(|level| *level <= 100);
                set_device_volume(&device.id, level.ok_or("the volume goes from 0 to 100")?)?;
            }
            _ => return Err(usage_error()),
        }
        let volume = device_volume(&device.id)?;
        println!(
            "{:<44} {:>3} %{}",
            device.name,
            volume.level,
            if volume.muted { ", muted" } else { "" }
        );
    }
    Ok(())
}

fn devices(ids: bool) -> CliResult {
    let devices = list_devices()?;
    for (direction, title) in [
        (Direction::Capture, "Microphones and other inputs:"),
        (Direction::Render, "Outputs:"),
    ] {
        println!("{title}");
        let mut any = false;
        for device in devices.iter().filter(|device| device.direction == direction) {
            any = true;
            let format = device.mix_format.map_or_else(
                || "format unknown".to_owned(),
                |format| format!("{} Hz, {} ch", format.sample_rate, format.channels),
            );
            println!("  {:<44} {:<16} {}", device.name, format, default_marks(device));
            if ids {
                println!("      {}", device.id);
            }
        }
        if !any {
            println!("  (none)");
        }
    }
    let cable_in = devices.iter().any(|device| {
        device.direction == Direction::Render && device.is_virtual_cable() && device.name.starts_with("CABLE Input")
    });
    let cable_out = devices.iter().any(|device| {
        device.direction == Direction::Capture && device.is_virtual_cable() && device.name.starts_with("CABLE Output")
    });
    println!();
    if cable_in && cable_out {
        println!("Virtual cable: VB-CABLE is installed. Rigsapp will play the processed voice into");
        println!("\"CABLE Input\"; voice chat and streaming programs then use \"CABLE Output\" as microphone.");
    } else {
        println!("Virtual cable: VB-CABLE is not installed. It carries the processed voice to other");
        println!("programs (Discord, OBS…): donationware by VB-Audio, www.vb-cable.com.");
    }
    Ok(())
}

/// Plays a quiet tone into the output, in shared then exclusive mode, and says whether a capture
/// of the program's sound (what Discord sends when sharing a whole screen) gets it.
fn capture_check(output: Option<&str>) -> CliResult {
    let devices = list_devices()?;
    let device = match output {
        Some(query) => find_device(&devices, Direction::Render, query)?,
        None => virtual_cable_input(&devices).ok_or("VB-CABLE is not installed: name an output with --output")?,
    };
    print_field("Output", &device.name);
    println!("A quiet 1 kHz tone (-30 dBFS) plays into it for 1.5 s, twice. Whoever records it hears");
    println!("the tone (Discord in a call, for \"CABLE Input\"): leave the voice channels first.");
    println!();
    let mut verdicts = Vec::new();
    for (mode, name) in [
        (PlayMode::Shared, "Shared mode (as Rigsapp plays today)"),
        (PlayMode::Exclusive, "Exclusive mode"),
    ] {
        println!("{name}:");
        match check_program_capture(&device.id, mode) {
            Ok(check) => {
                let level =
                    |dbfs: Option<f32>| dbfs.map_or_else(|| "nothing".to_owned(), |dbfs| format!("{dbfs:.1} dBFS"));
                println!("  {}", check.format);
                println!(
                    "  Tone in the capture of the program's sound: {} (before it: {})",
                    level(check.playing_dbfs),
                    level(check.before_dbfs)
                );
                let verdict = check.verdict();
                println!(
                    "  {}",
                    match verdict {
                        Verdict::Captured => "CAPTURED: a program recording every program gets it.",
                        Verdict::NotCaptured => "Not captured.",
                        Verdict::Unknown => "Unknown: the capture delivered nothing.",
                    }
                );
                verdicts.push((mode, Some(verdict)));
            }
            Err(error) => {
                println!("  Not played: {error}");
                if mode == PlayMode::Exclusive {
                    print_programs_on(device);
                }
                verdicts.push((mode, None));
            }
        }
        println!();
    }
    match verdicts.as_slice() {
        [(_, Some(Verdict::Captured)), (_, Some(Verdict::NotCaptured))] => {
            println!("Exclusive mode escapes the capture: Discord sharing a whole screen would not send it.");
        }
        [(_, Some(Verdict::Captured)), (_, Some(Verdict::Captured))] => {
            println!("Both modes are captured: only the way the screen is shared can avoid it.");
        }
        _ => println!("Inconclusive: see above."),
    }
    Ok(())
}

/// The programs with a stream open on `device` (exclusive mode needs it alone).
fn print_programs_on(device: &DeviceInfo) {
    let Ok(sessions) = SessionWatch::new(&device.id).and_then(|watch| watch.sessions()) else {
        return;
    };
    let processes = process_list::running_processes().unwrap_or_default();
    for session in &sessions {
        let name = if session.system_sounds {
            "Windows system sounds".to_owned()
        } else {
            processes
                .iter()
                .find(|process| process.id == session.process_id)
                .map_or_else(
                    || format!("process {}", session.process_id),
                    |process| process.name.clone(),
                )
        };
        let state = if session.playing { "playing" } else { "open, silent" };
        println!("  Open on it: {name} ({state})");
    }
}

fn default_marks(device: &DeviceInfo) -> &'static str {
    match (device.default_console, device.default_communications) {
        (true, true) => "default",
        (true, false) => "default (not for calls)",
        (false, true) => "default for calls",
        (false, false) => "",
    }
}

/// Records a microphone as is (no processing) into a 32-bit float WAV file, printing the level
/// every second, then a summary with advice on the microphone's gain.
fn record(seconds: &str, path: &Path, input: Option<&str>) -> CliResult {
    let seconds: f64 = seconds
        .parse()
        .ok()
        .filter(|seconds| *seconds > 0.0 && *seconds <= MAX_RECORD_SECONDS)
        .ok_or_else(|| format!("invalid duration \"{seconds}\" (seconds, up to {MAX_RECORD_SECONDS})"))?;
    let devices = list_devices()?;
    let device = match input {
        Some(query) => find_device(&devices, Direction::Capture, query)?,
        None => default_device(&devices, Direction::Capture)?,
    };
    let channels = device.mix_format.map_or(2, |format| format.channels).clamp(1, 8);
    let mut capture = Capture::open(&device.id, SAMPLE_RATE, channels, RECORD_BUFFER)?;
    let spec = WavSpec {
        sample_rate: SAMPLE_RATE,
        channels,
        format: SampleFormat::Float32,
    };
    let mut writer = WavWriter::create_new(path, spec)?;

    print_field("Microphone", &device.name);
    print_field(
        "Format",
        format!("{SAMPLE_RATE} Hz, {channels} ch, 32-bit float (converted by Windows)"),
    );
    print_field("File", path.display());
    println!("Recording {seconds} s: speak now. Ctrl+C stops early (the file stays readable up to the");
    println!("last second).");

    let channel_count = usize::from(channels);
    let total_frames = (seconds * f64::from(SAMPLE_RATE)).round() as u64;
    let frames_per_second = u64::from(SAMPLE_RATE);
    let noise_window = (SAMPLE_RATE * NOISE_WINDOW_MS / 1000) as usize * channel_count;
    let mut frames = 0u64;
    let mut whole = LevelMeter::default();
    let mut second = LevelMeter::default();
    let mut window = LevelMeter::default();
    let mut noise_floor = f32::INFINITY;
    let mut failure = None;

    let result = capture.run(|samples| {
        let remaining = (total_frames - frames) as usize * channel_count;
        let samples = &samples[..samples.len().min(remaining)];
        if let Err(error) = writer.write(samples) {
            failure = Some(error);
            return ControlFlow::Break(());
        }
        whole.add(samples);
        second.add(samples);
        for chunk in samples.chunks(noise_window) {
            let room = noise_window - window.count() as usize;
            let (now, later) = chunk.split_at(chunk.len().min(room));
            window.add(now);
            if window.count() as usize == noise_window {
                noise_floor = noise_floor.min(window.rms_dbfs());
                window = LevelMeter::default();
                window.add(later);
            }
        }
        let before = frames;
        frames += (samples.len() / channel_count) as u64;
        if frames / frames_per_second > before / frames_per_second || frames >= total_frames {
            let elapsed = frames as f64 / f64::from(SAMPLE_RATE);
            println!(
                "  {elapsed:>6.1} s  peak {:>6.1} dBFS  {}",
                second.peak_dbfs(),
                meter_bar(second.peak_dbfs())
            );
            second = LevelMeter::default();
            if let Err(error) = writer.update_header() {
                failure = Some(error);
                return ControlFlow::Break(());
            }
        }
        if frames >= total_frames {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    let written = writer.frames();
    let finished = writer.finish();
    let stats = result?;
    if let Some(error) = failure {
        return Err(error.into());
    }
    finished?;

    println!();
    print_field("Recorded", format!("{:.1} s", written as f64 / f64::from(SAMPLE_RATE)));
    print_field("Peak", format!("{:.1} dBFS", whole.peak_dbfs()));
    print_field("Average", format!("{:.1} dBFS (RMS)", whole.rms_dbfs()));
    if noise_floor.is_finite() {
        print_field(
            "Noise floor",
            format!("{noise_floor:.1} dBFS (quietest {NOISE_WINDOW_MS} ms)"),
        );
    }
    print_field(
        "Gaps",
        match stats.discontinuities {
            0 => "none".to_owned(),
            count => {
                format!("{count} flagged by Windows (before Rigsapp: its audio engine or the microphone's driver)")
            }
        },
    );
    for line in gain_advice(whole.peak_dbfs()) {
        println!("{line}");
    }
    Ok(())
}

/// Runs a recording through a preset into a new file, and compares the two.
fn process(input: &Path, output: Option<&Path>, preset_name: Option<&str>, overwrite: bool) -> CliResult {
    let (spec, samples) = wav::read_file(input)?;
    if spec.sample_rate != SAMPLE_RATE {
        return Err(format!(
            "{} is {} Hz: Rigsapp processes {SAMPLE_RATE} Hz audio (`rigsapp-cli audio record` records at that rate)",
            input.display(),
            spec.sample_rate
        )
        .into());
    }
    let source = find_preset(preset_name.unwrap_or(DEFAULT_PRESET), user_preset_dir().as_deref())?;
    let loaded = source.load(SAMPLE_RATE as f32)?;
    // Without an output name, the result goes next to the input, named after the preset, and
    // replaces the previous result: handy while tuning a preset.
    let (output, replace) = match output {
        Some(path) => (path.to_path_buf(), overwrite),
        None => (derived_path(input, &source.name), true),
    };
    if same_file(input, &output) {
        return Err("the output file must not be the input file".into());
    }
    let existed = output.exists();
    if existed && !replace {
        return Err(format!(
            "{} already exists: choose another name, or add --overwrite",
            output.display()
        )
        .into());
    }

    let mut chain = Chain::new(&loaded, SAMPLE_RATE as f32)?;
    let mono = mono_mix(&samples, spec.channels);
    let started = Instant::now();
    let processed = chain.process_all(&mono, PROCESS_BLOCK);
    let elapsed = started.elapsed().as_secs_f64();
    let out_spec = WavSpec {
        sample_rate: SAMPLE_RATE,
        channels: 1,
        format: SampleFormat::Float32,
    };
    let mut writer = WavWriter::create(&output, out_spec)?;
    writer.write(&processed)?;
    writer.finish()?;

    print_field("Preset", format!("{} ({})", source.name, source.origin));
    let enabled: Vec<_> = loaded.effects.iter().filter(|effect| effect.enabled()).collect();
    if enabled.is_empty() {
        print_field("", "no effect: the voice is left as it is");
    }
    for (index, effect) in enabled.iter().enumerate() {
        print_field("", format!("{}. {}", index + 1, effect.summary()));
    }
    let seconds = mono.len() as f64 / f64::from(SAMPLE_RATE);
    let channels = match spec.channels {
        1 => "mono".to_owned(),
        count => format!("{count} ch, mixed to mono"),
    };
    print_field("Input", format!("{} ({seconds:.1} s, {channels})", input.display()));
    let replaced = if existed { ", replaced" } else { "" };
    print_field("Output", format!("{} (mono, 32-bit float{replaced})", output.display()));
    if elapsed > 0.0 && seconds > 0.0 {
        print_field(
            "Processing",
            format!(
                "{:.0}x real time: about {:.1} % of one CPU core when live; delay {:.0} ms (removed here)",
                seconds / elapsed,
                100.0 * elapsed / seconds,
                chain.latency() as f64 * 1000.0 / f64::from(SAMPLE_RATE)
            ),
        );
    }
    println!();
    let before = analysis::analyze(spec, &samples);
    let after = analysis::analyze(out_spec, &processed);
    println!("{:<14}{:>12}{:>12}", "", "before", "after");
    let row = |label: &str, before: String, after: String| println!("{label:<14}{before:>12}{after:>12}");
    row("Peak", dbfs(before.peak_dbfs), dbfs(after.peak_dbfs));
    row("Loudness", lufs(&before), lufs(&after));
    row(
        "Voice level",
        dbfs(before.voice_level_dbfs),
        dbfs(after.voice_level_dbfs),
    );
    row(
        "Noise floor",
        dbfs(before.noise_floor_dbfs),
        dbfs(after.noise_floor_dbfs),
    );
    row("Voice/noise", ratio(&before), ratio(&after));
    println!();
    println!("Listen to both files to compare; `rigsapp-cli audio analyze <file>` details one of them.");
    Ok(())
}

/// `<input>-<preset>.wav`, next to the input.
fn derived_path(input: &Path, preset: &str) -> PathBuf {
    let stem = input
        .file_stem()
        .map_or_else(|| "audio".into(), |stem| stem.to_string_lossy());
    input.with_file_name(format!("{stem}-{preset}.wav"))
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn dbfs(level: f32) -> String {
    if level <= SILENCE_DBFS {
        "silence".to_owned()
    } else {
        format!("{level:.1} dBFS")
    }
}

fn lufs(analysis: &Analysis) -> String {
    analysis
        .loudness_lufs
        .map_or_else(|| "-".to_owned(), |loudness| format!("{loudness:.1} LUFS"))
}

fn ratio(analysis: &Analysis) -> String {
    format!("{:.0} dB", analysis.voice_level_dbfs - analysis.noise_floor_dbfs)
}

/// Levels, loudness, noise, spectrum and hum of a recording.
fn analyze(path: &Path) -> CliResult {
    let (spec, samples) = wav::read_file(path)?;
    let analysis = analysis::analyze(spec, &samples);
    print_field("File", path.display());
    let mut format = format!("{} Hz, {} ch, {}", spec.sample_rate, spec.channels, spec.format);
    if analysis.channels_alike {
        format.push_str(" (the same sound in every channel: a mono microphone)");
    }
    print_field("Format", format);
    print_field(
        "Length",
        format!("{:.1} s", analysis.frames as f64 / f64::from(spec.sample_rate)),
    );
    print_field(
        "Peak",
        match analysis.clipped_samples {
            0 => format!("{} (no clipping)", dbfs(analysis.peak_dbfs)),
            count => format!(
                "{} ({count} samples at full scale: the recording clipped)",
                dbfs(analysis.peak_dbfs)
            ),
        },
    );
    print_field(
        "Loudness",
        match analysis.loudness_lufs {
            Some(loudness) => format!("{loudness:.1} LUFS"),
            None if spec.sample_rate != SAMPLE_RATE => format!("only measured at {SAMPLE_RATE} Hz"),
            None => "too short or silent to measure".to_owned(),
        },
    );
    print_field(
        "Voice level",
        format!("{} RMS (the loudest 30 % of the time)", dbfs(analysis.voice_level_dbfs)),
    );
    print_field(
        "Noise floor",
        format!(
            "{} RMS (the quietest 10 % of the time)",
            dbfs(analysis.noise_floor_dbfs)
        ),
    );
    print_field("Voice/noise", ratio(&analysis));
    if analysis.dc_offset.abs() >= 0.001 {
        print_field(
            "DC offset",
            format!("{:+.4} (a high-pass filter removes it)", analysis.dc_offset),
        );
    }
    if analysis.hum.is_empty() {
        print_field("Mains hum", "none");
    } else {
        let tones: Vec<String> = analysis
            .hum
            .iter()
            .map(|tone| {
                format!(
                    "{} Hz at {:.0} dBFS ({:.0} dB above its surroundings)",
                    tone.frequency, tone.level_dbfs, tone.prominence_db
                )
            })
            .collect();
        print_field("Mains hum", tones.join(", "));
    }
    println!();
    println!("Spectrum, level of each octave band (dBFS RMS):");
    let bands = &OCTAVE_BANDS[..analysis.voice_spectrum.len()];
    let header: String = bands
        .iter()
        .map(|&center| format!("{:>7}", band_label(center)))
        .collect();
    println!("{:<8}{header}", "  Hz");
    for (label, spectrum) in [
        ("  voice", &analysis.voice_spectrum),
        ("  noise", &analysis.noise_spectrum),
    ] {
        let row: String = spectrum.iter().map(|level| format!("{level:>7.1}")).collect();
        println!("{label:<8}{row}");
    }
    Ok(())
}

fn band_label(center: f32) -> String {
    if center >= 1000.0 {
        format!("{}k", center / 1000.0)
    } else {
        format!("{}", center.round())
    }
}

/// Lists the built-in presets and the user's.
fn presets() -> CliResult {
    let user_dir = user_preset_dir();
    let all = list_presets(user_dir.as_deref())?;
    let width = all.iter().map(|preset| preset.name.len()).max().unwrap_or(0).max(11);
    println!("Built-in presets:");
    for (name, _) in BUILTIN_PRESETS {
        let source = find_preset(name, None)?;
        let mut notes = Vec::new();
        if *name == DEFAULT_PRESET {
            notes.push("default");
        }
        if all
            .iter()
            .any(|preset| !preset.is_builtin() && preset.name.eq_ignore_ascii_case(name))
        {
            notes.push("replaced by yours");
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!(" ({})", notes.join(", "))
        };
        println!("  {name:<width$}  {}{notes}", description(&source));
    }
    println!();
    match &user_dir {
        Some(dir) => println!("Your presets ({}):", dir.display()),
        None => println!("Your presets: unavailable (%APPDATA% is not set)"),
    }
    let user: Vec<&PresetSource> = all.iter().filter(|preset| !preset.is_builtin()).collect();
    if user.is_empty() {
        println!("  none yet: `rigsapp-cli audio presets copy voice-clean my-voice` makes one to edit");
    }
    for preset in user {
        println!("  {:<width$}  {}", preset.name, description(preset));
    }
    Ok(())
}

/// A preset's description, or why it cannot be used.
fn description(source: &PresetSource) -> String {
    match source.load(SAMPLE_RATE as f32) {
        Ok(preset) if preset.description.is_empty() => "(no description)".to_owned(),
        Ok(preset) => preset.description,
        Err(error) => {
            // TOML errors span several lines: the position comes first, the reason last.
            let text = error.to_string();
            let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
            match lines.as_slice() {
                [first, .., last] => format!("INVALID: {first}: {last}"),
                _ => format!("INVALID: {text}"),
            }
        }
    }
}

fn show_preset(name: &str) -> CliResult {
    let source = find_preset(name, user_preset_dir().as_deref())?;
    println!("Preset \"{}\" ({}):", source.name, source.origin);
    println!();
    print!("{}", source.text()?);
    Ok(())
}

fn copy_preset(name: &str, new_name: &str) -> CliResult {
    let user_dir = user_preset_dir().ok_or("%APPDATA% is not set: no folder for your presets")?;
    let source = find_preset(name, Some(&user_dir))?;
    let path = preset::copy_preset(&source, new_name, &user_dir)?;
    println!("Copied \"{}\" to {}", source.name, path.display());
    println!("Edit it (keep it UTF-8), then try it on a recording:");
    println!("  rigsapp-cli audio process <file.wav> --preset {new_name}");
    Ok(())
}

/// `audio use`: the preset of each microphone.
fn show_choices() -> CliResult {
    let path = settings_path()?;
    let settings = Settings::load(&path)?;
    let devices = list_devices()?;
    let microphones: Vec<&DeviceInfo> = devices
        .iter()
        .filter(|device| device.direction == Direction::Capture)
        .collect();
    let width = microphones
        .iter()
        .map(|device| device.name.chars().count())
        .chain(settings.microphones.iter().map(|choice| choice.name.chars().count()))
        .max()
        .unwrap_or(0);
    let user_dir = user_preset_dir();
    let checked = |preset: &str| match find_preset(preset, user_dir.as_deref()) {
        Ok(_) => preset.to_owned(),
        Err(_) => format!("{preset} (NOT FOUND: monitor and run will refuse to start)"),
    };
    println!("Preset of each microphone, used by `audio monitor` and `audio run`:");
    for device in &microphones {
        let preset = match settings.choice_for(device) {
            Some(choice) => checked(&choice.preset),
            None => format!("{DEFAULT_PRESET} (default)"),
        };
        let mark = if device.default_console {
            "  (Windows default)"
        } else {
            ""
        };
        println!("  {:<width$}  {preset}{mark}", device.name);
    }
    let unplugged: Vec<_> = settings
        .microphones
        .iter()
        .filter(|choice| {
            !microphones
                .iter()
                .any(|device| settings.choice_for(device).is_some_and(|found| found == *choice))
        })
        .collect();
    if !unplugged.is_empty() {
        println!("Not plugged in:");
        for choice in unplugged {
            println!("  {:<width$}  {}", choice.name, checked(&choice.preset));
        }
    }
    println!();
    println!(
        "Change with `rigsapp-cli audio use <preset> [--input <name>]` (saved in {}).",
        path.display()
    );
    Ok(())
}

/// `audio use <preset>`: remembers the preset of a microphone (default: the Windows default one).
fn choose_preset(query: &str, input: Option<&str>) -> CliResult {
    let path = settings_path()?;
    let devices = list_devices()?;
    let microphone = match input {
        Some(query) => find_device(&devices, Direction::Capture, query)?,
        None => default_device(&devices, Direction::Capture)?,
    };
    let source = find_preset(query, user_preset_dir().as_deref())?;
    // Refuses a preset that does not load, rather than failing at the next `monitor`.
    source.load(SAMPLE_RATE as f32)?;
    let stored = match &source.origin {
        // A file named directly: kept as a full path, valid from any folder.
        Origin::File(file) => std::path::absolute(file)?.display().to_string(),
        Origin::BuiltIn(_) | Origin::User(_) => source.name.clone(),
    };
    let mut settings = Settings::load(&path)?;
    settings.choose(microphone, &stored);
    settings.save(&path)?;
    println!("{} now goes through \"{stored}\".", microphone.name);
    println!("`rigsapp-cli audio monitor` and `rigsapp-cli audio run` use it unless --preset says otherwise.");
    Ok(())
}

fn settings_path() -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(Settings::path().ok_or("%APPDATA% is not set: no place for the settings")?)
}

/// Peak level as a bar from -60 dBFS (empty) to 0 dBFS (full).
fn meter_bar(peak_dbfs: f32) -> String {
    const WIDTH: usize = 30;
    let filled = (((peak_dbfs + 60.0) / 60.0).clamp(0.0, 1.0) * WIDTH as f32).round() as usize;
    let mut bar = "#".repeat(filled);
    bar.push_str(&".".repeat(WIDTH - filled));
    if peak_dbfs >= -0.1 {
        bar.push_str(" CLIP");
    }
    bar
}

/// What to change on the microphone, judging from the loudest moment of the recording.
fn gain_advice(peak_dbfs: f32) -> Vec<&'static str> {
    if peak_dbfs <= SILENCE_DBFS {
        vec!["Nothing but digital silence: is the microphone muted (Windows, or a mute button on it)?"]
    } else if peak_dbfs >= -1.0 {
        vec![
            "The voice reached full scale (clipping): lower the microphone's gain (the knob on a",
            "Yeti, or its level in the Windows sound settings) and record again.",
        ]
    } else if peak_dbfs < -30.0 {
        vec!["The voice is very quiet: raise the microphone's gain, or speak closer to it."]
    } else {
        vec!["Level looks fine: loud moments stay below full scale."]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_the_level_bar() {
        assert_eq!(meter_bar(-120.0), ".".repeat(30));
        assert_eq!(meter_bar(-30.0), format!("{}{}", "#".repeat(15), ".".repeat(15)));
        assert_eq!(meter_bar(0.0), format!("{} CLIP", "#".repeat(30)));
    }

    #[test]
    fn advises_on_the_gain() {
        assert!(gain_advice(SILENCE_DBFS)[0].contains("silence"));
        assert!(gain_advice(-0.5)[0].contains("clipping"));
        assert!(gain_advice(-40.0)[0].contains("quiet"));
        assert!(gain_advice(-6.0)[0].contains("fine"));
    }
}
