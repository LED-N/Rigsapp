//! A thread for each HyperX device whose light the user chose: it sends each picture of a moving
//! light, and a still one again before the device goes back to its own. It does not run without a
//! light to show, and nothing has to be undone when it stops. They all follow the same clock
//! ([`beat`]), as Corsair's and the keyboards do.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use rigsapp_core::light_sync::beat;
use rigsapp_hid::Transport;
use rigsapp_hid::hyperx_lights::models::Model;
use rigsapp_hid::hyperx_lights::{FRAME_MS, Painter, moves, picture};
use rigsapp_hid::logitech_hidpp20::Light;

use crate::corsair::{News, Sink};
use crate::logitech::Device;

/// After a picture that did not reach the device: it was perhaps just plugged in, or another
/// program lights it.
const TRY_AGAIN: Duration = Duration::from_secs(5);
const STACK_SIZE: usize = 256 * 1024;

enum Order {
    Show(Light),
    Seen(bool),
}

struct Work {
    /// Let go, the thread ends.
    orders: Sender<Order>,
    endpoint: String,
    light: Light,
}

pub struct Painters {
    sink: Sink,
    works: HashMap<String, Work>,
    seen: bool,
}

impl Painters {
    pub fn new(sink: Sink) -> Self {
        Self {
            sink,
            works: HashMap::new(),
            seen: true,
        }
    }

    /// Has `device` show `light` from now on; `None`: its own. Returns at once.
    pub fn give(&mut self, device: &Device, light: Option<Light>) {
        let Some(light) = light.filter(|_| device.lights.is_some()) else {
            self.works.remove(&device.key);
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
        self.works.remove(&device.key);
        match self.start(device, light.clone()) {
            Ok(orders) => {
                let endpoint = device.place.endpoint.clone();
                let work = Work {
                    orders,
                    endpoint,
                    light,
                };
                self.works.insert(device.key.clone(), work);
            }
            Err(error) => (self.sink)(&device.key, News::Said(format!("not lit: {error}"))),
        }
    }

    /// Forgets those that are no longer there.
    pub fn keep(&mut self, keys: &[&str]) {
        self.works.retain(|key, _| keys.contains(&key.as_str()));
    }

    /// A moving light stands still while nobody can see it.
    pub fn screen_seen(&mut self, seen: bool) {
        self.seen = seen;
        for work in self.works.values() {
            let _ = work.orders.send(Order::Seen(seen));
        }
    }

    pub fn stop_all(&mut self) {
        self.works.clear();
    }

    fn start(&self, device: &Device, light: Light) -> std::io::Result<Sender<Order>> {
        let (orders, received) = mpsc::channel();
        let (sink, key, place, seen) = (self.sink.clone(), device.key.clone(), device.place.clone(), self.seen);
        thread::Builder::new()
            .name("hyperx lights".to_owned())
            .stack_size(STACK_SIZE)
            .spawn(move || {
                let open = || super::open_lamps(&place);
                let say = |said: String| sink(&key, News::Said(said));
                paint(light, seen, &received, open, &say);
            })?;
        Ok(orders)
    }
}

/// How long the next picture can wait.
fn pause(model: &Model, light: &Light, seen: bool) -> Duration {
    let ms = if seen && moves(light) {
        FRAME_MS.min(model.keep_ms)
    } else {
        model.keep_ms
    };
    Duration::from_millis(ms.into())
}

fn paint<T: Transport>(
    mut light: Light,
    mut seen: bool,
    orders: &Receiver<Order>,
    open: impl Fn() -> Result<Painter<T>, String>,
    say: &dyn Fn(String),
) {
    let mut painter: Option<Painter<T>> = None;
    // Said once, not at each picture.
    let mut last = None;
    // Where the light is: it stands still while nobody sees it.
    let mut shown = beat().elapsed();
    loop {
        if seen {
            shown = beat().elapsed();
        }
        let started = Instant::now();
        let sent = match painter.take() {
            Some(open) => Ok(open),
            None => open(),
        }
        .and_then(|mut open| {
            let ms = u64::try_from(shown.as_millis()).unwrap_or(u64::MAX);
            let picture = picture(open.model(), &light, ms);
            open.show(&picture).map_err(|error| error.to_string())?;
            Ok(open)
        });
        let wait = match sent {
            Ok(open) => {
                last = None;
                let wait = pause(open.model(), &light, seen).saturating_sub(started.elapsed());
                painter = Some(open);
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
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::color::Rgb;
    use rigsapp_hid::fake::SimulatedLamps;
    use rigsapp_hid::hyperx_lights::models;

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
        let cycle = Light::Cycle {
            period_ms: 5000,
            brightness: 100,
        };
        assert_eq!(pause(keyboard, &cycle, true), Duration::from_millis(50));
        assert_eq!(pause(keyboard, &cycle, false), Duration::from_millis(1000));
        assert_eq!(pause(keyboard, &red(), true), Duration::from_millis(1000));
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
