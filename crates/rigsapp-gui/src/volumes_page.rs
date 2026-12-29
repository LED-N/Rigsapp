//! How loud Windows plays or listens on each device (`ui/volumes.slint`): the headset's two
//! ends on its page, every device on the mixer's. Windows is asked on a thread of its own, when
//! such a page opens or the window is in front again.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};

use rigsapp_audio::{Direction, device_volume, list_devices, set_device_muted, set_device_volume};
use rigsapp_core::log;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::{AppWindow, Controller, DeviceVolume, HEADSET_PAGE, MIXER_PAGE, Volumes, sync_rows, with_controller};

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
}

pub struct VolumesState {
    ends: Vec<End>,
    headset: Rc<VecModel<DeviceVolume>>,
    every: Rc<VecModel<DeviceVolume>>,
    /// `None`: the demo, which changes nothing in Windows.
    asks: Option<Sender<Ask>>,
}

impl VolumesState {
    pub fn new(demo: bool) -> Self {
        let mut state = Self {
            ends: Vec::new(),
            headset: Rc::default(),
            every: Rc::default(),
            asks: None,
        };
        if demo {
            state.ends = example();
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
    })
    .collect()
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
        // One whose volume is not Windows' to set (some digital outputs) is left out.
        let Ok(volume) = device_volume(&device.id) else {
            continue;
        };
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
            level: volume.level,
            muted: volume.muted,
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
fn model(name: &str) -> &str {
    let inside = name
        .split_once('(')
        .and_then(|(_, rest)| rest.trim_end().strip_suffix(')'))
        .unwrap_or(name);
    crate::view::gear::model_name(inside)
}

/// `heard`: the output the user hears.
fn row(end: &End, heard: Option<&End>) -> DeviceVolume {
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
    }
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

    fn volumes_read(&mut self, ends: Vec<End>) {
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
        let headset = ends_of(&state.ends, self.home.settable_headset());
        sync_rows(
            &state.headset,
            headset.into_iter().map(|end| row(end, current)).collect(),
        );
        sync_rows(&state.every, state.ends.iter().map(|end| row(end, current)).collect());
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
    fn a_headset_is_found_by_its_name_in_windows() {
        let ends = example();
        let found = ends_of(&ends, Some("HyperX Cloud Alpha Wireless"));
        assert_eq!(found.iter().map(|end| end.output).collect::<Vec<_>>(), [true, false]);
        assert!(ends_of(&ends, None).is_empty() && ends_of(&ends, Some("")).is_empty());
    }
}
