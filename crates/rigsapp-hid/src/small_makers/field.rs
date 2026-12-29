//! One setting of a mouse: where its bytes are, what they mean and what it accepts.

use crate::color::Rgb;
use crate::logitech_hidpp20::Error;
use crate::logitech_hidpp20::onboard::LedEffect;
use crate::logitech_hidpp20::options::{OptionKind, OptionValue};

type Get = Box<dyn Fn(&[u8]) -> Option<OptionValue> + Send>;
/// `None`: the value cannot be written. The bytes already hold what the mouse has.
type Put = Box<dyn Fn(&mut [u8], OptionValue) -> Option<()> + Send>;

pub struct Field {
    pub id: String,
    pub kind: OptionKind,
    /// What is read and written at once.
    pub place: u32,
    pub len: usize,
    get: Get,
    put: Put,
}

/// The effect of a light that only has a colour.
const FIXED: u16 = 1;

impl Field {
    pub fn new(
        id: impl Into<String>,
        kind: OptionKind,
        (place, len): (u32, usize),
        get: impl Fn(&[u8]) -> Option<i32> + Send + 'static,
        put: impl Fn(&mut [u8], i32) -> Option<()> + Send + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            kind,
            place,
            len,
            get: Box::new(move |bytes| get(bytes).map(OptionValue::Number)),
            put: Box::new(move |bytes, value| put(bytes, value.number()?)),
        }
    }

    /// Red, green, blue from `at`; `seal` fixes what depends on them.
    pub fn colour(
        id: impl Into<String>,
        (place, len): (u32, usize),
        at: usize,
        seal: impl Fn(&mut [u8]) + Send + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OptionKind::Light(vec![FIXED]),
            place,
            len,
            get: Box::new(move |bytes| {
                let rgb: [u8; 3] = bytes.get(at..at + 3)?.try_into().ok()?;
                Some(OptionValue::Light(LedEffect::Fixed {
                    color: Rgb::from_bytes(rgb),
                }))
            }),
            put: Box::new(move |bytes, value| {
                let OptionValue::Light(LedEffect::Fixed { color }) = value else {
                    return None;
                };
                bytes.get_mut(at..at + 3)?.copy_from_slice(&color.to_bytes());
                seal(bytes);
                Some(())
            }),
        }
    }

    /// A colour whose red, green and blue are at these places.
    pub fn colour_as(id: impl Into<String>, whole: (u32, usize), at: [usize; 3]) -> Self {
        let get = move |bytes: &[u8]| {
            let [red, green, blue] = at.map(|at| bytes.get(at).copied());
            Some(LedEffect::Fixed {
                color: Rgb::new(red?, green?, blue?),
            })
        };
        Self::light(id, &[FIXED], whole, get, move |bytes, effect| {
            let LedEffect::Fixed { color } = effect else {
                return None;
            };
            for (at, value) in at.into_iter().zip(color.to_bytes()) {
                *bytes.get_mut(at)? = value;
            }
            Some(())
        })
    }

    /// A whole light, among the effects of these numbers.
    pub fn light(
        id: impl Into<String>,
        effects: &[u16],
        (place, len): (u32, usize),
        get: impl Fn(&[u8]) -> Option<LedEffect> + Send + 'static,
        put: impl Fn(&mut [u8], LedEffect) -> Option<()> + Send + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OptionKind::Light(effects.to_vec()),
            place,
            len,
            get: Box::new(move |bytes| get(bytes).map(OptionValue::Light)),
            put: Box::new(move |bytes, value| match value {
                OptionValue::Light(effect) => put(bytes, effect),
                OptionValue::Number(_) => None,
            }),
        }
    }

    /// One byte at `at` of what is read, which holds one of these codes.
    pub fn codes(id: impl Into<String>, (place, len): (u32, usize), at: usize, codes: &[(u8, i32)]) -> Self {
        let kind = kind_of(codes);
        let codes = codes.to_vec();
        let back = codes.clone();
        Self::new(
            id,
            kind,
            (place, len),
            move |bytes| value_of(&codes, *bytes.get(at)?),
            move |bytes, value| {
                *bytes.get_mut(at)? = code_of(&back, value)?;
                Some(())
            },
        )
    }

    pub fn switch(id: impl Into<String>, whole: (u32, usize), at: usize) -> Self {
        Self::codes(id, whole, at, &[(0, 0), (1, 1)])
    }

    /// One byte that counts `scale` at a time.
    pub fn range(
        id: impl Into<String>,
        whole: (u32, usize),
        at: usize,
        (min, max, step): (i32, i32, i32),
        scale: i32,
    ) -> Self {
        Self::new(
            id,
            OptionKind::Range { min, max, step },
            whole,
            move |bytes| Some(i32::from(*bytes.get(at)?) * scale).filter(|value| (min..=max).contains(value)),
            move |bytes, value| {
                *bytes.get_mut(at)? = u8::try_from(value / scale).ok()?;
                Some(())
            },
        )
    }

    /// The same, unreadable when `is_right` says the bytes are something else.
    #[must_use]
    pub fn only_if(mut self, is_right: impl Fn(&[u8]) -> bool + Send + 'static) -> Self {
        let get = self.get;
        self.get = Box::new(move |bytes| if is_right(bytes) { get(bytes) } else { None });
        self
    }

    /// The same, with `seal` run on what is about to be written.
    #[must_use]
    pub fn sealed(mut self, seal: impl Fn(&mut [u8]) + Send + 'static) -> Self {
        let put = self.put;
        self.put = Box::new(move |bytes, value| {
            put(bytes, value)?;
            seal(bytes);
            Some(())
        });
        self
    }

    pub fn value(&self, bytes: &[u8]) -> Option<OptionValue> {
        let value = (self.get)(bytes)?;
        // A choice shows only what it lists.
        match (&self.kind, value) {
            (OptionKind::Choice(values), OptionValue::Number(value)) if !values.contains(&value) => None,
            _ => Some(value),
        }
    }

    pub fn put(&self, bytes: &mut [u8], value: OptionValue) -> Result<(), Error> {
        (self.put)(bytes, value).ok_or_else(|| Error::Refused(format!("\"{}\" cannot be {value:?}", self.id)))
    }
}

/// On and off, or a choice among the values, in the table's order.
pub(crate) fn kind_of(codes: &[(u8, i32)]) -> OptionKind {
    let mut values: Vec<i32> = Vec::new();
    for &(_, value) in codes {
        if !values.contains(&value) {
            values.push(value);
        }
    }
    if values == [0, 1] {
        OptionKind::Switch
    } else {
        OptionKind::Choice(values)
    }
}

pub(crate) fn value_of(codes: &[(u8, i32)], code: u8) -> Option<i32> {
    codes.iter().find(|(known, _)| *known == code).map(|(_, value)| *value)
}

pub(crate) fn code_of(codes: &[(u8, i32)], value: i32) -> Option<u8> {
    codes.iter().find(|(_, known)| *known == value).map(|(code, _)| *code)
}

/// DPI steps kept together: how many are in use, then a record each, with X and maybe Y.
pub(crate) struct Steps {
    /// What is read and written at once.
    pub whole: (u32, usize),
    pub count: usize,
    /// The first record, how long each is, and where X is in it.
    pub first: usize,
    pub stride: usize,
    pub x: usize,
    /// Y follows X: they move together as long as they are the same.
    pub has_y: bool,
    pub is_big_endian: bool,
    pub most: usize,
    /// Smallest, biggest, step.
    pub range: (i32, i32, i32),
}

impl Steps {
    /// Their number, then each. A step that comes into use starts as the last one.
    pub fn fields(&self) -> Vec<Field> {
        let &Self {
            whole,
            count,
            first,
            stride,
            most,
            ..
        } = self;
        let mut fields = vec![Field::new(
            super::DPI_STEPS,
            OptionKind::Range {
                min: 1,
                max: most as i32,
                step: 1,
            },
            whole,
            move |bytes| Some(i32::from(*bytes.get(count)?)).filter(|steps| (1..=most as i32).contains(steps)),
            move |bytes, steps| {
                let steps = usize::try_from(steps).ok()?;
                let before = usize::from(*bytes.get(count)?).clamp(1, most);
                fill(bytes, (first, stride), before, steps);
                bytes[count] = steps as u8;
                Some(())
            },
        )];
        fields.extend(self.values());
        fields
    }

    /// Only the steps, when their number is kept in another way.
    pub fn values(&self) -> Vec<Field> {
        let &Self {
            whole,
            has_y,
            is_big_endian,
            range: (min, max, step),
            ..
        } = self;
        (0..self.most)
            .map(|index| {
                let at = self.first + self.stride * index + self.x;
                Field::new(
                    format!("{}{}", super::DPI_STEP, index + 1),
                    OptionKind::Range { min, max, step },
                    whole,
                    move |bytes| {
                        let dpi: [u8; 2] = bytes.get(at..at + 2)?.try_into().ok()?;
                        let dpi = if is_big_endian {
                            u16::from_be_bytes(dpi)
                        } else {
                            u16::from_le_bytes(dpi)
                        };
                        Some(dpi.into()).filter(|dpi| *dpi > 0)
                    },
                    move |bytes, dpi| {
                        let dpi = u16::try_from(dpi).ok()?;
                        let dpi = if is_big_endian {
                            dpi.to_be_bytes()
                        } else {
                            dpi.to_le_bytes()
                        };
                        if has_y && bytes.get(at..at + 2)? == bytes.get(at + 2..at + 4)? {
                            bytes[at + 2..at + 4].copy_from_slice(&dpi);
                        }
                        bytes.get_mut(at..at + 2)?.copy_from_slice(&dpi);
                        Some(())
                    },
                )
            })
            .collect()
    }
}

/// Copies the last step in use, the `before`th, to the ones up to `steps`.
pub(crate) fn fill(bytes: &mut [u8], (first, stride): (usize, usize), before: usize, steps: usize) {
    for step in before..steps {
        let last = first + stride * (before - 1);
        bytes.copy_within(last..last + stride, first + stride * step);
    }
}

/// A signed byte at `at`.
pub(crate) fn degrees(whole: (u32, usize), at: usize, most: i32) -> Field {
    Field::new(
        "rotation",
        OptionKind::Range {
            min: -most,
            max: most,
            step: 1,
        },
        whole,
        move |bytes| Some(i32::from(i8::from_ne_bytes([*bytes.get(at)?]))).filter(|degrees| degrees.abs() <= most),
        move |bytes, degrees| {
            *bytes.get_mut(at)? = i8::try_from(degrees).ok()?.to_ne_bytes()[0];
            Some(())
        },
    )
}

/// One bit of the byte at `at`.
pub(crate) fn flag(id: &str, whole: (u32, usize), at: usize, bit: u8) -> Field {
    Field::new(
        id,
        OptionKind::Switch,
        whole,
        move |bytes| Some(i32::from(bytes.get(at)? & bit != 0)),
        move |bytes, on| {
            let byte = bytes.get_mut(at)?;
            *byte = if on == 0 { *byte & !bit } else { *byte | bit };
            Some(())
        },
    )
}

/// A DPI among the ones the sensor knows, each with its number in the mouse; the nearest is taken.
pub(crate) fn dpi_from(
    id: impl Into<String>,
    whole: (u32, usize),
    table: Vec<(i32, u16)>,
    step: i32,
    get: impl Fn(&[u8]) -> Option<u16> + Send + 'static,
    put: impl Fn(&mut [u8], u16) -> Option<()> + Send + 'static,
) -> Field {
    let bounds = |table: &[(i32, u16)]| Some((table.first()?.0, table.last()?.0));
    let (min, max) = bounds(&table).unwrap_or_default();
    let back = table.clone();
    Field::new(
        id,
        OptionKind::Range { min, max, step },
        whole,
        move |bytes| {
            let code = get(bytes)?;
            table.iter().find(|(_, known)| *known == code).map(|(dpi, _)| *dpi)
        },
        move |bytes, dpi| {
            let (_, code) = back.iter().min_by_key(|(known, _)| (known - dpi).abs())?;
            put(bytes, *code)
        },
    )
}

/// How long an effect takes at each of a mouse's speeds, from the slowest, in milliseconds.
pub(crate) fn period_of(speed: usize, speeds: usize) -> u16 {
    let last = speeds.max(2) - 1;
    (SLOWEST - (SLOWEST - FASTEST) * speed.min(last) / last) as u16
}

/// The speed nearest to this duration.
pub(crate) fn speed_of(period: u16, speeds: usize) -> usize {
    (0..speeds)
        .min_by_key(|speed| period_of(*speed, speeds).abs_diff(period))
        .unwrap_or_default()
}

const SLOWEST: usize = 10_000;
const FASTEST: usize = 1000;
