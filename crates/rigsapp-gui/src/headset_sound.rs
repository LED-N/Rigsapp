//! What the PC itself does to the sound of a pair of headphones (`ui/headset-sound.slint`),
//! whatever their brand: Windows' surround sound and the level of their own microphone in their
//! ears, asked of Windows on a thread of its own; the equalizer, played by the service.
//!
//! The headset's page, those of the other brands and the mixer show it: the first two for the
//! output named after the headset, the mixer for the one Windows plays on.

use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};

use rigsapp_audio::equalizer::{BANDS, Bands, FREQUENCIES, MOST_DB, detours};
use rigsapp_audio::headphones::{Surround, SurroundState};
use rigsapp_audio::{DeviceInfo, Direction, Volume, list_devices, set_sidetone, set_surround, sidetone, surround};
use rigsapp_core::log;
use rigsapp_ipc::{EqualizerState, ReplyBody, RequestBody, SoundOutput};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::view::{gear, short_device_name};
use crate::{
    AppWindow, Controller, HEADSET_PAGE, HeadsetSound, HeadsetSoundCard, MIXER_PAGE, NoticeKind, logitech_page,
    sync_rows, with_controller,
};

/// The ready-made sounds, named in `HeadsetSound.preset-name`: flat, bass, voices, bright,
/// footsteps, soft, games, music, films.
const PRESETS: [[i8; BANDS]; 9] = [
    [0; BANDS],
    [6, 5, 4, 2, 0, 0, 0, 0, 0, 0],
    [-4, -3, -2, 0, 2, 4, 4, 3, 1, 0],
    [0, 0, 0, 0, 0, 0, 2, 4, 5, 5],
    [-5, -4, -2, 0, 1, 2, 4, 5, 3, 0],
    [2, 2, 1, 0, 0, -1, -3, -4, -5, -6],
    [4, 3, 1, -1, -1, 0, 2, 4, 4, 3],
    [4, 3, 2, 0, -1, -1, 0, 2, 3, 4],
    [5, 4, 2, 0, 1, 2, 2, 1, 2, 2],
];

/// The bands of a ready-made sound, by its place on the page.
pub(crate) fn ready_made(at: i32) -> Option<[i8; BANDS]> {
    PRESETS.get(usize::try_from(at).ok()?).copied()
}

/// The place on the page of the sound these bands are; -1: the user's own.
pub(crate) fn place_of(bands: &[i8; BANDS]) -> i32 {
    PRESETS
        .iter()
        .position(|preset| preset == bands)
        .map_or(-1, |at| at as i32)
}

/// The headphones a page is about.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Which {
    /// Windows names its output after it.
    Named(String),
    /// What Windows plays on.
    Current,
    /// By its endpoint ID: the equalizer took Windows' own choice.
    Output(String),
}

enum Ask {
    Read(Which),
    Surround(Which, Surround),
    Sidetone(Which, Volume),
}

/// What Windows says of them.
#[derive(Debug, Clone, Default, PartialEq)]
struct Found {
    output: Option<SoundOutput>,
    surround: Option<SurroundState>,
    refused: bool,
    sidetone: Option<Volume>,
    ways: Vec<SoundOutput>,
}

pub struct SoundState {
    /// `None`: no such page is open.
    which: Option<Which>,
    found: Found,
    /// The equalizer as the user just set it, until the service says it is so.
    ahead: Option<EqualizerState>,
    /// The last change sent and not answered: those before it may never be sent.
    asked: Option<RequestBody>,
    /// As both were when the page opened: what "Undo my changes" sets again.
    opened: Option<(EqualizerState, Option<Surround>)>,
    revision: i32,
    bands: Rc<VecModel<i32>>,
    ways: Rc<VecModel<SharedString>>,
    /// `None`: the demo, which changes nothing in Windows.
    asks: Option<Sender<Ask>>,
}

impl SoundState {
    pub fn new(demo: bool) -> Self {
        let mut state = Self {
            which: None,
            found: Found::default(),
            ahead: None,
            asked: None,
            opened: None,
            revision: 0,
            bands: Rc::default(),
            ways: Rc::default(),
            asks: None,
        };
        if demo {
            state.found = example();
            return state;
        }
        let (asks, asked) = mpsc::channel();
        match std::thread::Builder::new()
            .name("headset sound".to_owned())
            .spawn(move || answer(&asked))
        {
            Ok(_) => state.asks = Some(asks),
            Err(error) => log::line(format_args!("Headset sound: no thread to read it ({error}).")),
        }
        state
    }
}

fn example() -> Found {
    let output = |id: &str, name: &str| SoundOutput {
        id: id.to_owned(),
        name: name.to_owned(),
    };
    Found {
        output: Some(output("headset", "Speakers (HyperX Cloud Alpha Wireless)")),
        surround: Some(SurroundState {
            now: Surround::Sonic,
            offered: vec![Surround::Sonic],
        }),
        refused: false,
        sidetone: None,
        ways: vec![
            output("screen", "ZOWIE XL LCD (NVIDIA High Definition Audio)"),
            output("jack", "Speakers (Realtek Audio)"),
        ],
    }
}

fn answer(asked: &Receiver<Ask>) {
    while let Ok(first) = asked.recv() {
        // A slider dragged: only where it is now.
        let mut level = None;
        let mut chosen = None;
        let mut last = None;
        for ask in std::iter::once(first).chain(asked.try_iter()) {
            last = Some(match ask {
                Ask::Read(which) => which,
                Ask::Surround(which, surround) => {
                    chosen = Some((which.clone(), surround));
                    which
                }
                Ask::Sidetone(which, volume) => {
                    level = Some((which.clone(), volume));
                    which
                }
            });
        }
        let Some(which) = last else { continue };
        let devices = list_devices().unwrap_or_else(|error| {
            log::line(format_args!("Headset sound: no device listed ({error})."));
            Vec::new()
        });
        if let Some((which, volume)) = level
            && let Some(output) = output_of(&devices, &which)
            && let Err(error) = set_sidetone(&output.id, volume)
        {
            log::line(format_args!("Own voice of {}: {error}", output.name));
        }
        let mut refused = false;
        if let Some((which, surround)) = chosen
            && let Some(output) = output_of(&devices, &which)
        {
            match set_surround(&output.id, surround) {
                Ok(state) => {
                    log::line(format_args!("Surround of {}: {:?}.", output.name, state.now));
                    refused = state.now != surround;
                }
                Err(error) => {
                    log::line(format_args!("Surround of {}: {error}", output.name));
                    refused = true;
                }
            }
        }
        let found = Found {
            refused,
            ..read(&devices, &which)
        };
        // Fails only once the window is closed.
        let _ = slint::invoke_from_event_loop(move || with_controller(|c| c.sound_read(&which, found)));
    }
}

fn read(devices: &[DeviceInfo], which: &Which) -> Found {
    let Some(output) = output_of(devices, which) else {
        return Found::default();
    };
    let named = |device: &DeviceInfo| SoundOutput {
        id: device.id.clone(),
        name: device.name.clone(),
    };
    Found {
        output: Some(named(output)),
        surround: surround(&output.id).ok().filter(|state| !state.offered.is_empty()),
        refused: false,
        // The mixer does not show it: the sound card Windows plays on is not asked for nothing.
        sidetone: matches!(which, Which::Named(_))
            .then(|| sidetone(&output.id).ok().flatten())
            .flatten(),
        ways: detours(devices, &output.id).into_iter().map(named).collect(),
    }
}

fn output_of<'a>(devices: &'a [DeviceInfo], which: &Which) -> Option<&'a DeviceInfo> {
    let mut outputs = devices
        .iter()
        .filter(|device| device.direction == Direction::Render && !device.is_virtual_cable());
    match which {
        Which::Named(name) => {
            let name = name.to_lowercase();
            outputs.find(|device| !name.is_empty() && device.name.to_lowercase().contains(&name))
        }
        Which::Current => outputs.find(|device| device.default_console),
        Which::Output(id) => outputs.find(|device| device.id == *id),
    }
}

/// A page about these headphones: is the equalizer in them?
fn in_these(equalizer: &EqualizerState, found: &Found, which: Option<&Which>) -> bool {
    let Some(theirs) = &equalizer.headphones else {
        return false;
    };
    match (&found.output, which) {
        (Some(output), _) => output.id == theirs.id,
        // Gone from Windows while it waits for them.
        (None, Some(Which::Named(name))) => {
            !name.is_empty() && theirs.name.to_lowercase().contains(&name.to_lowercase())
        }
        (None, _) => false,
    }
}

fn number_of(surround: Surround) -> i32 {
    match surround {
        Surround::Off => 0,
        Surround::Sonic => 1,
        Surround::Dolby => 2,
        Surround::Dts => 3,
        Surround::Other => 4,
    }
}

fn surround_of(number: i32) -> Option<Surround> {
    [Surround::Off, Surround::Sonic, Surround::Dolby, Surround::Dts]
        .into_iter()
        .find(|surround| number_of(*surround) == number)
}

fn bands_of(equalizer: &EqualizerState) -> Bands {
    Bands(equalizer.bands.as_slice().try_into().unwrap_or_default()).clamped()
}

/// What a page shows of both.
fn card(equalizer: &EqualizerState, found: &Found, which: Option<&Which>) -> HeadsetSoundCard {
    let here = in_these(equalizer, found, which);
    let on = equalizer.on && here;
    let offered = |surround| {
        found
            .surround
            .as_ref()
            .is_some_and(|state| state.offered.contains(&surround))
    };
    let bands = bands_of(equalizer);
    let place = |place: Option<usize>| place.and_then(|place| i32::try_from(place).ok()).unwrap_or(-1);
    let told = |name: &str| SharedString::from(short_device_name(name));
    HeadsetSoundCard {
        found: found.output.is_some(),
        output: found
            .output
            .as_ref()
            .map(|output| told(&output.name))
            .unwrap_or_default(),
        surround: found.surround.as_ref().map_or(-1, |state| number_of(state.now)),
        dolby: offered(Surround::Dolby),
        dts: offered(Surround::Dts),
        surround_refused: found.refused,
        sidetone: found.sidetone.map_or(-1, |volume| volume.level.into()),
        sidetone_muted: found.sidetone.is_some_and(|volume| volume.muted),
        on,
        other: match &equalizer.headphones {
            Some(theirs) if equalizer.on && !here => told(&theirs.name),
            _ => SharedString::default(),
        },
        playing: on && equalizer.playing,
        through: equalizer
            .through
            .as_ref()
            .filter(|_| on && equalizer.playing)
            .map(|output| told(&output.name))
            .unwrap_or_default(),
        alone: equalizer.alone,
        waiting: equalizer.waiting.as_deref().map(told).unwrap_or_default(),
        left: here && equalizer.left,
        problem: if here {
            equalizer.problem.as_deref().unwrap_or_default().into()
        } else {
            SharedString::default()
        },
        way: place(way_of(equalizer, found)),
        preset: place(PRESETS.iter().position(|preset| *preset == bands.0)),
    }
}

/// Where the sound goes through: as the user chose, else the likeliest.
fn way_of(equalizer: &EqualizerState, found: &Found) -> Option<usize> {
    let kept = equalizer.through.as_ref();
    found
        .ways
        .iter()
        .position(|way| kept.is_some_and(|kept| kept.id == way.id))
        .or((!found.ways.is_empty()).then_some(0))
}

/// The curve of `bands` as a path in a view of `across` by `down`: its bands are in the middle
/// of ten even columns, the most they can add at the top.
fn curve(bands: Bands, across: f32, down: f32, filled: bool) -> String {
    use std::fmt::Write;

    const STEPS: u8 = 96;
    let shape = bands.curve();
    let mut path = String::new();
    for step in 0..=STEPS {
        let along = f32::from(step) / f32::from(STEPS);
        let octaves = along * BANDS as f32 - 0.5;
        let gain = shape.at_db(f32::from(FREQUENCIES[0]) * octaves.exp2());
        let most = f32::from(MOST_DB);
        let y = down * (0.5 - gain / (2.0 * most)).clamp(0.02, 0.98);
        let letter = if step == 0 { 'M' } else { 'L' };
        let _ = write!(path, "{letter}{:.1} {y:.1}", along * across);
    }
    if filled {
        let middle = down / 2.0;
        let _ = write!(path, "L{across:.1} {middle:.1}L0 {middle:.1}Z");
    }
    path
}

fn hertz(frequency: u16) -> SharedString {
    if frequency >= 1000 {
        slint::format!("{}k", frequency / 1000)
    } else {
        slint::format!("{frequency}")
    }
}

impl Controller {
    /// Which headphones the page open is about.
    fn sound_of_page(&self) -> Option<Which> {
        match self.levels_view.page {
            HEADSET_PAGE => self.home.settable_headset().map(|name| Which::Named(name.to_owned())),
            MIXER_PAGE => {
                let equalizer = self.equalizer();
                Some(match equalizer.headphones {
                    Some(theirs) if equalizer.on => Which::Output(theirs.id),
                    _ => Which::Current,
                })
            }
            page if page >= logitech_page::FIRST_PAGE => self
                .logitech_shown(page)
                .filter(|device| gear::kind_of(device.kind.as_deref()) == "headset")
                .map(|device| Which::Named(gear::model_name(&device.name).to_owned())),
            _ => None,
        }
    }

    fn equalizer(&self) -> EqualizerState {
        let told = || self.home.state().map(|state| state.equalizer.clone());
        self.sound.ahead.clone().or_else(told).unwrap_or_default()
    }

    /// A page opens: what changes from now on can be undone.
    pub(crate) fn open_headset_sound(&mut self) {
        self.sound.opened = None;
        self.sound.which = None;
        self.read_headset_sound();
    }

    /// Asks Windows, if the page open is about headphones.
    pub(crate) fn read_headset_sound(&mut self) {
        let which = self.sound_of_page();
        if self.sound.which != which {
            self.sound.which.clone_from(&which);
            if self.sound.asks.is_some() {
                self.sound.found = Found::default();
            }
        }
        match (&self.sound.asks, which) {
            // Fails only if its thread stopped (a panic, logged).
            (Some(asks), Some(which)) => drop(asks.send(Ask::Read(which))),
            (None, Some(_)) => self.remember_sound(),
            (_, None) => {}
        }
        self.show_headset_sound();
    }

    fn sound_read(&mut self, which: &Which, found: Found) {
        // Another page has opened since.
        if self.sound.which.as_ref() == Some(which) {
            self.sound.found = found;
            self.remember_sound();
            self.show_headset_sound();
        }
    }

    fn remember_sound(&mut self) {
        if self.sound.opened.is_none() {
            self.sound.opened = Some((self.equalizer(), self.surround_now()));
        }
    }

    fn surround_now(&self) -> Option<Surround> {
        self.sound.found.surround.as_ref().map(|state| state.now)
    }

    /// The service's state changed: the equalizer may have.
    pub(crate) fn follow_headset_sound(&mut self) {
        if self.sound_of_page() == self.sound.which {
            self.show_headset_sound();
        } else {
            // On the mixer: the equalizer was turned on or off.
            self.read_headset_sound();
        }
    }

    pub(crate) fn equalizer_answered(&mut self, request: &RequestBody, reply: &ReplyBody) {
        if self.sound.asked.as_ref() == Some(request) {
            self.sound.asked = None;
            let told = self.home.state().map(|state| &state.equalizer);
            let so = matches!((told, &self.sound.ahead), (Some(told), Some(ahead)) if same(told, ahead));
            // Refused, the page shows what is. Otherwise until the service's next state, if it
            // has not come yet: the switch would go back for a moment.
            if so || matches!(reply, ReplyBody::Error { .. }) {
                self.sound.ahead = None;
            }
        }
        if let ReplyBody::Error { message } = reply
            && let Some(window) = self.window.upgrade()
        {
            self.show_notice(&window, NoticeKind::HeadsetFailed, "", vec![message.clone()]);
        }
        self.show_headset_sound();
    }

    /// The service said how the equalizer is: what the user asked is in it, once answered.
    pub(crate) fn equalizer_told(&mut self) {
        if self.sound.asked.is_none() {
            self.sound.ahead = None;
        }
    }

    fn change_equalizer(&mut self, change: impl FnOnce(&mut EqualizerState)) {
        let found = &self.sound.found;
        let mut equalizer = self.equalizer();
        // In the headphones of this page, and through one of their outputs.
        if let Some(output) = &found.output {
            equalizer.headphones = Some(output.clone());
        }
        if let Some(way) = way_of(&equalizer, found) {
            equalizer.through = Some(found.ways[way].clone());
        }
        equalizer.bands = bands_of(&equalizer).0.to_vec();
        equalizer.left = false;
        equalizer.problem = None;
        change(&mut equalizer);
        self.send_equalizer(equalizer);
    }

    fn send_equalizer(&mut self, equalizer: EqualizerState) {
        let id = |output: &Option<SoundOutput>| output.as_ref().map(|output| output.id.clone()).unwrap_or_default();
        let request = RequestBody::SetEqualizer {
            on: equalizer.on,
            headphones: id(&equalizer.headphones),
            through: id(&equalizer.through),
            bands: equalizer.bands.clone(),
        };
        self.studio(request.clone());
        self.sound.asked = Some(request);
        self.sound.ahead = Some(equalizer);
        self.show_headset_sound();
    }

    fn choose_surround(&mut self, surround: Surround) {
        let Some(which) = self.sound.which.clone() else { return };
        if let Some(state) = &mut self.sound.found.surround {
            state.now = surround;
        }
        self.sound.found.refused = false;
        if let Some(asks) = &self.sound.asks {
            let _ = asks.send(Ask::Surround(which, surround));
        }
        self.show_headset_sound();
    }

    fn change_sidetone(&mut self, level: i32, muted: bool) {
        let Some(which) = self.sound.which.clone() else { return };
        let volume = Volume {
            level: u8::try_from(level.clamp(0, 100)).unwrap_or(0),
            muted,
        };
        self.sound.found.sidetone = Some(volume);
        if let Some(asks) = &self.sound.asks {
            let _ = asks.send(Ask::Sidetone(which, volume));
        }
        self.show_headset_sound();
    }

    /// Whether the sound is no longer as the page found it.
    pub(crate) fn sound_changed(&self) -> bool {
        let Some((equalizer, surround)) = &self.sound.opened else {
            return false;
        };
        *surround != self.surround_now() || !same(equalizer, &self.equalizer())
    }

    pub(crate) fn undo_headset_sound(&mut self) {
        let Some((opened, surround)) = self.sound.opened.clone() else {
            return;
        };
        if let Some(surround) = surround.filter(|surround| Some(*surround) != self.surround_now()) {
            self.choose_surround(surround);
        }
        if same(&opened, &self.equalizer()) {
            return;
        }
        if opened.headphones.is_some() {
            self.send_equalizer(opened);
        } else {
            // Never set before: off, and flat.
            self.change_equalizer(|equalizer| {
                equalizer.on = false;
                equalizer.bands = PRESETS[0].to_vec();
            });
        }
    }

    pub(crate) fn show_headset_sound(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let equalizer = self.equalizer();
        let sound = &mut self.sound;
        let global = window.global::<HeadsetSound>();
        global.set_card(card(&equalizer, &sound.found, sound.which.as_ref()));
        let bands: Vec<i32> = bands_of(&equalizer).0.map(i32::from).to_vec();
        sync_rows(&sound.bands, bands);
        sound.revision = sound.revision.wrapping_add(1);
        global.set_revision(sound.revision);
        let ways: Vec<SharedString> = sound
            .found
            .ways
            .iter()
            .map(|way| short_device_name(&way.name).into())
            .collect();
        sync_rows(&sound.ways, ways);
        self.show_headset_undo(&window);
    }
}

/// What the user can set of it is the same; its state (waiting, playing) does not count.
fn same(a: &EqualizerState, b: &EqualizerState) -> bool {
    // Off: where it would play changes nothing.
    a.on == b.on && bands_of(a) == bands_of(b) && (!a.on || (a.headphones == b.headphones && a.through == b.through))
}

pub fn connect(window: &AppWindow, state: &SoundState) {
    let sound = window.global::<HeadsetSound>();
    sound.set_bands(ModelRc::from(state.bands.clone()));
    sound.set_ways(ModelRc::from(state.ways.clone()));
    let names: Vec<_> = FREQUENCIES.iter().map(|frequency| hertz(*frequency)).collect();
    sound.set_hertz(ModelRc::new(VecModel::from(names)));
    let bands = state.bands.clone();
    sound.on_curve(move |_, across, down, filled| {
        use slint::Model;
        let mut gains = [0; BANDS];
        for (gain, shown) in gains.iter_mut().zip(bands.iter()) {
            *gain = i8::try_from(shown).unwrap_or(0);
        }
        curve(Bands(gains), across, down, filled).into()
    });
    sound.on_preset_curve(|preset, across, down| {
        let preset = usize::try_from(preset).ok().and_then(|preset| PRESETS.get(preset));
        curve(Bands(preset.copied().unwrap_or_default()), across, down, false).into()
    });
    sound.on_set_surround(|number| {
        if let Some(surround) = surround_of(number) {
            with_controller(|c| c.choose_surround(surround));
        }
    });
    sound.on_set_sidetone(|level, muted| with_controller(|c| c.change_sidetone(level, muted)));
    sound.on_set_on(|on| with_controller(|c| c.change_equalizer(|equalizer| equalizer.on = on)));
    sound.on_set_band(|band, gain| {
        let gain = i8::try_from(gain).unwrap_or(0);
        with_controller(|c| {
            let now = c.equalizer();
            let band = usize::try_from(band).ok().filter(|band| *band < BANDS);
            // A hand that moves within the same decibel asks nothing.
            if let Some(band) = band
                && bands_of(&now).0[band] != gain
            {
                c.change_equalizer(|equalizer| equalizer.bands[band] = gain);
            }
        });
    });
    sound.on_set_preset(|preset| {
        if let Some(bands) = usize::try_from(preset).ok().and_then(|preset| PRESETS.get(preset)) {
            with_controller(|c| c.change_equalizer(|equalizer| equalizer.bands = bands.to_vec()));
        }
    });
    sound.on_set_way(|index| {
        with_controller(|c| {
            let way = usize::try_from(index)
                .ok()
                .and_then(|index| c.sound.found.ways.get(index).cloned());
            if way.is_some() {
                c.change_equalizer(|equalizer| equalizer.through = way);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> Which {
        Which::Named(name.to_owned())
    }

    fn equalizer(on: bool, headphones: &str) -> EqualizerState {
        EqualizerState {
            on,
            playing: on,
            bands: PRESETS[1].to_vec(),
            headphones: Some(SoundOutput {
                id: headphones.to_owned(),
                name: format!("Speakers ({headphones})"),
            }),
            ..EqualizerState::default()
        }
    }

    #[test]
    fn it_is_shown_on_in_its_own_headphones_only() {
        let (found, which) = (example(), named("Cloud Alpha Wireless"));
        let here = card(&equalizer(true, "headset"), &found, Some(&which));
        assert!(here.on && here.playing && here.other.is_empty());
        assert_eq!((here.preset, here.way, here.surround), (1, 0, 1));
        let elsewhere = card(&equalizer(true, "another"), &found, Some(&which));
        assert!(!elsewhere.on && !elsewhere.playing);
        assert_eq!(elsewhere.other, "another");
    }

    #[test]
    fn headphones_gone_from_windows_still_show_it_waiting() {
        let mut waiting = equalizer(true, "Cloud Alpha Wireless");
        waiting.playing = false;
        waiting.waiting = Some("Speakers (Cloud Alpha Wireless)".to_owned());
        let shown = card(&waiting, &Found::default(), Some(&named("Cloud Alpha Wireless")));
        assert!(shown.on && !shown.found);
        assert_eq!(shown.waiting, "Cloud Alpha Wireless");
        assert_eq!((shown.surround, shown.sidetone, shown.way), (-1, -1, -1));
    }

    #[test]
    fn a_curve_goes_from_side_to_side_and_up_where_a_band_is_raised() {
        let flat = curve(Bands(PRESETS[0]), 90.0, 36.0, false);
        assert!(flat.starts_with("M0.0 18.0") && flat.ends_with("L90.0 18.0"), "{flat}");
        let bass = curve(Bands(PRESETS[1]), 90.0, 36.0, true);
        let first: f32 = bass[1..].split(['L', ' ']).nth(1).unwrap().parse().unwrap();
        assert!(first < 14.0, "{bass}");
        assert!(bass.ends_with('Z') && !bass.contains(','));
    }

    #[test]
    fn only_what_the_user_sets_counts_as_a_change() {
        let mut other = equalizer(true, "headset");
        other.playing = false;
        assert!(same(&other, &equalizer(true, "headset")));
        other.bands[3] = 9;
        assert!(!same(&other, &equalizer(true, "headset")));
        assert!(!same(&equalizer(false, "headset"), &equalizer(true, "headset")));
    }
}
