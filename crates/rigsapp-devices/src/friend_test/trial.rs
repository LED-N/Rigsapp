//! Changes made for a moment, each asked for first, on devices that only keep them in working
//! memory. Never on one that writes what it is given for good (the small makers, the keyboards
//! that keep their settings, the profiles of a mouse), nor on one that could not be put back.

use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::Duration;

use rigsapp_core::device_db::{DeviceDb, DeviceSpec, KeySpec};
use rigsapp_hid::color::Rgb;
use rigsapp_hid::corsair_nxp::live::Board as LiveBoard;
use rigsapp_hid::key_colours::KeyColours;
use rigsapp_hid::logitech_hidpp20::options::{OptionKind, OptionValue};
use rigsapp_hid::logitech_hidpp20::{Light, LightKind};
use rigsapp_hid::steelseries_apex::Board as ApexBoard;

use crate::Error;
use crate::corsair::{Drivers, News};
use crate::keyboard::AnyKeyboard;
use crate::logitech::{self, Device, Maker, Wanted};
use crate::open::{self, Family};
use crate::painters::Painters;

const GREEN: Rgb = Rgb::new(0x00, 0xFF, 0x00);
const RED: Rgb = Rgb::new(0xFF, 0x00, 0x00);
/// How many keys are red among the green ones, to check that each number is the right key.
const RED_KEYS: usize = 8;

/// What the user is to look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// Everything green, and these keys red (named by their number, or by their id).
    Green { red: Vec<String> },
    /// The pointer goes at another speed.
    Dpi { from: i32, to: i32 },
}

type Step = Box<dyn FnMut() -> Result<(), Error>>;

/// One such change. Whatever happens (an error, Ctrl+C), it is put back when it is let go.
pub struct Trial {
    pub what: What,
    show: Step,
    back: Step,
    /// Shown, or half shown: to put back.
    lent: bool,
}

impl Trial {
    pub fn new(what: What, show: Step, back: Step) -> Self {
        Self {
            what,
            show,
            back,
            lent: false,
        }
    }

    pub fn show(&mut self) -> Result<(), Error> {
        self.lent = true;
        (self.show)()
    }

    /// Nothing to do when nothing was shown. After a failure, it is tried once more.
    pub fn put_back(&mut self) -> Result<(), Error> {
        if !self.lent {
            return Ok(());
        }
        (self.back)().or_else(|_| (self.back)())?;
        self.lent = false;
        Ok(())
    }
}

/// Like a C++ destructor: runs on every way out.
impl Drop for Trial {
    fn drop(&mut self) {
        let _ = self.put_back();
    }
}

/// What can be tried on `device`: nothing, unless it forgets it by itself and Rigsapp knows how
/// to put it back.
pub fn on_device(device: &Device) -> Vec<Trial> {
    let mut trials = Vec::new();
    if let Some((light, red)) = green_light(device)
        && let Some((show, back)) = light_steps(device, light)
    {
        trials.push(Trial::new(What::Green { red }, show, back));
    }
    if let Some((from, to)) = other_dpi(device) {
        let step = |value: i32| -> Step {
            let device = device.clone();
            Box::new(move || {
                let now = logitech::set_option(&device, "dpi", value.into())?.option.value;
                if now == OptionValue::Number(value) {
                    Ok(())
                } else {
                    Err(format!("the mouse says {now:?} instead of {value} DPI").into())
                }
            })
        };
        trials.push(Trial::new(What::Dpi { from, to }, step(to), step(from)));
    }
    trials
}

/// Green everywhere, with a few red keys on a keyboard, if the device shows plain colours.
fn green_light(device: &Device) -> Option<(Light, Vec<String>)> {
    // Logitech and Razer give their own lights back; Corsair's and HyperX's come back when nobody
    // drives them. The others either keep what they are given, or cannot be put back.
    if !matches!(
        device.maker,
        Maker::Logitech | Maker::Razer | Maker::Corsair | Maker::HyperX
    ) {
        return None;
    }
    let lights = device.lights.as_ref()?;
    if !lights.kinds().contains(&LightKind::Colours) {
        return None;
    }
    let red = spread(&lights.keys);
    let light = Light::Colours {
        everywhere: GREEN,
        keys: red.iter().map(|&&key| (key, RED)).collect(),
    };
    let names = red.iter().map(|key| format!("0x{key:02X}")).collect();
    lights.accepts(&light).then_some((light, names))
}

/// A few, from the first to the last; none when there are too few to be a keyboard.
fn spread<T>(all: &[T]) -> Vec<&T> {
    if all.len() < 4 * RED_KEYS {
        return Vec::new();
    }
    (0..RED_KEYS)
        .map(|n| &all[n * (all.len() - 1) / (RED_KEYS - 1)])
        .collect()
}

fn light_steps(device: &Device, light: Light) -> Option<(Step, Step)> {
    let (shown, given_back) = (device.clone(), device.clone());
    Some(match device.maker {
        Maker::Logitech | Maker::Razer => (
            Box::new(move || logitech::set_light(&shown, Some(&light)).map(|_| ())),
            Box::new(move || logitech::set_light(&given_back, None).map(|_| ())),
        ),
        Maker::Corsair => {
            let said = Said::default();
            let heard = said.clone();
            let drivers = Arc::new(Mutex::new(Drivers::new(Arc::new(move |_, news| {
                if let News::Said(text) = news {
                    heard.add(text);
                }
            }))));
            let driving = Arc::clone(&drivers);
            (
                Box::new(move || {
                    let wanted = Wanted {
                        light: Some(light.clone()),
                        ..Wanted::default()
                    };
                    lock(&driving).give(&shown, wanted);
                    said.after_a_moment()
                }),
                Box::new(move || {
                    lock(&drivers).stop_all();
                    Ok(())
                }),
            )
        }
        Maker::HyperX => {
            let said = Said::default();
            let heard = said.clone();
            let painters = Arc::new(Mutex::new(Painters::new(Arc::new(move |_, news| {
                if let News::Said(text) = news {
                    heard.add(text);
                }
            }))));
            let painting = Arc::clone(&painters);
            (
                Box::new(move || {
                    lock(&painting).give(&shown, Some(light.clone()));
                    said.after_a_moment()
                }),
                Box::new(move || {
                    lock(&painters).stop_all();
                    Ok(())
                }),
            )
        }
        _ => return None,
    })
}

fn lock<T>(shared: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a thread that lights a device says went wrong.
#[derive(Clone, Default)]
struct Said(Arc<Mutex<Vec<String>>>);

impl Said {
    fn add(&self, text: String) {
        lock(&self.0).push(text);
    }

    /// Lets the light come, then tells what was said since: for the report, the user sees
    /// whether it is lit.
    fn after_a_moment(&self) -> Result<(), Error> {
        thread::sleep(Duration::from_millis(1500));
        let said = std::mem::take(&mut *lock(&self.0));
        if said.is_empty() {
            Ok(())
        } else {
            Err(said.join("; ").into())
        }
    }
}

/// Twice faster, or half as fast when it cannot. Razer only: it tells its DPI, takes one in its
/// working memory, and forgets it when it is turned off.
fn other_dpi(device: &Device) -> Option<(i32, i32)> {
    if device.maker != Maker::Razer || device.guessed.iter().any(|id| id == "dpi") {
        return None;
    }
    let option = device.options.iter().find(|option| option.id == "dpi")?;
    let OptionKind::Range { min, step, .. } = option.kind else {
        return None;
    };
    let from = option.value.number()?;
    // Put back, it must be exactly as it was: a value between two steps is only shown rounded,
    // and the true one comes with the vertical DPI.
    let vertical = device.options.iter().find(|option| option.id == "dpi-vertical")?;
    if u32::try_from(from).ok() != Some(vertical.detail) {
        return None;
    }
    let half = from / 2 / step.max(1) * step.max(1);
    let other = [from * 2, half.max(min)];
    let to = other.into_iter().find(|&to| to != from && option.accepts(to.into()))?;
    Some((from, to))
}

/// The same green light on a keyboard of the device base, when it goes back to its own by
/// itself. Not Corsair's older ones nor the Apex 3: only a replug does.
pub fn on_keyboard(spec: &DeviceSpec) -> Option<Trial> {
    let gives_back = match Family::of(spec.protocol) {
        Family::Streak => true,
        Family::CorsairLive => LiveBoard::of(spec.product_id).is_some_and(LiveBoard::is_led),
        Family::Apex => ApexBoard::of(spec.product_id).is_some_and(ApexBoard::has_own_lighting),
        _ => false,
    };
    if !gives_back {
        return None;
    }
    let (colours, red) = keyboard_colours(&spec.keys);
    let keep_alive = Family::of(spec.protocol).keep_alive();
    let id = spec.id.clone();
    let running: Arc<Mutex<Option<Lit>>> = Arc::default();
    let stopping = Arc::clone(&running);
    Some(Trial::new(
        What::Green { red },
        Box::new(move || {
            *lock(&running) = Some(Lit::start(id.clone(), colours.clone(), keep_alive)?);
            Ok(())
        }),
        Box::new(move || match lock(&stopping).take() {
            Some(lit) => lit.stop(),
            None => Ok(()),
        }),
    ))
}

fn keyboard_colours(keys: &[KeySpec]) -> (KeyColours, Vec<String>) {
    let mut colours = KeyColours::default();
    for key in keys {
        colours.set(key.led, GREEN);
    }
    let red = spread(keys);
    for key in &red {
        colours.set(key.led, RED);
    }
    (colours, red.iter().map(|key| key.id.clone()).collect())
}

/// A keyboard held lit by a thread of its own: some go back to their own light when they hear
/// nothing for a while.
struct Lit {
    stop: mpsc::Sender<()>,
    thread: thread::JoinHandle<Result<(), String>>,
}

impl Lit {
    fn start(id: String, colours: KeyColours, keep_alive: Option<Duration>) -> Result<Self, Error> {
        let (stop, stopped) = mpsc::channel::<()>();
        let (tell, told) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("keyboard trial".to_owned())
            .spawn(move || {
                let mut keyboard = DeviceDb::builtin()
                    .map_err(Error::from)
                    .and_then(|db| open::by_id(&db, &id))
                    .and_then(AnyKeyboard::from_opened)
                    .map_err(|error| error.to_string())?;
                let shown = keyboard.board.show(&colours, 3).map_err(|error| error.to_string());
                let _ = tell.send(shown);
                let wait = keep_alive.unwrap_or(Duration::from_secs(3600));
                while matches!(stopped.recv_timeout(wait), Err(mpsc::RecvTimeoutError::Timeout)) {
                    if keep_alive.is_some() {
                        keyboard.board.keep_alive().map_err(|error| error.to_string())?;
                    }
                }
                keyboard.board.release().map_err(|error| error.to_string())
            })?;
        let lit = Self { stop, thread };
        match told.recv() {
            Ok(Ok(())) => Ok(lit),
            Ok(Err(error)) => {
                let _ = lit.stop();
                Err(error.into())
            }
            // It could not be opened.
            Err(_) => match lit.stop() {
                Err(error) => Err(error),
                Ok(()) => Err("the keyboard was not lit".into()),
            },
        }
    }

    fn stop(self) -> Result<(), Error> {
        drop(self.stop);
        match self.thread.join() {
            Ok(done) => Ok(done?),
            Err(_) => Err("the thread of the keyboard panicked".into()),
        }
    }
}
