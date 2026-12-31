//! The lighting effects a STREAK plays by itself: what its four profiles can hold.
//!
//! ```text
//! 03 [R G B] × 106                       a colour per LED
//! 06 style R G B speed                   pulse
//! 07 style R G B speed direction         wave
//! 09 style R G B speed when              a key pressed lights up
//! 0A style R G B speed when              ripple around a key pressed
//! 0B style R G B speed direction         rain
//! 0C count [R G B place] × 10            gradient, still
//! 0D style count [R G B place] × 10 speed  fade from colour to colour
//!
//! style      0 the colour given, 1 rainbow, 2 random colours, 3 the colours listed (fade)
//! speed      0 to 100
//! direction  1 to the right, 2 to the left, 3 down, 4 up
//! when       0 the key is released, 1 pressed
//! place      0 to 100, left to right (gradient) or in time (fade)
//! ```
//!
//! That is firmware 1. Firmware 2 has 16 bytes more after the first one: the LEDs concerned, a
//! bit each, all of them for these effects. Its still colours are layers, each over those
//! before: `03`, the LEDs, R G B; the first one has them all ([`Format`]).

use super::{LED_COUNT, lit};
use crate::color::Rgb;
use crate::key_colours::KeyColours;

pub const MAX_SPEED: u8 = 100;
/// The most colours of a gradient or a fade.
pub const MAX_STOPS: usize = 10;

pub(super) const STILL: u8 = 0x03;
const PULSE: u8 = 0x06;
const WAVE: u8 = 0x07;
const REACTIVE: u8 = 0x09;
const RIPPLE: u8 = 0x0A;
const RAIN: u8 = 0x0B;
const GRADIENT: u8 = 0x0C;
const FADE: u8 = 0x0D;

const MASK_LEN: usize = 16;
const EVERY_LED: [u8; MASK_LEN] = [0xFF; MASK_LEN];
const LAYER_LEN: usize = 1 + MASK_LEN + 3;
/// The most colours of a picture for firmware 2. How many layers it has room for is not
/// documented (Fnatic OP sends one for each colour the user makes): no more packets than a
/// picture for firmware 1, six of them.
const MAX_GROUPS: usize = 16;

/// How a firmware writes a lighting down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    V1,
    V2,
}

impl Format {
    pub fn of(major: u8) -> Option<Self> {
        match major {
            1 => Some(Self::V1),
            2 => Some(Self::V2),
            _ => None,
        }
    }
}

/// The style of a fade with colours of its own.
const LISTED: u8 = 3;
const STOPS_LEN: usize = 1 + 4 * MAX_STOPS;

/// Where an effect's colours come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    One(Rgb),
    Rainbow,
    /// Not for what answers a key press.
    Random,
}

/// The colours a fade goes through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FadeStyle {
    Rainbow,
    Random,
    Listed(Vec<Stop>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Right = 1,
    Left = 2,
    Down = 3,
    Up = 4,
}

impl Direction {
    fn of(number: u8) -> Option<Self> {
        [Self::Right, Self::Left, Self::Down, Self::Up]
            .into_iter()
            .find(|&direction| direction as u8 == number)
    }
}

/// A colour of a gradient, at its place (0 to 100).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stop {
    pub colour: Rgb,
    pub at: u8,
}

/// An effect as a profile keeps it. Values the keyboard is not known to take (a rain in
/// rainbow, a speed of 200) are refused when it is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Boxed: the colours are 432 bytes.
    Still(Box<KeyColours>),
    Pulse {
        style: Style,
        speed: u8,
    },
    Wave {
        style: Style,
        speed: u8,
        direction: Direction,
    },
    /// The key pressed lights up.
    Reactive {
        style: Style,
        speed: u8,
        on_release: bool,
    },
    Ripple {
        style: Style,
        speed: u8,
        on_release: bool,
    },
    Rain {
        style: Style,
        speed: u8,
        direction: Direction,
    },
    Gradient(Vec<Stop>),
    Fade {
        style: FadeStyle,
        speed: u8,
    },
}

impl Effect {
    /// Only what [`is_valid`](Self::is_valid) says should be sent.
    pub fn to_bytes(&self, format: Format) -> Vec<u8> {
        let styled = |effect: u8, style: Style, rest: &[u8]| {
            let (number, colour) = match style {
                Style::One(colour) => (0, colour),
                Style::Rainbow => (1, Rgb::BLACK),
                Style::Random => (2, Rgb::BLACK),
            };
            let mut bytes = vec![effect, number];
            bytes.extend(colour.to_bytes());
            bytes.extend(rest);
            bytes
        };
        let mut bytes = match self {
            Self::Still(colours) => return still_bytes(&lit(colours), format),
            Self::Pulse { style, speed } => styled(PULSE, *style, &[*speed]),
            Self::Wave {
                style,
                speed,
                direction,
            } => styled(WAVE, *style, &[*speed, *direction as u8]),
            Self::Reactive {
                style,
                speed,
                on_release,
            } => styled(REACTIVE, *style, &[*speed, u8::from(!on_release)]),
            Self::Ripple {
                style,
                speed,
                on_release,
            } => styled(RIPPLE, *style, &[*speed, u8::from(!on_release)]),
            Self::Rain {
                style,
                speed,
                direction,
            } => styled(RAIN, *style, &[*speed, *direction as u8]),
            Self::Gradient(stops) => {
                let mut bytes = vec![GRADIENT];
                bytes.extend(listed(stops));
                bytes
            }
            Self::Fade { style, speed } => {
                // Its place in the packet stays, whether it counts or not.
                let unused = [Stop {
                    colour: Rgb::BLACK,
                    at: 0,
                }];
                let (number, stops) = match style {
                    FadeStyle::Rainbow => (1, unused.as_slice()),
                    FadeStyle::Random => (2, unused.as_slice()),
                    FadeStyle::Listed(stops) => (LISTED, stops.as_slice()),
                };
                let mut bytes = vec![FADE, number];
                bytes.extend(listed(stops));
                bytes.push(*speed);
                bytes
            }
        };
        if format == Format::V2 {
            bytes.splice(1..1, EVERY_LED);
        }
        bytes
    }

    /// `None`: an effect, or values, Rigsapp does not know.
    pub fn parse(bytes: &[u8], format: Format) -> Option<Self> {
        let (&effect, data) = bytes.split_first()?;
        if effect == STILL {
            return parse_still(data, format);
        }
        let data = match format {
            Format::V1 => data,
            // On some of the keys only: Fnatic OP does not do that.
            Format::V2 => data.strip_prefix(EVERY_LED.as_slice())?,
        };
        let parsed = match (effect, data) {
            (GRADIENT, stops) => Self::Gradient(parse_stops(stops.get(..STOPS_LEN)?)?),
            (FADE, [number, rest @ ..]) => Self::Fade {
                style: match number {
                    1 => FadeStyle::Rainbow,
                    2 => FadeStyle::Random,
                    &LISTED => FadeStyle::Listed(parse_stops(rest.get(..STOPS_LEN)?)?),
                    _ => return None,
                },
                speed: *rest.get(STOPS_LEN)?,
            },
            (_, &[number, red, green, blue, speed, ref rest @ ..]) => {
                let style = match number {
                    0 => Style::One(Rgb::new(red, green, blue)),
                    1 => Style::Rainbow,
                    2 => Style::Random,
                    _ => return None,
                };
                let last = rest.first().copied();
                let on_release = || Some(last? == 0);
                match effect {
                    PULSE => Self::Pulse { style, speed },
                    WAVE => Self::Wave {
                        style,
                        speed,
                        direction: Direction::of(last?)?,
                    },
                    RAIN => Self::Rain {
                        style,
                        speed,
                        direction: Direction::of(last?)?,
                    },
                    REACTIVE => Self::Reactive {
                        style,
                        speed,
                        on_release: on_release()?,
                    },
                    RIPPLE => Self::Ripple {
                        style,
                        speed,
                        on_release: on_release()?,
                    },
                    _ => return None,
                }
            }
            _ => return None,
        };
        parsed.is_valid().then_some(parsed)
    }

    /// The keyboard is described as taking these values.
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Still(_) => true,
            Self::Pulse { speed, .. } | Self::Wave { speed, .. } => *speed <= MAX_SPEED,
            Self::Reactive { style, speed, .. } | Self::Ripple { style, speed, .. } => {
                *style != Style::Random && *speed <= MAX_SPEED
            }
            Self::Rain { style, speed, .. } => *style != Style::Rainbow && *speed <= MAX_SPEED,
            Self::Gradient(stops) => are_stops(stops),
            Self::Fade { style, speed } => {
                *speed <= MAX_SPEED
                    && match style {
                        FadeStyle::Listed(stops) => are_stops(stops),
                        FadeStyle::Rainbow | FadeStyle::Random => true,
                    }
            }
        }
    }
}

/// The stops, completed with zeros.
fn listed(stops: &[Stop]) -> Vec<u8> {
    let stops = &stops[..stops.len().min(MAX_STOPS)];
    let mut bytes = vec![stops.len() as u8];
    for stop in stops {
        bytes.extend(stop.colour.to_bytes());
        bytes.push(stop.at);
    }
    bytes.resize(STOPS_LEN, 0);
    bytes
}

fn parse_stops(bytes: &[u8]) -> Option<Vec<Stop>> {
    let (&count, stops) = bytes.split_first()?;
    let stops = stops.get(..4 * usize::from(count))?.chunks_exact(4);
    Some(
        stops
            .map(|stop| Stop {
                colour: Rgb::new(stop[0], stop[1], stop[2]),
                at: stop[3],
            })
            .collect(),
    )
}

/// One to ten colours, their places in order.
fn are_stops(stops: &[Stop]) -> bool {
    (1..=MAX_STOPS).contains(&stops.len())
        && stops.is_sorted_by_key(|stop| stop.at)
        && stops.iter().all(|stop| stop.at <= 100)
}

fn still_bytes(colours: &[Rgb], format: Format) -> Vec<u8> {
    let mut bytes = vec![STILL];
    if format == Format::V1 {
        bytes.extend(colours.iter().flat_map(|colour| colour.to_bytes()));
        return bytes;
    }
    let mut groups = groups(colours);
    // The largest is the background.
    groups.sort_by_key(|(_, leds)| std::cmp::Reverse(leds.len()));
    bytes.extend(EVERY_LED);
    for (index, (colour, leds)) in groups.iter().enumerate() {
        if index > 0 {
            let mut mask = [0u8; MASK_LEN];
            for led in leds {
                mask[led / 8] |= 1 << (led % 8);
            }
            bytes.push(STILL);
            bytes.extend(mask);
        }
        bytes.extend(colour.to_bytes());
    }
    bytes
}

/// Effects at once, each on some of the LEDs, over dark ones: what the format allows, and Fnatic OP
/// never sends. Whether the keyboard plays them is unknown: only the trials of `rigsapp-cli` ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layers(pub Vec<(Vec<u8>, Effect)>);

impl Layers {
    /// Firmware 2 only.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = vec![STILL];
        bytes.extend(EVERY_LED);
        bytes.extend(Rgb::BLACK.to_bytes());
        for (leds, effect) in self.0.iter().take(MAX_GROUPS - 1) {
            let mut layer = effect.to_bytes(Format::V2);
            let mut mask = [0u8; MASK_LEN];
            for led in leds.iter().filter(|led| **led < LED_COUNT) {
                mask[usize::from(led / 8)] |= 1 << (led % 8);
            }
            layer.splice(1..=MASK_LEN, mask);
            bytes.extend(layer);
        }
        bytes
    }

    /// What [`Self::to_bytes`] writes, and nothing else.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let mut rest = bytes.strip_prefix(&Self(Vec::new()).to_bytes()[..])?;
        let mut layers = Vec::new();
        while let Some(&effect) = rest.first() {
            let length = 1
                + MASK_LEN
                + match effect {
                    PULSE => 5,
                    WAVE | RAIN => 6,
                    FADE => 2 + STOPS_LEN,
                    _ => return None,
                };
            let (layer, others) = rest.split_at_checked(length)?;
            let mask = &layer[1..=MASK_LEN];
            let leds = (0..LED_COUNT).filter(|led| mask[usize::from(led / 8)] & (1 << (led % 8)) != 0);
            let mut whole = layer.to_vec();
            whole.splice(1..=MASK_LEN, EVERY_LED);
            layers.push((leds.collect(), Effect::parse(&whole, Format::V2)?));
            rest = others;
        }
        (!layers.is_empty() && layers.len() < MAX_GROUPS).then_some(Self(layers))
    }
}

fn parse_still(data: &[u8], format: Format) -> Option<Effect> {
    let mut colours = KeyColours::default();
    let rgb = |bytes: &[u8]| Rgb::new(bytes[0], bytes[1], bytes[2]);
    match format {
        Format::V1 => {
            let data = data.get(..3 * usize::from(LED_COUNT))?;
            for (led, colour) in (0..LED_COUNT).zip(data.chunks_exact(3)) {
                colours.set(led, rgb(colour));
            }
        }
        Format::V2 => {
            // The background is a layer like the others, on every LED.
            let first = [&[STILL], data].concat();
            for layer in first.chunks(LAYER_LEN) {
                let [STILL, mask_and_colour @ ..] = layer else {
                    return None;
                };
                let (mask, colour) = mask_and_colour.split_at_checked(MASK_LEN)?;
                if colour.len() != 3 {
                    return None;
                }
                for led in (0..LED_COUNT).filter(|led| mask[usize::from(led / 8)] & (1 << (led % 8)) != 0) {
                    colours.set(led, rgb(colour));
                }
            }
        }
    }
    Some(Effect::Still(Box::new(colours)))
}

/// The LEDs of each colour. More than [`MAX_GROUPS`] colours are brought down to that many:
/// the widest group is cut in two at its middle until there are enough (a median cut), each
/// then taking its average colour.
fn groups(colours: &[Rgb]) -> Vec<(Rgb, Vec<usize>)> {
    let mut alike: std::collections::BTreeMap<[u8; 3], Vec<usize>> = Default::default();
    for (led, colour) in colours.iter().enumerate() {
        alike.entry(colour.to_bytes()).or_default().push(led);
    }
    let exact = |([red, green, blue], leds): ([u8; 3], Vec<usize>)| (Rgb::new(red, green, blue), leds);
    if alike.len() <= MAX_GROUPS {
        return alike.into_iter().map(exact).collect();
    }
    // How far apart a group's colours are, and on which channel.
    let spread = |leds: &[usize]| {
        (0..3)
            .map(|channel| {
                let values = leds.iter().map(|&led| colours[led].to_bytes()[channel]);
                let (low, high) = values.fold((u8::MAX, 0), |(low, high), value| (low.min(value), high.max(value)));
                (high - low, channel)
            })
            .max()
            .unwrap_or_default()
    };
    let mut boxes: Vec<Vec<usize>> = vec![(0..colours.len()).collect()];
    while boxes.len() < MAX_GROUPS {
        let widest = (0..boxes.len()).max_by_key(|&at| spread(&boxes[at])).unwrap_or(0);
        let channel = spread(&boxes[widest]).1;
        let leds = &mut boxes[widest];
        leds.sort_by_key(|&led| colours[led].to_bytes()[channel]);
        let half = leds.split_off(leds.len() / 2);
        boxes.push(half);
    }
    let average = |leds: Vec<usize>| {
        let mean = |channel: usize| {
            let sum: usize = leds
                .iter()
                .map(|&led| usize::from(colours[led].to_bytes()[channel]))
                .sum();
            (sum / leds.len().max(1)) as u8
        };
        (Rgb::new(mean(0), mean(1), mean(2)), leds)
    };
    boxes.into_iter().filter(|leds| !leds.is_empty()).map(average).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORANGE: Rgb = Rgb::new(0xFF, 0x40, 0);

    fn stop(at: u8) -> Stop {
        Stop { colour: ORANGE, at }
    }

    #[test]
    fn layers_are_written_and_nothing_else_passes_for_them() {
        let fade = |colour| Effect::Fade {
            style: FadeStyle::Listed(vec![stop(0), Stop { colour, at: 50 }]),
            speed: 50,
        };
        let pulse = Effect::Pulse {
            style: Style::One(ORANGE),
            speed: 60,
        };
        let layers = Layers(vec![(vec![0, 9, 105], fade(Rgb::BLACK)), (vec![1, 2], pulse)]);
        let bytes = layers.to_bytes();
        assert_eq!(bytes.len(), 20 + 60 + 22);
        assert_eq!(Layers::parse(&bytes), Some(layers));
        assert_eq!(Layers::parse(&bytes[..bytes.len() - 1]), None);
        assert_eq!(Layers::parse(&bytes[..20]), None);
        let mut other = bytes.clone();
        other[20] = 0x42;
        assert_eq!(Layers::parse(&other), None);
    }

    fn read_back(effect: &Effect) {
        for format in [Format::V1, Format::V2] {
            let bytes = effect.to_bytes(format);
            assert_eq!(Effect::parse(&bytes, format).as_ref(), Some(effect), "{bytes:02X?}");
        }
    }

    #[test]
    fn effects_as_documented() {
        let one = Style::One(ORANGE);
        let effects: [(Effect, &[u8]); 5] = [
            (Effect::Pulse { style: one, speed: 50 }, &[0x06, 0, 0xFF, 0x40, 0, 50]),
            (
                Effect::Ripple {
                    style: Style::Rainbow,
                    speed: 100,
                    on_release: true,
                },
                &[0x0A, 1, 0, 0, 0, 100, 0],
            ),
            (
                Effect::Reactive {
                    style: one,
                    speed: 0,
                    on_release: false,
                },
                &[0x09, 0, 0xFF, 0x40, 0, 0, 1],
            ),
            (
                Effect::Rain {
                    style: Style::Random,
                    speed: 20,
                    direction: Direction::Down,
                },
                &[0x0B, 2, 0, 0, 0, 20, 3],
            ),
            (
                Effect::Wave {
                    style: Style::Rainbow,
                    speed: 20,
                    direction: Direction::Left,
                },
                &[0x07, 1, 0, 0, 0, 20, 2],
            ),
        ];
        for (effect, bytes) in effects {
            assert_eq!(effect.to_bytes(Format::V1), bytes);
            let second = effect.to_bytes(Format::V2);
            assert_eq!(
                (second[0], &second[1..17], &second[17..]),
                (bytes[0], &[0xFF; 16][..], &bytes[1..])
            );
            read_back(&effect);
        }
        let gradient = Effect::Gradient(vec![stop(0), stop(100)]);
        let bytes = gradient.to_bytes(Format::V1);
        assert_eq!(bytes.len(), 42);
        assert_eq!(bytes[..11], [0x0C, 2, 0xFF, 0x40, 0, 0, 0xFF, 0x40, 0, 100, 0]);
        read_back(&gradient);
        for style in [FadeStyle::Listed(vec![stop(0)]), FadeStyle::Rainbow, FadeStyle::Random] {
            let fade = Effect::Fade { style, speed: 30 };
            let bytes = fade.to_bytes(Format::V1);
            assert_eq!((bytes.len(), bytes[0], bytes[43]), (44, 0x0D, 30));
            read_back(&fade);
        }
    }

    #[test]
    fn values_out_of_the_documentation_are_refused() {
        let direction = Direction::Up;
        let refused = [
            Effect::Ripple {
                style: Style::Random,
                speed: 50,
                on_release: true,
            },
            Effect::Pulse {
                style: Style::Rainbow,
                speed: 101,
            },
            Effect::Rain {
                style: Style::Rainbow,
                speed: 50,
                direction,
            },
            Effect::Gradient(Vec::new()),
            Effect::Gradient(vec![stop(0); 11]),
            Effect::Gradient(vec![stop(50), stop(20)]),
            Effect::Gradient(vec![stop(101)]),
            Effect::Fade {
                style: FadeStyle::Rainbow,
                speed: 200,
            },
        ];
        for effect in refused {
            assert!(!effect.is_valid(), "{effect:?}");
        }
        for bytes in [
            &[0x06][..],
            &[0x05, 0, 1, 2, 3, 50],
            &[0x07, 0, 1, 2, 3, 50, 5],
            &[0x06, 3, 1, 2, 3, 50],
            &[],
        ] {
            assert_eq!(Effect::parse(bytes, Format::V1), None, "{bytes:02X?}");
        }
        // On some keys only.
        let mut some = Effect::Gradient(vec![stop(0)]).to_bytes(Format::V2);
        some[3] = 0;
        assert_eq!(Effect::parse(&some, Format::V2), None);
    }

    fn still(colour_of: impl Fn(u8) -> Rgb) -> Effect {
        let mut colours = KeyColours::default();
        for led in 0..LED_COUNT {
            colours.set(led, colour_of(led));
        }
        Effect::Still(Box::new(colours))
    }

    #[test]
    fn still_colours_are_layers_for_the_second_firmware() {
        let plain = still(|_| ORANGE);
        assert_eq!(plain.to_bytes(Format::V1).len(), 319);
        assert_eq!(plain.to_bytes(Format::V2).len(), 20);
        read_back(&plain);
        let two = still(|led| if led == 9 { Rgb::new(0, 0, 0xFF) } else { ORANGE });
        let bytes = two.to_bytes(Format::V2);
        assert_eq!(bytes.len(), 40);
        assert_eq!((bytes[20], bytes[22], bytes[39]), (0x03, 0b10, 0xFF));
        read_back(&two);
        // As many as it takes exactly, then too many: near enough.
        read_back(&still(|led| Rgb::new(led % 16, 0, 0)));
        let many = still(|led| Rgb::new(2 * led, 0, 200));
        let bytes = many.to_bytes(Format::V2);
        assert_eq!(bytes.len(), 16 * 20);
        let Some(Effect::Still(near)) = Effect::parse(&bytes, Format::V2) else {
            panic!("not still");
        };
        for led in 0..LED_COUNT {
            let colour = near.get(led).unwrap();
            assert_eq!(colour.blue, 200);
            assert!(colour.red.abs_diff(2 * led) <= 12, "LED {led}: {colour:?}");
        }
    }
}
