//! The lights of the coolers and hubs, in working memory only: no command here stores anything.
//!
//! Corsair's show pictures that Rigsapp draws; NZXT's and Lian Li's play an effect of their own,
//! asked for once. Speeds always come first: a light is only ever sent between two of them, by
//! the same thread.
//!
//! Written from the documentation of OpenRGB, liquidctl and OpenLinkHub (GPL: facts only,
//! nothing copied). Never tried on a real device.
//!
//! Without any: the 2023 Krakens and the H1 V2 (nobody documented them), three RGB & Fan
//! Controllers (the documentations contradict each other), the first UNI FAN SL (it does not
//! listen as the others do), the Grid+ V3 (it has no light).

use std::time::Duration;

use super::discovery::LianLi;
use super::{Cooler, Error, Family, Model, commander_pro, corsair_hub, hydro, kraken, lian_li, nzxt_hub, turn};
use crate::color::Rgb;
pub use crate::drawn_lights::moves;
use crate::drawn_lights::{Lamp, SPREAD, colour_of, rainbow};
use crate::logitech_hidpp20::{Light, LightKind, Lights};
use crate::transport::Transport;

/// How often a device is sent its light.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// Once: it plays the effect alone.
    Once,
    /// A picture each `moving` when the light moves, and at least each `still` when it goes
    /// back to its own light after a silence.
    Drawn { moving: Duration, still: Option<Duration> },
}

/// What becomes of its light once Rigsapp no longer shows one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Afterwards {
    /// Its own comes back.
    ItsOwn,
    /// The last one stays until it loses its power: it cannot tell the one it had before, and
    /// nobody documented how to give it back.
    Stays,
}

impl Model {
    /// `None`: it has no light that Rigsapp knows how to set.
    pub fn pace(&self) -> Option<Pace> {
        let drawn = |moving, still: Option<u64>| Pace::Drawn {
            moving: Duration::from_millis(moving),
            still: still.map(Duration::from_secs),
        };
        Some(match (self.family, self.product_id) {
            (Family::Hydro, _) => drawn(100, None),
            // It takes back its own light after 20 s of silence.
            (Family::CommanderPro, _) => drawn(250, Some(5)),
            // Kept alive by the speeds, that they are told every 2 s.
            (Family::CommanderCore | Family::CommanderXt | Family::Link, _) => drawn(100, None),
            (Family::Kraken2023, 0x300E | 0x300C)
            | (Family::NzxtOld, 0x1711)
            | (Family::Nzxt, 0x2011 | 0x2019 | 0x201F)
            | (Family::NzxtH1, _)
            | (Family::LianLi(LianLi::Sl), 0x7750) => return None,
            _ => Pace::Once,
        })
    }

    /// Not even lights that Rigsapp cannot set.
    pub fn has_no_light(&self) -> bool {
        (self.family, self.product_id) == (Family::NzxtOld, 0x1711)
    }

    /// What its lights can show.
    pub fn lights(&self) -> Option<Lights> {
        const KINDS: &[LightKind] = &[
            LightKind::Colours,
            LightKind::Breathing,
            LightKind::Cycle,
            LightKind::Wave,
        ];
        let lights = Lights::drawn(KINDS, vec![1]);
        Some(match self.pace()? {
            Pace::Drawn { .. } => lights.painted(),
            Pace::Once => lights,
        })
    }

    pub fn afterwards(&self) -> Afterwards {
        match self.family {
            Family::CommanderPro => Afterwards::ItsOwn,
            _ => Afterwards::Stays,
        }
    }

    /// Whether it only takes a light from the program that drives its fans, and then no longer
    /// drives them itself.
    pub fn lit_when_driven(&self) -> bool {
        self.loses_lights()
    }
}

impl<T: Transport> Cooler<T> {
    /// Whether [`Cooler::light`] can be called now ([`Model::lit_when_driven`]).
    pub fn can_be_lit(&self) -> bool {
        self.driven || !self.model.lit_when_driven()
    }

    /// Shows `light` as it is `ms` milliseconds after the clock of the lights started.
    pub fn light(&mut self, light: &Light, ms: u64) -> Result<(), Error> {
        if !self.can_be_lit() {
            return Ok(());
        }
        let _turn = turn()?;
        self.start()?;
        match self.model.family {
            Family::Hydro => hydro::light(self, light, ms),
            Family::CommanderPro => commander_pro::light(self, light, ms),
            Family::CommanderCore | Family::CommanderXt | Family::Link => corsair_hub::light(self, light, ms),
            Family::KrakenX2 | Family::KrakenX3 | Family::KrakenZ | Family::Kraken2023 => kraken::light(self, light),
            Family::NzxtOld | Family::Nzxt | Family::NzxtHub | Family::NzxtH1 => nzxt_hub::light(self, light),
            Family::LianLi(_) => lian_li::light(self, light),
        }
    }

    /// Rigsapp no longer shows `last`: its own light comes back, or that one stays, still and
    /// lit ([`Model::afterwards`]).
    pub fn end_light(&mut self, last: &Light, ms: u64) -> Result<(), Error> {
        match (self.model.afterwards(), self.model.pace()) {
            (Afterwards::ItsOwn, _) => {
                let _turn = turn()?;
                commander_pro::own_light(self)
            }
            (Afterwards::Stays, Some(Pace::Drawn { .. })) if moves(last) => {
                // A breath stops where it is brightest, never in the dark.
                let ms = match last {
                    Light::Breathing { period_ms, .. } => u64::from(*period_ms) / 2,
                    _ => ms,
                };
                self.light(last, ms)
            }
            _ => Ok(()),
        }
    }
}

/// What makes a light-emitting diode look like `colour` does on a screen: its light grows as fast
/// as the number it is told, a screen's much more slowly, so that a colour comes out pale: a red
/// with a little of the others looked pink on real fans. As bright as before; white, and plain
/// red, green, blue or yellow, stay as they are.
pub(crate) fn as_on_a_screen(colour: Rgb) -> Rgb {
    const SCREEN: f32 = 2.2;
    let parts = colour.to_bytes();
    let most = f32::from(parts.into_iter().max().unwrap_or(0).max(1));
    let [r, g, b] = parts.map(|part| ((f32::from(part) / most).powf(SCREEN) * most).round() as u8);
    Rgb::new(r, g, b)
}

/// The one colour of a device that shows no other at the same moment.
pub fn single(light: &Light, ms: u64) -> Rgb {
    picture(&[1], light, ms).first().copied().unwrap_or(Rgb::new(0, 0, 0))
}

/// The colours of `counts` lights, each group a ring that the rainbow goes round.
pub(crate) fn picture(counts: &[usize], light: &Light, ms: u64) -> Vec<Rgb> {
    let ring = |&count: &usize| {
        (0..count).map(move |place| {
            let lamp = Lamp {
                number: 1,
                at: 0,
                x: place as f32 / count as f32 * SPREAD,
                y: 0.0,
            };
            as_on_a_screen(colour_of(&lamp, light, ms))
        })
    };
    counts.iter().flat_map(ring).collect()
}

/// A light as an effect of the device's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Effect {
    Still(Rgb),
    Breathing(Rgb),
    Cycle,
    Wave,
}

/// An effect, how fast (0 to 4) and how bright (percent) it is. Its colour is already as bright
/// as it must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Played {
    pub effect: Effect,
    pub speed: u8,
    pub brightness: u8,
}

impl Played {
    pub fn of(light: &Light) -> Self {
        let dimmed = |colour, brightness| {
            let peak = Light::Breathing {
                colour,
                period_ms: 2,
                brightness,
            };
            picture(&[1], &peak, 1)[0]
        };
        let (effect, period_ms, brightness) = match light {
            Light::Breathing {
                colour,
                period_ms,
                brightness,
            } => (Effect::Breathing(dimmed(*colour, *brightness)), *period_ms, *brightness),
            Light::Cycle { period_ms, brightness } => (Effect::Cycle, *period_ms, *brightness),
            Light::Wave {
                period_ms, brightness, ..
            } => (Effect::Wave, *period_ms, *brightness),
            other => (Effect::Still(picture(&[1], other, 0)[0]), 0, 100),
        };
        // Nobody measured how long theirs last: from the slowest to the fastest.
        let speed = match period_ms {
            ..2500 => 4,
            2500..5000 => 3,
            5000..9000 => 2,
            9000..14_000 => 1,
            _ => 0,
        };
        Self {
            effect,
            speed,
            brightness,
        }
    }

    /// The colours that follow one another: none for a wave, which has its own.
    pub fn colours(&self) -> Vec<Rgb> {
        match self.effect {
            Effect::Still(colour) | Effect::Breathing(colour) => vec![colour],
            Effect::Cycle => (0..6)
                .map(|sixth| {
                    let [r, g, b] = rainbow(sixth as f32 / 6.0)
                        .to_bytes()
                        .map(|part| (u16::from(part) * u16::from(self.brightness) / 100) as u8);
                    Rgb::new(r, g, b)
                })
                .collect(),
            Effect::Wave => Vec::new(),
        }
    }
}

/// Green first, as NZXT takes them.
pub(super) fn grb(colour: Rgb) -> [u8; 3] {
    let [r, g, b] = colour.to_bytes();
    [g, r, b]
}

#[cfg(test)]
mod tests {
    use super::super::MODELS;
    use super::*;

    #[test]
    fn a_colour_looks_as_on_a_screen() {
        let shown = |r, g, b| as_on_a_screen(Rgb::new(r, g, b)).to_bytes();
        for [r, g, b] in [[0, 0, 0], [0, 90, 0], [255, 255, 0], [70, 70, 70], [255; 3]] {
            assert_eq!(shown(r, g, b), [r, g, b]);
        }
        // Those of the interface: a red that looked pink, a blue that looked like the sky.
        assert_eq!(shown(255, 30, 30), [255, 2, 2]);
        assert_eq!(shown(30, 91, 255), [2, 26, 255]);
        assert_eq!(shown(115, 83, 240), [48, 23, 240]);
    }

    #[test]
    fn the_models_without_a_documented_light_have_none() {
        let without: Vec<_> = MODELS
            .iter()
            .filter(|model| model.pace().is_none())
            .map(|model| model.product_id)
            .collect();
        assert_eq!(
            without,
            [0x300E, 0x300C, 0x1711, 0x2011, 0x2019, 0x201F, 0x2015, 0x7750]
        );
    }

    #[test]
    fn an_effect_is_as_bright_and_as_fast_as_asked() {
        let breath = Played::of(&Light::Breathing {
            colour: Rgb::new(200, 100, 0),
            period_ms: 6000,
            brightness: 50,
        });
        assert_eq!(breath.effect, Effect::Breathing(Rgb::new(100, 22, 0)));
        assert_eq!(breath.speed, 2);
        let cycle = Played::of(&Light::Cycle {
            period_ms: 20_000,
            brightness: 100,
        });
        assert_eq!((cycle.speed, cycle.colours().len()), (0, 6));
        assert_eq!(cycle.colours()[2], Rgb::new(0, 255, 0));
    }
}
