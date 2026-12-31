//! What the lights show: the device's effects, or a colour for each light. A device turned off
//! goes back to what it keeps.

use super::models::{Matrix, OneByOne};
use super::{KEPT, Razer, WORKING};
use crate::color::Rgb;
use crate::drawn_lights::{is_a_keyboard, still_on_keys};
use crate::logitech_hidpp20::{Direction, Error, Light, LightKind, Lights};
use crate::transport::Transport;

const SET_EFFECT: u8 = 0x02;
const GET_EFFECT: u8 = 0x82;
const SET_ROW: u8 = 0x03;
const SET_BRIGHTNESS: u8 = 0x04;
const GET_BRIGHTNESS: u8 = 0x84;
/// How many lights one request takes.
const LIGHTS_A_REQUEST: usize = 25;
/// The size every row is sent with, whatever it holds.
const ROW_SIZE: u8 = 0x47;
/// The effect that shows the colours of the rows.
const ROWS: u8 = 8;
const BLACK: Rgb = Rgb::new(0, 0, 0);
/// The wave's and the key presses' pace: these devices have a few, without a duration.
const WAVE_PACE: u8 = 0x28;
const PACE: u8 = 2;

impl Matrix {
    /// Each `(number, row, column)`: a wide light has several columns.
    fn places(&self, layout: Option<super::keys::Layout>) -> Vec<(u8, u8, u8)> {
        let keys = layout.into_iter().flat_map(super::keys::Layout::lit);
        let mut places: Vec<_> = keys
            .map(|(key, row, column)| (key, row, column + self.shift))
            .filter(|&(_, row, column)| row < self.rows && column < self.columns)
            .collect();
        for &(number, row, first, count) in self.others {
            places.extend((first..first + count).map(|column| (number, row, column)));
        }
        places
    }
}

impl<T: Transport> Razer<T> {
    /// `None`: it has none.
    pub fn lights(&self) -> Option<Lights> {
        let leds = self.model.leds;
        let mut keys: Vec<u8> = self.places().iter().map(|&(key, _, _)| key).collect();
        keys.sort_unstable();
        keys.dedup();
        // By radio, a picture takes a third of a second and the battery's life.
        let draws = !self.model.is_receiver && is_a_keyboard(&keys);
        let lights = (!leds.zones.is_empty()).then(|| Lights::of_kinds(leds.effects, keys))?;
        Some(if draws { lights.painted() } else { lights })
    }

    fn places(&self) -> Vec<(u8, u8, u8)> {
        match self.model.leds.one_by_one {
            OneByOne::No => Vec::new(),
            OneByOne::Row(lights) => (0..).zip(lights).map(|(column, &light)| (light, 0, column)).collect(),
            OneByOne::Keyboard(matrix) => matrix.places(self.model.layout),
        }
    }

    /// Shows `light` until the device is turned off.
    pub fn show_light(&mut self, light: &Light) -> Result<(), Error> {
        if !self.lights().is_some_and(|lights| lights.accepts(light)) {
            return Err(Error::Refused("the device cannot show this light".to_owned()));
        }
        if light.kind() == LightKind::Painted {
            let keys = self.lights().map(|lights| lights.keys).unwrap_or_default();
            return self.show_light(&still_on_keys(&keys, light));
        }
        if let Light::Colours { everywhere, keys } = light
            && !keys.is_empty()
        {
            return self.show_rows(*everywhere, keys);
        }
        let mut effect = match light {
            Light::Off => vec![0, 0, 0, 0],
            Light::Colours { .. } => vec![1, 0, 0, 1],
            Light::Breathing { .. } => vec![2, 1, 0, 1],
            Light::Cycle { .. } => vec![3, 0, 0, 0],
            Light::Wave { direction, .. } => {
                let direction = if *direction == Direction::Left { 2 } else { 1 };
                vec![4, direction, WAVE_PACE, 0]
            }
            Light::Reactive { .. } => vec![5, 0, PACE, 1],
            Light::Starlight { .. } => vec![7, 0, PACE, 1],
            Light::Ripple { .. } | Light::Painted { .. } => {
                return Err(Error::Refused("no Razer device has this effect".to_owned()));
            }
        };
        if let Light::Colours { everywhere: colour, .. }
        | Light::Breathing { colour, .. }
        | Light::Reactive { colour }
        | Light::Starlight { colour } = light
        {
            effect.extend(colour.to_bytes());
        }
        for &zone in self.model.leds.zones {
            self.tell_exactly(0x0F, SET_EFFECT, &[&[WORKING, zone], effect.as_slice()].concat())?;
        }
        Ok(())
    }

    /// Shows a picture that Rigsapp drew ([`crate::drawn_lights::on_keys`]).
    pub fn draw(&mut self, picture: &[(u8, Rgb)]) -> Result<(), Error> {
        self.show_rows(BLACK, picture)
    }

    fn show_rows(&mut self, everywhere: Rgb, some: &[(u8, Rgb)]) -> Result<(), Error> {
        let places = self.places();
        let rows = places.iter().map(|&(_, row, _)| row).max().map_or(0, |last| last + 1);
        for row in 0..rows {
            let last = places.iter().filter(|place| place.1 == row).map(|place| place.2).max();
            let mut colours = vec![BLACK; last.map_or(0, |last| usize::from(last) + 1)];
            for &(light, _, column) in places.iter().filter(|place| place.1 == row) {
                let own = some.iter().find(|(known, _)| *known == light);
                colours[usize::from(column)] = own.map_or(everywhere, |&(_, colour)| colour);
            }
            for (part, colours) in (0u8..).zip(colours.chunks(LIGHTS_A_REQUEST)) {
                let first = part * LIGHTS_A_REQUEST as u8;
                let mut args = vec![WORKING, 0, row, first, first + colours.len() as u8 - 1];
                args.extend(colours.iter().flat_map(|colour| colour.to_bytes()));
                let size = ROW_SIZE.max(args.len() as u8);
                self.tell(0x0F, SET_ROW, size, &args)?;
            }
        }
        self.tell(0x0F, SET_EFFECT, 0x0C, &[WORKING, 0, ROWS])
    }

    /// Shows what the device keeps for when no program is there.
    pub fn show_own_light(&mut self) -> Result<(), Error> {
        let zones = self.model.leds.zones;
        for &zone in zones {
            let kept = self.ask(0x0F, GET_EFFECT, 0x0C, &[KEPT, zone])?;
            // The request's place and zone come first.
            match kept {
                Some(kept) => {
                    let args = [&[WORKING, zone], &kept[2..0x0C]].concat();
                    self.tell(0x0F, SET_EFFECT, 0x0C, &args)?;
                }
                None if self.model.leds.effects.contains(&LightKind::Cycle) => {
                    self.tell(0x0F, SET_EFFECT, 6, &[WORKING, zone, 3])?;
                }
                None => {}
            }
        }
        Ok(())
    }

    /// In percent; `None`: it cannot be told.
    pub(super) fn brightness(&mut self) -> Result<Option<i32>, Error> {
        let Some(&zone) = self.model.leds.zones.first() else {
            return Ok(None);
        };
        let answer = self.ask(0x0F, GET_BRIGHTNESS, 3, &[WORKING, zone])?;
        Ok(answer.map(|answer| (i32::from(answer[2]) * 100 + 127) / 255))
    }

    pub(super) fn set_brightness(&mut self, percent: u8) -> Result<(), Error> {
        let level = u8::try_from((u16::from(percent) * 255 + 50) / 100).unwrap_or(u8::MAX);
        for &zone in self.model.leds.zones {
            self.tell(0x0F, SET_BRIGHTNESS, 3, &[WORKING, zone, level])?;
        }
        Ok(())
    }
}
