//! A thread for each device whose light Rigsapp draws picture by picture: those of HyperX, whatever it is,
//! the keyboards of Razer and Logitech while they show a scene, which none of their effects does, and
//! those that would keep a light given the usual way ([`crate::kept_keyboards`]).
//! A still picture is sent again now and then: a HyperX device would go back to its own. No thread
//! runs without a light to show. They all follow the same clock ([`beat`]), as Corsair's and the
//! keyboards of the device base do.
//!
//! How fast the keyboards of Razer and Logitech take pictures is not documented: they get few of
//! them, and always the time to rest. Tried on simulated ones only.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rigsapp_core::light_sync::beat;
use rigsapp_hid::Transport;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::drawn_lights::on_keys;
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::hyperx_lights::{FRAME_MS, Painter, moves, picture};
use rigsapp_hid::logitech_hidpp20::{Hidpp20Device, Light, Lights};
use rigsapp_hid::razer::Razer;

use crate::corsair::{News, Sink};
use crate::kept_keyboards::OnLoan;
use crate::logitech::{self, Device, Maker};
use crate::{hyperx, razer};

/// After a picture that did not reach the device: it was perhaps just plugged in, or another
/// program lights it.
const TRY_AGAIN: Duration = Duration::from_secs(5);
/// Between two pictures of a keyboard of Razer or Logitech, and the least it rests after one.
const KEYS_MS: u32 = 100;
const REST: Duration = Duration::from_millis(25);
/// How often such a keyboard gets a whole picture: something else may have lit it meanwhile.
const KEYS_KEEP_MS: u32 = 3000;
/// How long the last picture of a thread told to stop is waited for.
const LAST: Duration = Duration::from_secs(1);
const STACK_SIZE: usize = 256 * 1024;

enum Order {
    Show(Light),
    Seen(bool),
}

/// An open device that shows what is drawn for it.
trait Canvas {
    /// `light`, `ms` after it began.
    fn draw(&mut self, light: &Light, ms: u64) -> Result<(), String>;
    /// Between two pictures of a moving light, and of a still one.
    fn frame_ms(&self) -> u32;
    fn keep_ms(&self) -> u32;
    /// The least between the end of a picture and the next one.
    fn rest(&self) -> Duration {
        Duration::ZERO
    }
    /// Nothing more comes.
    fn leave(&mut self) {}
}

impl<T: Transport> Canvas for Painter<T> {
    fn draw(&mut self, light: &Light, ms: u64) -> Result<(), String> {
        let picture = picture(self.model(), light, ms);
        self.show(&picture).map_err(|error| error.to_string())
    }

    fn frame_ms(&self) -> u32 {
        FRAME_MS.min(self.keep_ms())
    }

    fn keep_ms(&self) -> u32 {
        self.model().keep_ms
    }
}

enum Board<T: Transport> {
    Razer(Razer<T>),
    Logitech(Box<Hidpp20Device<T>>),
}

/// A keyboard with effects of its own, that also takes a colour for each key.
struct Keys<T: Transport> {
    board: Board<T>,
    lights: Lights,
    shown: Vec<(u8, Rgb)>,
    whole_at: Option<Instant>,
}

impl<T: Transport> Keys<T> {
    fn new(board: Board<T>, lights: Lights) -> Self {
        Self {
            board,
            lights,
            shown: Vec::new(),
            whole_at: None,
        }
    }
}

impl<T: Transport> Canvas for Keys<T> {
    fn draw(&mut self, light: &Light, ms: u64) -> Result<(), String> {
        let picture = on_keys(&self.lights.keys, light, ms);
        let keep = Duration::from_millis(KEYS_KEEP_MS.into());
        if self.whole_at.is_none_or(|at| at.elapsed() >= keep) {
            self.shown.clear();
            self.whole_at = Some(Instant::now());
        }
        match &mut self.board {
            Board::Razer(razer) => razer.draw(&picture),
            Board::Logitech(hidpp) => hidpp.draw_keys(&self.lights, &picture, &self.shown),
        }
        .map_err(|error| error.to_string())?;
        self.shown = picture;
        Ok(())
    }

    fn frame_ms(&self) -> u32 {
        KEYS_MS
    }

    fn keep_ms(&self) -> u32 {
        KEYS_KEEP_MS
    }

    fn rest(&self) -> Duration {
        REST
    }
}

/// A keyboard that keeps its settings, lit without them ([`kept_keyboards::OnLoan`]).
impl Canvas for OnLoan {
    fn draw(&mut self, light: &Light, ms: u64) -> Result<(), String> {
        self.show(light, ms).map_err(|error| error.to_string())
    }

    fn frame_ms(&self) -> u32 {
        OnLoan::frame_ms(self)
    }

    fn keep_ms(&self) -> u32 {
        OnLoan::keep_ms(self)
    }

    fn rest(&self) -> Duration {
        REST
    }

    fn leave(&mut self) {
        self.give_back();
    }
}

fn open_keys(device: &Device) -> Result<Keys<HidTransport>, String> {
    let lights = device.lights.clone().ok_or("it has no light")?;
    let board = match device.maker {
        Maker::Razer => match razer::open_same(device) {
            Ok(razer::Open::Device(razer)) => Ok(Board::Razer(razer)),
            Ok(_) => Err("it is no keyboard".to_owned()),
            Err(error) => Err(error.to_string()),
        },
        _ => logitech::open_same(device)
            .map(|hidpp| Board::Logitech(Box::new(hidpp)))
            .map_err(|error| error.to_string()),
    }?;
    Ok(Keys::new(board, lights))
}

struct Work {
    /// Let go, the thread ends.
    orders: Sender<Order>,
    endpoint: String,
    light: Light,
    thread: JoinHandle<()>,
}

/// Waits for the last picture of a device: what it is asked next would be painted over.
pub fn wait_for(last: &JoinHandle<()>) {
    let end = Instant::now() + LAST;
    while !last.is_finished() && Instant::now() < end {
        thread::sleep(Duration::from_millis(5));
    }
}

pub struct Painters {
    sink: Sink,
    works: HashMap<String, Work>,
    /// Told to stop, by device.
    ending: HashMap<String, JoinHandle<()>>,
    seen: bool,
}

impl Painters {
    pub fn new(sink: Sink) -> Self {
        Self {
            sink,
            works: HashMap::new(),
            ending: HashMap::new(),
            seen: true,
        }
    }

    /// Has `device` show `light` from now on; `None`: its own. Returns at once.
    pub fn give(&mut self, device: &Device, light: Option<Light>) {
        let Some(light) = light.filter(|_| device.lights.is_some() || device.live.is_some()) else {
            self.end(&device.key);
            return;
        };
        if let Some(work) = self.works.get_mut(&device.key)
            && work.endpoint == device.place.endpoint
        {
            if work.light == light {
                return;
            }
            work.light = light.clone();
            if work.orders.send(Order::Show(light.clone())).is_ok() {
                return;
            }
        }
        self.end(&device.key);
        match self.start(device, light.clone()) {
            Ok((orders, thread)) => {
                let endpoint = device.place.endpoint.clone();
                let work = Work {
                    orders,
                    endpoint,
                    light,
                    thread,
                };
                self.works.insert(device.key.clone(), work);
            }
            Err(error) => (self.sink)(&device.key, News::Said(format!("not lit: {error}"))),
        }
    }

    fn end(&mut self, key: &str) {
        self.ending.retain(|_, thread| !thread.is_finished());
        if let Some(work) = self.works.remove(key) {
            drop(work.orders);
            self.ending.insert(key.to_owned(), work.thread);
        }
    }

    /// The thread that may still send `device` its last picture ([`wait_for`]).
    pub fn ending(&mut self, device: &str) -> Option<JoinHandle<()>> {
        self.ending.remove(device)
    }

    /// Lets go of the others.
    pub fn keep(&mut self, keys: &[&str]) {
        let gone: Vec<String> = (self.works.keys())
            .filter(|key| !keys.contains(&key.as_str()))
            .cloned()
            .collect();
        for key in gone {
            self.end(&key);
        }
    }

    /// A moving light stands still while nobody can see it.
    pub fn screen_seen(&mut self, seen: bool) {
        self.seen = seen;
        for work in self.works.values() {
            let _ = work.orders.send(Order::Seen(seen));
        }
    }

    pub fn stop_all(&mut self) {
        self.keep(&[]);
        for (_, thread) in self.ending.drain() {
            wait_for(&thread);
        }
    }

    fn start(&self, device: &Device, light: Light) -> std::io::Result<(Sender<Order>, JoinHandle<()>)> {
        let (orders, received) = mpsc::channel();
        let (sink, key, device, seen) = (self.sink.clone(), device.key.clone(), device.clone(), self.seen);
        let thread = thread::Builder::new()
            .name("drawn lights".to_owned())
            .stack_size(STACK_SIZE)
            .spawn(move || {
                let say = |said: String| sink(&key, News::Said(said));
                if device.maker == Maker::HyperX {
                    paint(light, seen, &received, || hyperx::open_lamps(&device.place), &say);
                } else if let Some(live) = &device.live {
                    let open = || OnLoan::new(&device, live.clone());
                    paint(light, seen, &received, open, &say);
                } else {
                    paint(light, seen, &received, || open_keys(&device), &say);
                }
            })?;
        Ok((orders, thread))
    }
}

/// How long the next picture can wait.
fn pause(canvas: &impl Canvas, light: &Light, seen: bool) -> Duration {
    let moves = seen && moves(light);
    let ms = if moves { canvas.frame_ms() } else { canvas.keep_ms() };
    Duration::from_millis(ms.into())
}

fn paint<C: Canvas>(
    mut light: Light,
    mut seen: bool,
    orders: &Receiver<Order>,
    open: impl Fn() -> Result<C, String>,
    say: &dyn Fn(String),
) {
    let mut canvas: Option<C> = None;
    // Said once, not at each picture.
    let mut last = None;
    // Where the light is: it stands still while nobody sees it.
    let mut shown = beat().elapsed();
    loop {
        if seen {
            shown = beat().elapsed();
        }
        let started = Instant::now();
        let sent = match canvas.take() {
            Some(open) => Ok(open),
            None => open(),
        }
        .and_then(|mut open| {
            let ms = u64::try_from(shown.as_millis()).unwrap_or(u64::MAX);
            open.draw(&light, ms)?;
            Ok(open)
        });
        let wait = match sent {
            Ok(open) => {
                last = None;
                let wait = pause(&open, &light, seen)
                    .saturating_sub(started.elapsed())
                    .max(open.rest());
                canvas = Some(open);
                wait
            }
            Err(error) => {
                if last.as_ref() != Some(&error) {
                    say(format!("not lit: {error}"));
                    last = Some(error);
                }
                TRY_AGAIN
            }
        };
        match orders.recv_timeout(wait) {
            Ok(Order::Show(other)) => {
                light = other;
            }
            Ok(Order::Seen(now)) => seen = now,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    if let Some(mut canvas) = canvas {
        canvas.leave();
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_core::light_show::Painted;
    use rigsapp_hid::fake::{SimulatedLamps, SimulatedLogitech, SimulatedRazer};
    use rigsapp_hid::hyperx_lights::models;
    use rigsapp_hid::razer::models as razer_models;

    use super::*;

    const QUADCAST_S: (u16, u16) = (0x0951, 0x171F);

    fn red() -> Light {
        Light::Colours {
            everywhere: Rgb::new(255, 0, 0),
            keys: Vec::new(),
        }
    }

    #[test]
    fn a_picture_is_sent_again_until_the_light_is_given_up() {
        let model = models::of(QUADCAST_S.0, QUADCAST_S.1).unwrap();
        let fake = SimulatedLamps::lamps(false);
        let (orders, received) = mpsc::channel();
        let lamps = fake.clone();
        let thread = thread::spawn(move || {
            let open = || Ok(Painter::new(lamps.clone(), model).without_pauses());
            paint(red(), true, &received, open, &|said| panic!("{said}"));
        });
        let end = Instant::now() + Duration::from_secs(10);
        while fake.state().sent.len() < 6 && Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
        }
        orders.send(Order::Show(Light::Off)).unwrap();
        while fake
            .state()
            .sent
            .last()
            .is_none_or(|last| last[1] != 4 || last[2] != 0xF2)
            || fake
                .state()
                .sent
                .iter()
                .rev()
                .nth(1)
                .is_none_or(|colours| colours[2] != 0)
        {
            assert!(Instant::now() < end, "the other light is not shown");
            thread::sleep(Duration::from_millis(5));
        }
        drop(orders);
        thread.join().unwrap();
        assert!(fake.state().sent.len() >= 8);
    }

    #[test]
    fn a_still_picture_or_one_nobody_sees_costs_less() {
        let keyboard = models::of(0x0951, 0x16E5).unwrap();
        let keyboard = &Painter::new(SimulatedLamps::lamps(false), keyboard);
        let cycle = Light::Cycle {
            period_ms: 5000,
            brightness: 100,
        };
        assert_eq!(pause(keyboard, &cycle, true), Duration::from_millis(50));
        assert_eq!(pause(keyboard, &cycle, false), Duration::from_millis(1000));
        assert_eq!(pause(keyboard, &red(), true), Duration::from_millis(1000));
    }

    fn scene(id: &str) -> Light {
        Light::Painted {
            scene: Painted::new(rigsapp_core::light_show::scene(id).unwrap()),
            period_ms: 3000,
            brightness: 100,
        }
    }

    #[test]
    fn a_scene_moves_on_a_razer_keyboard() {
        let model = razer_models::MODELS
            .iter()
            .find(|model| model.product_id == 0x0287)
            .unwrap();
        let mut razer = Razer::with_wait(SimulatedRazer::new(model), model, Duration::ZERO).unwrap();
        let lights = razer.lights().unwrap();
        assert!(lights.accepts(&scene("code")));
        // What it shows before the first picture, or if none follows: the look, still.
        razer.show_light(&scene("aurora")).unwrap();
        let mut keys = Keys::new(Board::Razer(razer), lights);
        for ms in [0, 700] {
            keys.draw(&scene("code"), ms).unwrap();
        }
        let Board::Razer(razer) = &keys.board else {
            unreachable!()
        };
        let is_row = |(class, command, args): &&(u8, u8, Vec<u8>)| (*class, *command, args[2]) == (0x0F, 0x03, 3);
        let rows: Vec<_> = razer.transport().writes.iter().filter(is_row).rev().take(2).collect();
        assert_ne!(rows[0], rows[1]);
    }

    #[test]
    fn a_scene_moves_on_a_logitech_keyboard_with_a_cable() {
        for device in [SimulatedLogitech::g915(), SimulatedLogitech::g810()] {
            let mut radio = Hidpp20Device::new(device.clone(), 1);
            assert!(!radio.lights().unwrap().unwrap().accepts(&scene("code")));
            let mut hidpp = Hidpp20Device::new(device, 0xFF);
            let lights = hidpp.lights().unwrap().unwrap();
            assert!(lights.accepts(&scene("code")));
            hidpp.show_light(&lights, &scene("aurora")).unwrap();
            let mut keys = Keys::new(Board::Logitech(Box::new(hidpp)), lights);
            for ms in [0, 0, 700, 1400] {
                keys.draw(&scene("lava"), ms).unwrap();
            }
            assert_eq!(keys.shown, on_keys(&keys.lights.keys, &scene("lava"), 1400));
        }
    }

    #[test]
    fn what_goes_wrong_is_said_once() {
        let (orders, received) = mpsc::channel();
        orders.send(Order::Seen(false)).unwrap();
        orders.send(Order::Seen(true)).unwrap();
        drop(orders);
        let said = std::cell::RefCell::new(Vec::new());
        let open = || Err::<Painter<SimulatedLamps>, _>("gone".to_owned());
        paint(red(), true, &received, open, &|one| said.borrow_mut().push(one));
        assert_eq!(*said.borrow(), ["not lit: gone"]);
    }
}
