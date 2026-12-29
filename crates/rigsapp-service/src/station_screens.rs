//! The small screen of the station of an Arctis headset, filled by Rigsapp when the user chose so:
//! a thread for each, that sleeps until the picture changes. No Win32 here.
//!
//! The station draws its own screen when its wheel is turned: the picture is sent again every few
//! seconds, and comes back over it. Left alone, stopped or with nobody to look at it (an OLED
//! wears where it is lit), it shows its own.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rigsapp_core::log;
use rigsapp_core::screen::{BatteryFact, HEIGHT, Page, Screen};
use rigsapp_devices::logitech::Device;
use rigsapp_devices::steelseries::{self, STATION_SCREEN};
use rigsapp_hid::Transport;
use rigsapp_hid::steelseries_headsets::{SCREEN_HEIGHT, StationScreen};

use crate::screen_pages::Pages;

/// The picture is sent again after this, over what the station drew.
const AGAIN: Duration = Duration::from_secs(5);
/// A station that does not answer is tried again after these, then left until something is said
/// of it.
const RETRIES: [Duration; 3] = [Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(20)];

enum Order {
    Show(i32),
    Seen(bool),
    Batteries(Vec<BatteryFact>),
    /// What plays may have changed.
    Music,
    Stop,
}

struct Work {
    orders: Sender<Order>,
    endpoint: String,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Work {
    /// The thread ends by itself: nobody waits for a station that no longer answers.
    fn drop(&mut self) {
        let _ = self.orders.send(Order::Stop);
    }
}

pub struct StationScreens {
    works: HashMap<String, Work>,
    seen: bool,
    batteries: Vec<BatteryFact>,
}

/// What the choice of the user's shows; `None`: the station's own screen.
fn screen_of(shown: i32) -> Option<Screen> {
    let clock = |date| Page::Clock { seconds: false, date };
    let pages = match shown {
        1 => vec![clock(false)],
        2 => vec![clock(true)],
        3 => vec![Page::System],
        // Nothing plays: the time, rather than nothing.
        4 => vec![Page::Music],
        5 => vec![Page::Batteries],
        6 => vec![clock(true), Page::System, Page::Music, Page::Batteries],
        _ => return None,
    };
    Some(Screen {
        pages,
        ..Screen::default()
    })
}

impl StationScreens {
    pub fn new() -> Self {
        Self {
            works: HashMap::new(),
            seen: true,
            batteries: Vec::new(),
        }
    }

    /// Fills the screens of these headsets as their users chose, and gives the others back.
    pub fn follow<'a>(&mut self, devices: impl Iterator<Item = &'a Device>) {
        let mut kept = Vec::new();
        for device in devices {
            let option = device.options.iter().find(|option| option.id == STATION_SCREEN);
            let shown = option.and_then(|option| option.value.number()).unwrap_or(0);
            if screen_of(shown).is_none() {
                continue;
            }
            let at_place = |work: &&Work| work.endpoint == device.place.endpoint;
            match self.works.get(&device.key).filter(at_place) {
                Some(work) => drop(work.orders.send(Order::Show(shown))),
                None => match self.start(device, shown) {
                    Ok(work) => drop(self.works.insert(device.key.clone(), work)),
                    Err(error) => log::line(format_args!("{}: its screen is not filled: {error}.", device.name)),
                },
            }
            kept.push(device.key.clone());
        }
        self.works.retain(|key, _| kept.contains(key));
    }

    pub fn screen_seen(&mut self, seen: bool) {
        self.seen = seen;
        for work in self.works.values() {
            let _ = work.orders.send(Order::Seen(seen));
        }
    }

    pub fn batteries(&mut self, batteries: &[BatteryFact]) {
        if self.batteries != batteries {
            self.batteries = batteries.to_vec();
            for work in self.works.values() {
                let _ = work.orders.send(Order::Batteries(self.batteries.clone()));
            }
        }
    }

    /// The program stops: waits until the stations show their own screen again.
    pub fn stop_all(&mut self) {
        for (_, mut work) in self.works.drain() {
            let thread = work.thread.take();
            drop(work);
            if let Some(thread) = thread {
                let _ = thread.join();
            }
        }
    }

    fn start(&self, device: &Device, shown: i32) -> std::io::Result<Work> {
        let (orders, inbox) = mpsc::channel();
        for order in [
            Order::Show(shown),
            Order::Seen(self.seen),
            Order::Batteries(self.batteries.clone()),
        ] {
            let _ = orders.send(order);
        }
        let told = orders.clone();
        let (place, name) = (device.place.clone(), device.name.clone());
        let thread = thread::Builder::new()
            .name("station screen".to_owned())
            .spawn(move || {
                let pages = Pages::new(move || drop(told.send(Order::Music)));
                let open = || steelseries::open_station(&place).map_err(|error| error.to_string());
                let say = |said: &str| log::line(format_args!("{name}: {said}."));
                fill(pages, &inbox, open, &say);
            })?;
        Ok(Work {
            orders,
            endpoint: device.place.endpoint.clone(),
            thread: Some(thread),
        })
    }
}

/// Fills one screen until it is told to stop.
fn fill<T: Transport>(
    mut pages: Pages,
    orders: &Receiver<Order>,
    open: impl Fn() -> Result<StationScreen<T>, String>,
    say: &dyn Fn(&str),
) {
    let clock = Screen {
        pages: vec![Page::Clock {
            seconds: false,
            date: true,
        }],
        ..Screen::default()
    };
    let mut shown = 0;
    let mut screen = Screen::default();
    let mut seen = true;
    let mut station: Option<StationScreen<T>> = None;
    let mut failures = 0;
    loop {
        let now = Instant::now();
        let picture = if seen && !screen.pages.is_empty() {
            pages.draw(&screen, now).or_else(|| pages.draw(&clock, now))
        } else {
            pages.rest(&Screen::default());
            None
        };
        let wait = match picture {
            None => {
                if let Some(mut station) = station.take() {
                    let _ = station.release();
                }
                None
            }
            Some((canvas, wait)) => {
                let sent = match station.take() {
                    Some(station) => Ok(station),
                    None => open(),
                }
                .and_then(|mut station| {
                    // In the middle: the pages are drawn for a screen less high.
                    let above = (SCREEN_HEIGHT - HEIGHT) / 2;
                    let lit = |x, y: usize| y.checked_sub(above).is_some_and(|y| canvas.get(x, y));
                    station.show(lit).map_err(|error| error.to_string())?;
                    Ok(station)
                });
                match sent {
                    Ok(open) => {
                        station = Some(open);
                        failures = 0;
                        Some(wait.map_or(AGAIN, |wait| wait.min(AGAIN)))
                    }
                    Err(error) => {
                        if failures == 0 {
                            say(&format!("its screen is not filled: {error}"));
                        }
                        failures += 1;
                        RETRIES.get(failures - 1).copied()
                    }
                }
            }
        };
        let mut next = match wait {
            Some(wait) => match orders.recv_timeout(wait) {
                Ok(order) => Some(order),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => match orders.recv() {
                Ok(order) => Some(order),
                Err(_) => break,
            },
        };
        let mut stop = false;
        while let Some(order) = next {
            match order {
                Order::Show(asked) => {
                    failures = 0;
                    if asked != shown {
                        shown = asked;
                        screen = screen_of(asked).unwrap_or_default();
                        pages.start_again();
                    }
                }
                Order::Seen(now) => seen = now,
                Order::Batteries(batteries) => pages.facts.batteries = batteries,
                Order::Music => pages.hear_track(),
                Order::Stop => stop = true,
            }
            next = orders.try_recv().ok();
        }
        if stop {
            break;
        }
    }
    if let Some(mut station) = station {
        let _ = station.release();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use rigsapp_hid::TransportError;

    use super::*;

    /// A station: what it was sent, without the number of the report.
    #[derive(Clone, Default)]
    struct Station(Arc<std::sync::Mutex<Vec<Vec<u8>>>>);

    impl Station {
        fn sent(&self) -> Vec<Vec<u8>> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Transport for Station {
        fn can_write(&self, _report_id: u8) -> bool {
            true
        }

        fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
            self.0.lock().unwrap().push(report[1..].to_vec());
            Ok(())
        }

        fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
            self.write(report)
        }

        fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
            Ok(None)
        }
    }

    fn wait_for(what: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !what() {
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_station_gets_the_time_and_its_own_screen_back() {
        let station = Station::default();
        let (orders, inbox) = mpsc::channel();
        orders.send(Order::Show(4)).unwrap();
        let filled = station.clone();
        let thread = thread::spawn(move || {
            let mut pages = Pages::new(|| {});
            pages.silent();
            fill(pages, &inbox, || Ok(StationScreen::new(filled.clone(), 6)), &|said| {
                panic!("{said}")
            });
        });
        // Nothing plays: the time is shown.
        wait_for(|| station.sent().len() == 2);
        let sent = station.sent();
        assert_eq!((sent[0][0], sent[1][1]), (0x93, 64));
        assert!(sent[0][5..].iter().any(|byte| *byte != 0));
        orders.send(Order::Seen(false)).unwrap();
        wait_for(|| station.sent().len() == 3);
        assert_eq!(station.sent()[2], [0x95]);
        orders.send(Order::Seen(true)).unwrap();
        wait_for(|| station.sent().len() == 5);
        orders.send(Order::Stop).unwrap();
        thread.join().unwrap();
        assert_eq!(station.sent()[5..], [vec![0x95]]);
    }

    #[test]
    fn what_goes_wrong_is_said_once() {
        let (orders, inbox) = mpsc::channel();
        orders.send(Order::Show(1)).unwrap();
        orders.send(Order::Stop).unwrap();
        let said = Rc::new(RefCell::new(Vec::new()));
        fill(
            Pages::new(|| {}),
            &inbox,
            || Err::<StationScreen<Station>, _>("gone".to_owned()),
            &|one| said.borrow_mut().push(one.to_owned()),
        );
        assert!(said.borrow().len() <= 1);
    }

    #[test]
    fn every_choice_but_the_first_has_pages() {
        for shown in steelseries::STATION_PAGES {
            let screen = screen_of(shown);
            assert_eq!(screen.is_none(), shown == 0);
            assert!(screen.is_none_or(|screen| screen.check().is_ok()));
        }
    }
}
