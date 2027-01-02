//! How loud Windows plays or listens on each device (`ui/volumes.slint`): the headset's two
//! ends on its page, every device on the mixer's. Windows is asked on a thread of its own, when
//! such a page opens or the window is in front again.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};

use rigsapp_audio::{Direction, device_volume, list_devices, set_device_muted, set_device_volume};
use rigsapp_core::log;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::microphones::Told;
use crate::sound_cards;
use crate::{
    AppWindow, Controller, DeviceVolume, HEADSET_PAGE, MIXER_PAGE, NamedCard, Volumes, sync_rows, with_controller,
};

enum Ask {
    Read,
    Level(usize, u8),
    Muted(usize, bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct End {
    /// Its place among those ever seen: the same from one reading to the next.
    number: usize,
    /// As Windows knows it.
    id: String,
    name: String,
    output: bool,
    /// Most programs use it.
    current: bool,
    level: u8,
    muted: bool,
    /// Its volume is not Windows' to set.
    fixed: bool,
}

pub struct VolumesState {
    ends: Vec<End>,
    headset: Rc<VecModel<DeviceVolume>>,
    every: Rc<VecModel<DeviceVolume>>,
    cards: Rc<VecModel<NamedCard>>,
    /// `None`: the demo, which changes nothing in Windows.
    asks: Option<Sender<Ask>>,
}

impl VolumesState {
    pub fn new(demo: bool) -> Self {
        let mut state = Self {
            ends: Vec::new(),
            headset: Rc::default(),
            every: Rc::default(),
            cards: Rc::default(),
            asks: None,
        };
        if demo {
            state.ends = example();
            if !crate::demo::whole() {
                // The usual PC of the new design's pictures has a screen with speakers.
                let mut screen = state.ends[1].clone();
                screen.name = "LG UltraGear (NVIDIA High Definition Audio)".to_owned();
                (screen.number, screen.level) = (4, 50);
                state.ends.insert(2, screen);
                if let Some(microphone) = state.ends.last_mut() {
                    microphone.current = true;
                }
            }
            return state;
        }
        let (asks, asked) = mpsc::channel();
        match std::thread::Builder::new()
            .name("volumes".to_owned())
            .spawn(move || answer(&asked))
        {
            Ok(_) => state.asks = Some(asks),
            Err(error) => log::line(format_args!("Device volumes: no thread to read them ({error}).")),
        }
        state
    }
}

fn example() -> Vec<End> {
    [
        ("Speakers (HyperX Cloud Alpha Wireless)", true, 62),
        ("Speakers (Realtek Audio)", true, 40),
        ("Microphone (HyperX Cloud Alpha Wireless)", false, 85),
        ("Microphone (USB Advanced Audio Device)", false, 100),
    ]
    .into_iter()
    .enumerate()
    .map(|(number, (name, output, level))| End {
        number,
        id: String::new(),
        name: name.to_owned(),
        output,
        current: number == 0,
        level,
        muted: false,
        fixed: false,
    })
    .collect()
}

/// A PC heard through a sound card, with another one whose volume Windows cannot set.
#[cfg(test)]
pub(crate) fn example_with_cards() -> Vec<End> {
    let mut ends = example();
    ends[0].name = "Main Output 1/2 (EVO4)".to_owned();
    ends[1].name = "Out 1-2 (MOTU M Series)".to_owned();
    ends[1].fixed = true;
    ends[2].name = "Mic 1/2 (EVO4)".to_owned();
    ends
}

fn answer(asked: &Receiver<Ask>) {
    let mut ids: Vec<String> = Vec::new();
    while let Ok(first) = asked.recv() {
        // A slider dragged: only where it is now.
        let mut levels = BTreeMap::new();
        let mut read = false;
        for ask in std::iter::once(first).chain(asked.try_iter()) {
            let done = match ask {
                Ask::Read => {
                    read = true;
                    continue;
                }
                Ask::Level(number, level) => {
                    levels.insert(number, level);
                    continue;
                }
                Ask::Muted(number, muted) => ids.get(number).map(|id| set_device_muted(id, muted)),
            };
            read |= said(done);
        }
        for (number, level) in levels {
            read |= said(ids.get(number).map(|id| set_device_volume(id, level)));
        }
        if read {
            let ends = read_all(&mut ids);
            // Fails only once the window is closed.
            let _ = slint::invoke_from_event_loop(move || with_controller(|c| c.volumes_read(ends)));
        }
    }
}

/// `true`: it failed, the page shows what is again.
fn said(done: Option<Result<(), rigsapp_audio::Error>>) -> bool {
    match done {
        Some(Ok(())) => false,
        Some(Err(error)) => {
            log::line(format_args!("Device volumes: {error}"));
            true
        }
        None => true,
    }
}

fn read_all(ids: &mut Vec<String>) -> Vec<End> {
    let devices = list_devices().unwrap_or_else(|error| {
        log::line(format_args!("Device volumes: no device listed ({error})."));
        Vec::new()
    });
    let mut ends = Vec::new();
    for device in devices.iter().filter(|device| !device.is_virtual_cable()) {
        // One whose volume is not Windows' to set (some digital outputs) is left out, but a
        // sound card, whose page says it.
        let volume = device_volume(&device.id).ok();
        if volume.is_none() && sound_cards::place(&device.name).is_none() {
            continue;
        }
        let number = ids.iter().position(|id| *id == device.id).unwrap_or_else(|| {
            ids.push(device.id.clone());
            ids.len() - 1
        });
        ends.push(End {
            number,
            id: device.id.clone(),
            name: device.name.clone(),
            output: device.direction == Direction::Render,
            current: device.default_console,
            level: volume.as_ref().map_or(0, |volume| volume.level),
            muted: volume.as_ref().is_some_and(|volume| volume.muted),
            fixed: volume.is_none(),
        });
    }
    ends.sort_by(|a, b| (!a.output, &a.name).cmp(&(!b.output, &b.name)));
    ends
}

/// The two ends of a headset: Windows names them after it ("Speakers (…)").
fn ends_of<'a>(ends: &'a [End], headset: Option<&str>) -> Vec<&'a End> {
    let Some(headset) = headset.map(str::to_lowercase).filter(|name| !name.is_empty()) else {
        return Vec::new();
    };
    ends.iter()
        .filter(|end| end.name.to_lowercase().contains(&headset))
        .collect()
}

/// The device itself, in the name Windows gives its end: "Speakers (<device>)".
pub(crate) fn model(name: &str) -> &str {
    let inside = name
        .split_once('(')
        .and_then(|(_, rest)| rest.trim_end().strip_suffix(')'))
        .unwrap_or(name);
    crate::view::gear::model_name(inside)
}

/// `heard`: the output the user hears.
fn row(end: &End, heard: Option<&End>, told: &Told) -> DeviceVolume {
    DeviceVolume {
        number: i32::try_from(end.number).unwrap_or(-1),
        name: end.name.as_str().into(),
        output: end.output,
        current: if end.output {
            heard.is_some_and(|heard| heard.number == end.number)
        } else {
            end.current
        },
        model: model(&end.name).into(),
        level: end.level.into(),
        muted: end.muted,
        fixed: end.fixed,
        card: sound_cards::shown(told.card(&end.name)),
    }
}

/// The sound cards, once each, but the one heard: the page tells of it apart.
fn cards(ends: &[End], heard: Option<&End>, told: &Told) -> Vec<NamedCard> {
    let mut names: Vec<&str> = heard.map(|end| model(&end.name)).into_iter().collect();
    let mut cards = Vec::new();
    for end in ends {
        let (name, place) = (model(&end.name), told.card(&end.name));
        if place.is_some() && !names.contains(&name) {
            names.push(name);
            cards.push(NamedCard {
                name: name.into(),
                card: sound_cards::shown(place),
                fixed: ends.iter().filter(|end| model(&end.name) == name).all(|end| end.fixed),
            });
        }
    }
    cards
}

impl Controller {
    pub(crate) fn read_volumes(&self) {
        match &self.volumes.asks {
            // Fails only if its thread stopped (a panic, logged).
            Some(asks) => drop(asks.send(Ask::Read)),
            None => self.show_volumes(),
        }
    }

    /// `moved`: the equalizer turned on or off, so Windows plays on another output.
    pub(crate) fn follow_volumes(&self, moved: bool) {
        if moved && [0, MIXER_PAGE, HEADSET_PAGE].contains(&self.levels_view.page) {
            self.read_volumes();
        }
    }

    pub(crate) fn volumes_read(&mut self, ends: Vec<End>) {
        self.volumes.ends = ends;
        self.show_volumes();
    }

    fn change_volume(&mut self, number: i32, change: impl FnOnce(&mut End) -> Ask) {
        let number = usize::try_from(number).ok();
        let Some(end) = self.volumes.ends.iter_mut().find(|end| Some(end.number) == number) else {
            return;
        };
        let ask = change(end);
        if let Some(asks) = &self.volumes.asks {
            let _ = asks.send(ask);
        }
        self.show_volumes();
    }

    fn show_volumes(&self) {
        let state = &self.volumes;
        // With the equalizer on, Windows plays on another output than the one heard.
        let heard = self.home.state().map(|state| &state.equalizer);
        let heard = heard
            .filter(|equalizer| equalizer.on)
            .and_then(|equalizer| equalizer.headphones.as_ref());
        let current = heard
            .and_then(|heard| state.ends.iter().find(|end| end.id == heard.id))
            .or_else(|| state.ends.iter().find(|end| end.output && end.current));
        let told = &self.home.told;
        let headset = ends_of(&state.ends, self.home.settable_headset());
        sync_rows(
            &state.headset,
            headset.into_iter().map(|end| row(end, current, told)).collect(),
        );
        sync_rows(
            &state.every,
            state.ends.iter().map(|end| row(end, current, told)).collect(),
        );
        sync_rows(&state.cards, cards(&state.ends, current, told));
        if let (Some(end), Some(window)) = (current, self.window.upgrade()) {
            let heard = crate::view::gear::heard(model(&end.name), window.get_navigation().iter());
            window.global::<Volumes>().set_heard(heard);
        }
    }
}

pub fn connect(window: &AppWindow, state: &VolumesState) {
    let volumes = window.global::<Volumes>();
    volumes.set_headset(ModelRc::from(state.headset.clone()));
    volumes.set_every(ModelRc::from(state.every.clone()));
    volumes.set_cards(ModelRc::from(state.cards.clone()));
    volumes.on_set_level(|number, level| {
        let level = u8::try_from(level.clamp(0, 100)).unwrap_or(0);
        with_controller(|c| {
            c.change_volume(number, |end| {
                end.level = level;
                Ask::Level(end.number, level)
            });
        });
    });
    volumes.on_set_muted(|number, muted| {
        with_controller(|c| {
            c.change_volume(number, |end| {
                end.muted = muted;
                Ask::Muted(end.number, muted)
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_end_is_shown_by_its_device() {
        assert_eq!(model("Speakers (HyperX Cloud Alpha Wireless)"), "Cloud Alpha Wireless");
        assert_eq!(model("ZOWIE XL LCD (NVIDIA (R) HDMI)"), "NVIDIA (R) HDMI");
        assert_eq!(model("Speakers"), "Speakers");
    }

    #[test]
    fn a_sound_card_is_told_of_once() {
        let ends = example_with_cards();
        let told = Told::default();
        let names = |heard| {
            let cards = cards(&ends, heard, &told);
            cards.iter().map(|card| card.name.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(names(None), ["EVO4", "MOTU M Series"]);
        // Its volume is only said to be set here where Windows can.
        let fixed: Vec<bool> = cards(&ends, None, &told).iter().map(|card| card.fixed).collect();
        assert_eq!(fixed, [false, true]);
        assert_eq!(names(Some(&ends[0])), ["MOTU M Series"]);
        assert!(cards(&example(), None, &told).is_empty());
        assert_eq!(row(&ends[0], None, &told).card.maker, "EVO");
    }

    #[test]
    fn a_headset_is_found_by_its_name_in_windows() {
        let ends = example();
        let found = ends_of(&ends, Some("HyperX Cloud Alpha Wireless"));
        assert_eq!(found.iter().map(|end| end.output).collect::<Vec<_>>(), [true, false]);
        assert!(ends_of(&ends, None).is_empty() && ends_of(&ends, Some("")).is_empty());
    }
}
