//! Decks of keys with pictures: Elgato Stream Deck, Loupedeck, Razer Stream Controller, and those
//! of Mirabox, Ajazz and Ulanzi. What they show is written here, what is pressed on them read.
//!
//! Written from the documentation of the makers and of the projects that read these devices
//! (python-elgato-streamdeck, the makers' own Stream Dock SDK, mirajazz, ajazz-rs, mirabox-n4pro, streamdock-go, strmdck,
//! ulanzi_studio_niri, loupedeck: facts only, nothing copied). Nothing was tried on a real one.
//!
//! **Nothing is kept by the device**: pictures, brightness and colours are gone once it is
//! unplugged. `allowed` lists the only commands sent (principle 5): never its firmware, nor
//! the picture it keeps for when nothing drives it.
//!
//! A deck is written to ([`Deck`]) and listened to ([`Listener`]) by two threads, each with a
//! handle of its own.

mod discovery;
mod elgato;
mod loupedeck;
mod mirabox;
pub mod models;
pub mod picture;
#[cfg(windows)]
pub(crate) mod serial_port;
#[cfg(test)]
mod tests;
mod ulanzi;

use std::io;
use std::time::Duration;

use crate::transport::{Transport, TransportError};
pub use discovery::{Found, find};
use models::{Coding, Mirabox};
pub use models::{Family, MODELS, Model, Shape};
use picture::Picture;

/// What was done on a deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Keys with a picture, then the plain buttons.
    Key {
        key: u8,
        down: bool,
    },
    Dial {
        dial: u8,
        down: bool,
    },
    /// Clockwise when positive, in steps.
    Turn {
        dial: u8,
        by: i8,
    },
    /// A finger on the screen beside a dial.
    Tap {
        dial: u8,
        long: bool,
    },
    /// A finger dragged along the screen, to the left (or up) for the next page.
    Swipe {
        forward: bool,
    },
    /// The separate screen, pressed.
    Info,
}

/// What is held down, so that only changes are told.
#[derive(Debug, Default)]
pub(crate) struct Held {
    keys: u64,
    dials: u8,
}

impl Held {
    fn key(&mut self, key: u8, down: bool) -> Option<Event> {
        let bit = 1u64.checked_shl(u32::from(key))?;
        let was = self.keys & bit != 0;
        self.keys = if down { self.keys | bit } else { self.keys & !bit };
        (was != down).then_some(Event::Key { key, down })
    }

    fn dial(&mut self, dial: u8, down: bool) -> Option<Event> {
        let bit = 1u8.checked_shl(u32::from(dial))?;
        let was = self.dials & bit != 0;
        self.dials = if down { self.dials | bit } else { self.dials & !bit };
        (was != down).then_some(Event::Dial { dial, down })
    }
}

/// Makes events of what a deck sends.
pub struct Decoder {
    model: &'static Model,
    held: Held,
    inbox: loupedeck::Inbox,
}

impl Decoder {
    pub fn new(model: &'static Model) -> Self {
        Self {
            model,
            held: Held::default(),
            inbox: loupedeck::Inbox::default(),
        }
    }

    pub fn events(&mut self, report: &[u8]) -> Vec<Event> {
        let model = self.model;
        match model.family {
            Family::Elgato | Family::ElgatoFirst | Family::ElgatoMini => elgato::events(model, report, &mut self.held),
            Family::Mirabox(kind) => mirabox::events(kind, model, report, &mut self.held),
            Family::Ulanzi => ulanzi::events(model, report, &mut self.held),
            Family::Loupedeck => self.inbox.take(model, report, &mut self.held),
        }
    }
}

/// The side of a deck that is listened to.
pub struct Listener<T> {
    io: T,
    decoder: Decoder,
}

impl<T: Transport> Listener<T> {
    pub fn new(io: T, model: &'static Model) -> Self {
        Self {
            io,
            decoder: Decoder::new(model),
        }
    }

    /// Sleeps until something is done on the deck, at most `timeout`.
    pub fn listen(&mut self, timeout: Duration) -> Result<Vec<Event>, TransportError> {
        Ok(match self.io.read(timeout)? {
            Some(report) => self.decoder.events(&report),
            None => Vec::new(),
        })
    }
}

/// The side of a deck that is written to.
pub struct Deck<T> {
    io: T,
    model: &'static Model,
    /// Ulanzi: the pictures of the next archive. They all go together.
    waiting: Vec<(u8, Vec<u8>)>,
    /// How many archives, or messages, went.
    count: u32,
    /// The touch strip of a model that takes it whole, and whether it changed.
    strip: Option<(Picture, bool)>,
    /// The screens written since they were last shown.
    written: Vec<[u8; 2]>,
    /// The first Loupedeck CT: a screen for each side.
    three_screens: bool,
}

impl<T: Transport> Deck<T> {
    pub fn new(io: T, model: &'static Model, product_id: u16) -> Self {
        Self {
            io,
            model,
            waiting: Vec::new(),
            count: 0,
            strip: elgato::whole_strip(model).map(|strip| (strip, false)),
            written: Vec::new(),
            three_screens: model.id == "loupedeck-ct" && product_id == 0x0003,
        }
    }

    pub fn model(&self) -> &'static Model {
        self.model
    }

    /// To do once, before anything else.
    pub fn wake(&mut self) -> Result<(), TransportError> {
        match self.model.family {
            Family::Mirabox(kind) => {
                for report in mirabox::wake(kind) {
                    self.write(&report, false)?;
                }
                Ok(())
            }
            Family::Ulanzi => {
                self.write(&ulanzi::listen(), false)?;
                self.write(&ulanzi::tile(), false)
            }
            _ => Ok(()),
        }
    }

    /// How often it must hear from us, or it goes back to its own pictures.
    pub fn keep_alive_every(&self) -> Option<Duration> {
        match self.model.family {
            Family::Mirabox(Mirabox::Akp153 | Mirabox::Akp815 | Mirabox::Akp03 | Mirabox::M293) => None,
            Family::Mirabox(_) | Family::Ulanzi => Some(Duration::from_secs(10)),
            _ => None,
        }
    }

    pub fn keep_alive(&mut self) -> Result<(), TransportError> {
        match self.model.family {
            Family::Mirabox(kind) => self.write(&mirabox::keep_alive(kind), false),
            Family::Ulanzi => self.write(&ulanzi::tile(), false),
            _ => Ok(()),
        }
    }

    pub fn set_brightness(&mut self, percent: u8) -> Result<(), TransportError> {
        let percent = percent.min(100);
        match self.model.family {
            Family::Elgato | Family::ElgatoFirst | Family::ElgatoMini => {
                // The pedal has no screen.
                if self.model.has_screen() {
                    self.set(&elgato::brightness(self.model, percent))?;
                }
                Ok(())
            }
            Family::Mirabox(kind) => self.write(&mirabox::brightness(kind, percent), false),
            Family::Ulanzi => self.write(&ulanzi::brightness(percent), false),
            Family::Loupedeck => {
                let number = self.number();
                self.write(&loupedeck::brightness(number, percent), false)
            }
        }
    }

    /// The picture of a key; seen at the next [`Deck::show`].
    pub fn set_key(&mut self, key: u8, picture: &Picture) -> Result<(), TransportError> {
        let Some(shape) = self.model.key.filter(|_| key < self.model.keys) else {
            return Err(refused("this key has no picture"));
        };
        let small = self.model.silent_size.filter(|_| self.model.silent.contains(&key));
        let data = match small {
            Some((width, height)) => {
                check(shape, picture)?;
                let picture = picture.shrunk(width.into(), height.into());
                coded(Shape { width, height, ..shape }, &picture)?
            }
            None => coded(shape, picture)?,
        };
        match self.model.family {
            Family::Elgato | Family::ElgatoFirst | Family::ElgatoMini => {
                self.write_all(&elgato::key(self.model, key, &data))
            }
            Family::Mirabox(kind) => self.announced(mirabox::key(kind, key, &data)),
            Family::Ulanzi => {
                self.wait(key, data);
                Ok(())
            }
            Family::Loupedeck => {
                let place = loupedeck::key_place(self.model, key, self.three_screens);
                self.draw(place, shape, &data)
            }
        }
    }

    /// The picture beside a dial.
    pub fn set_dial(&mut self, dial: u8, picture: &Picture) -> Result<(), TransportError> {
        let Some(shape) = self.model.dial_screen.filter(|_| dial < self.model.dial_screens) else {
            return Err(refused("this dial has no picture"));
        };
        if self.model.family == Family::Loupedeck {
            let data = coded(shape, picture)?;
            return self.draw(loupedeck::dial_place(dial, self.three_screens), shape, &data);
        }
        if let Some((strip, changed)) = &mut self.strip {
            check(shape, picture)?;
            let left = usize::from(shape.width) * usize::from(dial) * 3;
            let row = strip.width * 3;
            for (y, line) in picture.rgb.chunks_exact(picture.width * 3).enumerate() {
                strip.rgb[y * row + left..][..line.len()].copy_from_slice(line);
            }
            *changed = true;
            return Ok(());
        }
        let data = coded(shape, picture)?;
        if let Family::Mirabox(kind) = self.model.family {
            return self.announced(mirabox::dial(kind, dial, &data));
        }
        let place = [shape.width * u16::from(dial), 0, shape.width, shape.height];
        self.write_all(&elgato::strip(place, &data))
    }

    /// The picture of the separate screen.
    pub fn set_info(&mut self, picture: &Picture) -> Result<(), TransportError> {
        let Some(shape) = self.model.info else {
            return Err(refused("no separate screen"));
        };
        let data = coded(shape, picture)?;
        if self.model.family == Family::Ulanzi {
            self.wait(ulanzi::WIDE, data);
            return Ok(());
        }
        self.write_all(&elgato::info(&data))
    }

    pub fn set_button_colour(&mut self, button: u8, colour: [u8; 3]) -> Result<(), TransportError> {
        if !self.model.button_lights || button >= self.model.buttons {
            return Err(refused("this button has no colour"));
        }
        if self.model.family == Family::Loupedeck {
            let number = self.number();
            return self.write(&loupedeck::button_colour(number, button, colour), false);
        }
        self.set(&elgato::sensor_colour(self.model.keys + button, colour))
    }

    pub fn set_dial_colour(&mut self, dial: u8, colour: [u8; 3]) -> Result<(), TransportError> {
        if !self.model.dial_lights || dial >= self.model.dials {
            return Err(refused("this dial has no colour"));
        }
        self.write_all(&elgato::dial_colour(dial, colour))
    }

    /// The colour of the lights around the device.
    pub fn set_glow(&mut self, colour: [u8; 3]) -> Result<(), TransportError> {
        let Family::Mirabox(kind) = self.model.family else {
            return Err(refused("no lights around it"));
        };
        if self.model.glow == 0 {
            return Err(refused("no lights around it"));
        }
        self.write_all(&mirabox::glow(kind, self.model.glow, colour))
    }

    /// Makes what was just given visible.
    pub fn show(&mut self) -> Result<(), TransportError> {
        match self.model.family {
            Family::Mirabox(kind) => match mirabox::show(kind) {
                Some(report) => self.write(&report, false),
                None => Ok(()),
            },
            Family::Ulanzi => {
                let waiting = std::mem::take(&mut self.waiting);
                if waiting.is_empty() {
                    return Ok(());
                }
                self.count += 1;
                let all = waiting.len() > usize::from(self.model.keys);
                let packets = ulanzi::keys(self.model, &waiting, all, self.count);
                for (index, packet) in packets.iter().enumerate() {
                    self.write(packet, index > 0)?;
                }
                Ok(())
            }
            Family::Loupedeck => {
                for screen in std::mem::take(&mut self.written) {
                    let number = self.number();
                    self.write(&loupedeck::show(number, screen), false)?;
                }
                Ok(())
            }
            _ => {
                let Some((strip, changed)) = &mut self.strip else {
                    return Ok(());
                };
                if !std::mem::take(changed) {
                    return Ok(());
                }
                let Some(shape) = self.model.dial_screen else {
                    return Ok(());
                };
                let turned = strip.turned(shape.turn);
                let place = [0, 0, turned.width as u16, turned.height as u16];
                let packets = elgato::strip(place, &turned.jpeg());
                self.write_all(&packets)
            }
        }
    }

    /// Leaves the deck as when nothing drives it.
    pub fn leave(&mut self) -> Result<(), TransportError> {
        match self.model.family {
            Family::Elgato | Family::ElgatoFirst | Family::ElgatoMini if self.model.has_screen() => {
                self.set(&elgato::logo(self.model))
            }
            Family::Mirabox(kind) => self.write_all(&mirabox::leave(kind)),
            Family::Loupedeck => {
                // It has no logo to come back to: dark keys, then goodbye.
                if let Some(shape) = self.model.key {
                    let dark = Picture::plain(shape.width.into(), shape.height.into(), [0; 3]);
                    for key in 0..self.model.keys {
                        self.set_key(key, &dark)?;
                    }
                    self.show()?;
                }
                self.write(loupedeck::GOODBYE, false)
            }
            _ => Ok(()),
        }
    }

    /// A Mirabox picture: its announcement, then its parts.
    fn announced(&mut self, (header, parts): (Vec<u8>, Vec<Vec<u8>>)) -> Result<(), TransportError> {
        self.write(&header, false)?;
        parts.iter().try_for_each(|part| self.write(part, true))
    }

    fn draw(&mut self, place: ([u8; 2], u16, u16), shape: Shape, data: &[u8]) -> Result<(), TransportError> {
        if !self.written.contains(&place.0) {
            self.written.push(place.0);
        }
        let number = self.number();
        let frame = loupedeck::picture(number, place, (shape.width, shape.height), data);
        self.write(&frame, false)
    }

    /// The number of the next message: from 1 to 255.
    fn number(&mut self) -> u8 {
        self.count = self.count % 255 + 1;
        self.count as u8
    }

    fn wait(&mut self, key: u8, data: Vec<u8>) {
        self.waiting.retain(|(waiting, _)| *waiting != key);
        self.waiting.push((key, data));
    }

    fn write_all(&mut self, reports: &[Vec<u8>]) -> Result<(), TransportError> {
        reports.iter().try_for_each(|report| self.write(report, false))
    }

    /// `following`: what continues the command just sent.
    fn write(&mut self, report: &[u8], following: bool) -> Result<(), TransportError> {
        let allowed = match self.model.family {
            Family::Elgato | Family::ElgatoFirst | Family::ElgatoMini => elgato::may_write(self.model, report),
            Family::Mirabox(_) => mirabox::may_write(report, following),
            Family::Ulanzi => ulanzi::may_write(report, following),
            Family::Loupedeck => loupedeck::may_write(report),
        };
        if !allowed {
            return Err(refused("a command that is not on the list"));
        }
        self.io.write(report)
    }

    fn set(&mut self, report: &[u8]) -> Result<(), TransportError> {
        if !elgato::may_set(self.model, report) {
            return Err(refused("a setting that is not on the list"));
        }
        self.io.send_feature(report)
    }
}

fn refused(why: &str) -> TransportError {
    TransportError::Io(io::Error::new(io::ErrorKind::PermissionDenied, why))
}

fn check(shape: Shape, picture: &Picture) -> Result<(), TransportError> {
    if (picture.width, picture.height) == (usize::from(shape.width), usize::from(shape.height)) {
        Ok(())
    } else {
        Err(refused("a picture of another size"))
    }
}

fn coded(shape: Shape, picture: &Picture) -> Result<Vec<u8>, TransportError> {
    check(shape, picture)?;
    let picture = picture.turned(shape.turn);
    Ok(match shape.coding {
        Coding::Jpeg => picture.jpeg(),
        Coding::Bmp => picture.bmp(),
        Coding::Png => picture.png(),
        Coding::Rgb565 => picture.rgb565(),
    })
}
