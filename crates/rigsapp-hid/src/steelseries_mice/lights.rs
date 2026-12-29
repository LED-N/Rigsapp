//! What the lights show, until the mouse is turned off.

use super::Mouse;
use super::REACTIVE;
use super::models::Leds;
use crate::color::Rgb;
use crate::logitech_hidpp20::{Error, Light, Lights};
use crate::transport::Transport;

const BLACK: Rgb = Rgb::new(0, 0, 0);

/// How the colours are sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    /// All in one command: a bit for each light, then their colours.
    Together { command: u8, mask_bytes: usize },
    /// A command each: the light's number, then its colour.
    OneByOne {
        command: &'static [u8],
        first: u8,
        suffix: &'static [u8],
    },
    /// The colour of the only light.
    Whole(&'static [u8]),
    /// A list of colours for each light and the time to go through them, in a feature report.
    Gradient { command: &'static [u8], header: Header },
}

/// What comes before the colours of a gradient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Header {
    Short,
    /// With the number of the light twice.
    Long,
    /// The colours are steps of so much more or less of each, and the first one comes at the end.
    Stages,
}

/// How a light that has one breathes, or stops: the number of the light, then this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Breath {
    pub command: &'static [u8],
    pub first: u8,
}

const STEADY: u8 = 1;
/// The middle one of its three speeds.
const BREATHES: u8 = 3;
/// A gradient of a single colour does not move: this is what other programs send.
const STILL_MS: u16 = 1000;
const HUES: [Rgb; 7] = [
    Rgb::new(0xFF, 0, 0),
    Rgb::new(0xFF, 0xFF, 0),
    Rgb::new(0, 0xFF, 0),
    Rgb::new(0, 0xFF, 0xFF),
    Rgb::new(0, 0, 0xFF),
    Rgb::new(0xFF, 0, 0xFF),
    Rgb::new(0xFF, 0, 0),
];

impl Header {
    /// For the light `number`, at the same distance from one another.
    fn gradient(self, number: u8, colours: &[Rgb], period_ms: u16) -> Vec<u8> {
        let steps = colours.len() - 1;
        let still = u8::from(steps == 0);
        let [low, high] = period_ms.to_le_bytes();
        let mut packet = match self {
            Self::Short => {
                let mut header = vec![0; 26];
                (header[0], header[1], header[2]) = (number, low, high);
                (header[17], header[25]) = (still, colours.len() as u8);
                header
            }
            Self::Long => {
                let mut header = vec![0; 28];
                (header[0], header[5], header[6], header[7]) = (number, number, low, high);
                (header[22], header[27]) = (still, colours.len() as u8);
                header
            }
            Self::Stages => return stages(number, colours, period_ms),
        };
        packet.extend(colours[0].to_bytes());
        let mut before = 0;
        for (step, colour) in colours.iter().enumerate() {
            let place = (step * 0xFF).checked_div(steps).unwrap_or(0) as u8;
            packet.extend(colour.to_bytes());
            packet.push(place - before);
            before = place;
        }
        packet
    }
}

fn stages(number: u8, colours: &[Rgb], period_ms: u16) -> Vec<u8> {
    /// Where the first colour is.
    const FIRST_COLOUR: usize = 139;
    // The mouse adds a sixteenth of this each millisecond.
    const PARTS: f32 = 16.0;
    let steps = colours.len() - 1;
    let widest = |from: Rgb, to: Rgb| {
        let parts = from.to_bytes().into_iter().zip(to.to_bytes());
        parts.map(|(from, to)| from.abs_diff(to)).max().unwrap_or(0)
    };
    // Slower, a colour would not move at all; faster, it would not fit.
    let slowest = colours
        .windows(2)
        .map(|pair| widest(pair[0], pair[1]))
        .max()
        .unwrap_or(0);
    let time = (usize::from(period_ms).checked_div(steps).unwrap_or(0) as u16)
        .min(u16::from(slowest) * 8)
        .max(40);
    let mut packet = vec![number, 0x1D, 0x01, 0x02, 0x31, 0x51, 0xFF, 0xC8, 0x00];
    for (index, pair) in colours.windows(2).enumerate() {
        packet.extend([index as u8, 0]);
        for (from, to) in pair[0].to_bytes().into_iter().zip(pair[1].to_bytes()) {
            let each = (f32::from(to) - f32::from(from)) * PARTS / f32::from(time);
            packet.push(each.round() as i8 as u8);
        }
        packet.push(0);
        packet.extend(time.to_le_bytes());
    }
    packet.resize(FIRST_COLOUR, 0);
    packet.extend(
        colours[0]
            .to_bytes()
            .into_iter()
            .flat_map(|part| [part << 4, part >> 4]),
    );
    packet.extend([0xFF, 0x00]);
    packet.extend(1500u16.to_le_bytes());
    packet.extend(650u16.to_le_bytes());
    packet.extend([0, 0, 0, 0, 1, 0]);
    packet.extend((steps as u16).to_le_bytes());
    let whole = if steps == 0 { period_ms } else { time * steps as u16 };
    packet.extend(whole.to_le_bytes());
    packet
}

impl Paint {
    pub(super) fn command(self) -> Option<&'static [u8]> {
        match self {
            Self::Together { .. } => None,
            Self::OneByOne { command, .. } | Self::Whole(command) | Self::Gradient { command, .. } => Some(command),
        }
    }

    pub(super) fn together(self) -> Option<u8> {
        match self {
            Self::Together { command, .. } => Some(command),
            _ => None,
        }
    }
}

/// How the mouse shows every colour, one after the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rainbow {
    /// Until colours are sent.
    Command(&'static [u8]),
    /// One of its effects: another must be asked for to see colours again.
    Effect {
        command: &'static [u8],
        rainbow: u8,
        steady: u8,
    },
}

impl Rainbow {
    pub(super) fn command(self) -> &'static [u8] {
        match self {
            Self::Command(command) | Self::Effect { command, .. } => command,
        }
    }
}

/// A light, by the number the drawings give it (0: it is the only one), and its colour when new.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Strip {
    pub light: u8,
    pub factory: Rgb,
}

impl<T: Transport> Mouse<T> {
    /// `None`: it has none.
    pub fn lights(&self) -> Option<Lights> {
        let leds = self.model.lights.as_ref()?;
        let numbers = leds.strips.iter().map(|strip| strip.light).filter(|&light| light != 0);
        Some(match leds.paint {
            Paint::Gradient { .. } => Lights::paced(leds.kinds, numbers.collect()),
            _ => Lights::of_kinds(leds.kinds, numbers.collect()),
        })
    }

    pub fn show_light(&mut self, light: &Light) -> Result<(), Error> {
        if !self.lights().is_some_and(|lights| lights.accepts(light)) {
            return Err(Error::Refused("the mouse cannot show this light".to_owned()));
        }
        let Some(leds) = &self.model.lights else {
            return Ok(());
        };
        if let Light::Reactive { colour } = light {
            // Over what it already shows.
            return self.react(leds, Some(*colour));
        }
        self.react(leds, None)?;
        if let Paint::Gradient { command, header } = leds.paint {
            let dimmed = |colour: Rgb, brightness: u8| {
                let [red, green, blue] = colour
                    .to_bytes()
                    .map(|part| (u16::from(part) * u16::from(brightness.min(100)) / 100) as u8);
                Rgb::new(red, green, blue)
            };
            let (colours, period_ms) = match light {
                Light::Cycle { period_ms, brightness } => {
                    (HUES.map(|hue| dimmed(hue, *brightness)).to_vec(), *period_ms)
                }
                Light::Breathing {
                    colour,
                    period_ms,
                    brightness,
                } => (vec![BLACK, dimmed(*colour, *brightness), BLACK], *period_ms),
                _ => (Vec::new(), STILL_MS),
            };
            if !colours.is_empty() {
                for number in 0..leds.strips.len() as u8 {
                    self.tell_feature(&[command, &header.gradient(number, &colours, period_ms)].concat())?;
                }
                return Ok(());
            }
        }
        match light {
            Light::Breathing { colour, .. } => {
                self.paint(leds, |_| *colour)?;
                self.breathe(leds, BREATHES)
            }
            Light::Cycle { .. } => match leds.rainbow {
                Some(Rainbow::Command(command)) => self.tell(command),
                Some(Rainbow::Effect { command, rainbow, .. }) => self.tell(&[command, &[rainbow]].concat()),
                None => Ok(()),
            },
            Light::Colours { everywhere, keys } => self.paint(leds, |strip| {
                let own = keys.iter().rev().find(|(light, _)| *light == strip.light);
                own.map_or(*everywhere, |(_, colour)| *colour)
            }),
            _ => self.paint(leds, |_| BLACK),
        }
    }

    /// What a new mouse shows once it has been touched: it does not say what it showed.
    pub fn show_factory_light(&mut self) -> Result<(), Error> {
        match &self.model.lights {
            Some(leds) => {
                self.react(leds, None)?;
                self.paint(leds, |strip| strip.factory)
            }
            None => Ok(()),
        }
    }

    fn react(&mut self, leds: &Leds, colour: Option<Rgb>) -> Result<(), Error> {
        if !leds.reactive {
            return Ok(());
        }
        let mut packet = vec![REACTIVE, colour.is_some().into(), 0];
        packet.extend(colour.unwrap_or(BLACK).to_bytes());
        self.tell(&packet)
    }

    fn breathe(&mut self, leds: &Leds, how: u8) -> Result<(), Error> {
        let Some(breath) = leds.breath else {
            return Ok(());
        };
        for (number, _) in (breath.first..).zip(leds.strips) {
            self.tell(&[breath.command, &[number, how]].concat())?;
        }
        Ok(())
    }

    fn paint(&mut self, leds: &Leds, colour: impl Fn(&Strip) -> Rgb) -> Result<(), Error> {
        self.breathe(leds, STEADY)?;
        if let Some(Rainbow::Effect { command, steady, .. }) = leds.rainbow {
            self.tell(&[command, &[steady]].concat())?;
        }
        match leds.paint {
            Paint::Together { command, mask_bytes } => {
                let mask = (1u16 << leds.strips.len()) - 1;
                let mut packet = vec![command];
                packet.extend(&mask.to_le_bytes()[..mask_bytes]);
                for strip in leds.strips {
                    packet.extend(colour(strip).to_bytes());
                }
                self.tell(&packet)
            }
            Paint::OneByOne { command, first, suffix } => {
                for (number, strip) in (first..).zip(leds.strips) {
                    self.tell(&[command, &[number], &colour(strip).to_bytes(), suffix].concat())?;
                }
                Ok(())
            }
            Paint::Whole(command) => match leds.strips.first() {
                Some(strip) => self.tell(&[command, &colour(strip).to_bytes()[..]].concat()),
                None => Ok(()),
            },
            Paint::Gradient { command, header } => {
                for (number, strip) in (0..).zip(leds.strips) {
                    let gradient = header.gradient(number, &[colour(strip)], STILL_MS);
                    self.tell_feature(&[command, &gradient].concat())?;
                }
                Ok(())
            }
        }
    }
}
