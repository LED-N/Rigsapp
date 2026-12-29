//! The kernel streaming requests that read and set a webcam's settings (Microsoft's
//! documentation: "PROPSETID_VIDCAP_CAMERACONTROL", "PROPSETID_VIDCAP_VIDEOPROCAMP" and
//! "KSPROPERTY_DESCRIPTION"), as bytes: no I/O here, so it is tested on any system.
//!
//! ```text
//! request (KSPROPERTY)  set GUID (16) | property ID (4) | flags (4)
//! value                 request (24) | value (4) | flags (4) | capabilities (4) | padding (4)
//! description           access (4) | size (4) | type (24) | member lists (4) | reserved (4)
//!   member list         kind (4) | bytes per member (4) | members (4) | flags (4) | members…
//! ```
//!
//! A setting's description has a list with its range (step, reserved, minimum, maximum), and
//! may have one with its default value. Read on a Brio 300: the range comes in a list of the
//! kind meant for ranges without a step, only its size (16 bytes) tells; and the default comes
//! only when asked for by itself, as a description with that one list.

use super::{Control, Range, Reading};

const CAMERA_CONTROL: u128 = 0xc6e13370_30ac_11d0_a18c_00a0c9118956;
const VIDEO_PROC_AMP: u128 = 0xc6e13360_30ac_11d0_a18c_00a0c9118956;

const GET: u32 = 1;
const SET: u32 = 2;
const BASIC_SUPPORT: u32 = 0x200;
const DEFAULT_VALUES: u32 = 0x1_0000;

const AUTO: u32 = 1;
const MANUAL: u32 = 2;

const RANGES: u32 = 1;
const STEPPED_RANGES: u32 = 2;
const VALUES: u32 = 3;
const DEFAULT: u32 = 1;
/// Bytes of a range with a step.
const STEPPED_LEN: usize = 16;

pub const VALUE_LEN: usize = 40;
/// Room for a description: about 100 bytes are used.
pub const DESCRIPTION_LEN: usize = 512;

/// Which property a control is.
fn property(control: Control) -> (u128, u32) {
    match control {
        Control::Pan => (CAMERA_CONTROL, 0),
        Control::Tilt => (CAMERA_CONTROL, 1),
        Control::Roll => (CAMERA_CONTROL, 2),
        Control::Zoom => (CAMERA_CONTROL, 3),
        Control::Exposure => (CAMERA_CONTROL, 4),
        Control::Iris => (CAMERA_CONTROL, 5),
        Control::Focus => (CAMERA_CONTROL, 6),
        Control::LowLight => (CAMERA_CONTROL, 19),
        Control::Brightness => (VIDEO_PROC_AMP, 0),
        Control::Contrast => (VIDEO_PROC_AMP, 1),
        Control::Hue => (VIDEO_PROC_AMP, 2),
        Control::Saturation => (VIDEO_PROC_AMP, 3),
        Control::Sharpness => (VIDEO_PROC_AMP, 4),
        Control::Gamma => (VIDEO_PROC_AMP, 5),
        Control::Colour => (VIDEO_PROC_AMP, 6),
        Control::WhiteBalance => (VIDEO_PROC_AMP, 7),
        Control::Backlight => (VIDEO_PROC_AMP, 8),
        Control::Gain => (VIDEO_PROC_AMP, 9),
        Control::DigitalZoom => (VIDEO_PROC_AMP, 10),
        Control::AntiFlicker => (VIDEO_PROC_AMP, 13),
    }
}

/// The request, padded to the size of a value: the driver takes it in either size.
fn request(control: Control, flags: u32) -> Vec<u8> {
    let (set, id) = property(control);
    let mut bytes = Vec::with_capacity(VALUE_LEN);
    // A GUID in memory: its first three fields in little endian, the rest as written.
    bytes.extend(((set >> 96) as u32).to_le_bytes());
    bytes.extend(((set >> 80) as u16).to_le_bytes());
    bytes.extend(((set >> 64) as u16).to_le_bytes());
    bytes.extend((set as u64).to_be_bytes());
    bytes.extend(id.to_le_bytes());
    bytes.extend(flags.to_le_bytes());
    bytes.resize(VALUE_LEN, 0);
    bytes
}

pub fn get(control: Control) -> Vec<u8> {
    request(control, GET)
}

pub fn describe(control: Control) -> Vec<u8> {
    request(control, BASIC_SUPPORT)
}

/// Asks for the default value alone.
pub fn describe_default(control: Control) -> Vec<u8> {
    request(control, DEFAULT_VALUES)
}

/// The request that sets `control`, which is also its data. With `auto`, the camera chooses
/// and `value` is only what it starts from.
pub fn set(control: Control, value: i32, auto: bool) -> Vec<u8> {
    let mut bytes = request(control, SET);
    bytes[24..28].copy_from_slice(&value.to_le_bytes());
    bytes[28..32].copy_from_slice(&(if auto { AUTO } else { MANUAL }).to_le_bytes());
    bytes
}

/// A value as the camera answers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    pub value: i32,
    pub auto: bool,
    pub can_auto: bool,
}

pub fn read_value(answer: &[u8]) -> Option<Answer> {
    Some(Answer {
        value: number(answer, 24)? as i32,
        auto: number(answer, 28)? & AUTO != 0,
        can_auto: number(answer, 32)? & AUTO != 0,
    })
}

/// The range in a description. `None`: it has none (some settings do without), or makes no
/// sense.
pub fn read_range(answer: &[u8]) -> Option<Range> {
    let (range, default) = members(answer)?;
    let (min, max, step) = range?;
    (min < max).then_some(Range {
        min,
        max,
        step: i32::try_from(step).unwrap_or(1).max(1),
        default: default.filter(|value| (min..=max).contains(value)),
    })
}

/// The default value in the answer to [`describe_default`].
pub fn read_default(answer: &[u8]) -> Option<i32> {
    members(answer)?.1
}

/// Minimum, maximum and step.
type Bounds = (i32, i32, u32);

/// What a description's lists say: the range and the default value.
fn members(answer: &[u8]) -> Option<(Option<Bounds>, Option<i32>)> {
    let mut range = None;
    let mut default = None;
    let mut at = 40;
    for _ in 0..number(answer, 32)? {
        let kind = number(answer, at)?;
        let size = number(answer, at + 4)? as usize;
        let count = number(answer, at + 8)? as usize;
        let flags = number(answer, at + 12)?;
        let first = at + 16;
        match kind {
            RANGES | STEPPED_RANGES if count > 0 && size >= STEPPED_LEN => {
                range = Some((
                    number(answer, first + 8)? as i32,
                    number(answer, first + 12)? as i32,
                    number(answer, first)?,
                ));
            }
            RANGES if count > 0 => {
                range = Some((number(answer, first)? as i32, number(answer, first + 4)? as i32, 1));
            }
            VALUES if count > 0 && flags & DEFAULT != 0 => default = Some(number(answer, first)? as i32),
            _ => {}
        }
        at = first.checked_add(size.checked_mul(count)?)?;
    }
    Some((range, default))
}

/// A made-up camera's description of a setting, laid out as a Brio 300's.
pub fn description(range: Range) -> Vec<u8> {
    let mut words = vec![3u32, 0];
    words.extend([0; 6]);
    words.extend([1, 0]);
    words.extend([RANGES, 16, 1, 0]);
    words.extend([range.step as u32, 0, range.min as u32, range.max as u32]);
    bytes_of(&words)
}

/// What a made-up camera answers when asked for a default value.
pub fn default_description(default: i32) -> Vec<u8> {
    let mut words = vec![3u32, 0];
    words.extend([0; 6]);
    words.extend([1, 0]);
    words.extend([VALUES, 4, 1, DEFAULT, default as u32]);
    bytes_of(&words)
}

fn bytes_of(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// What a made-up camera answers when asked for a value.
pub fn answer(reading: &Reading) -> Vec<u8> {
    let mut bytes = set(reading.control, reading.value, reading.auto);
    let can = MANUAL | if reading.can_auto { AUTO } else { 0 };
    bytes[32..36].copy_from_slice(&can.to_le_bytes());
    bytes
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_laid_out_as_windows_expects() {
        let bytes = set(Control::Exposure, -6, false);
        assert_eq!(bytes.len(), VALUE_LEN);
        assert_eq!(
            bytes[..16],
            [
                0x70, 0x33, 0xE1, 0xC6, 0xAC, 0x30, 0xD0, 0x11, 0xA1, 0x8C, 0, 0xA0, 0xC9, 0x11, 0x89, 0x56
            ]
        );
        assert_eq!(bytes[16..24], [4, 0, 0, 0, 2, 0, 0, 0]);
        assert_eq!(bytes[24..32], [0xFA, 0xFF, 0xFF, 0xFF, 2, 0, 0, 0]);
        assert_eq!(set(Control::WhiteBalance, 4000, true)[28], 1);
        assert_eq!(describe(Control::AntiFlicker)[..24], {
            let mut expected = get(Control::Brightness)[..24].to_vec();
            expected[16] = 13;
            expected[20..22].copy_from_slice(&[0, 2]);
            expected
        });
    }

    #[test]
    fn reads_a_value_and_who_chooses_it() {
        let mut answer = get(Control::Exposure);
        answer[24..28].copy_from_slice(&(-5i32).to_le_bytes());
        answer[28] = 1;
        answer[32] = 3;
        let read = read_value(&answer).unwrap();
        assert_eq!((read.value, read.auto, read.can_auto), (-5, true, true));
        assert_eq!(read_value(&answer[..30]), None);
    }

    /// The description of the same range as other drivers may give it: another kind, and the
    /// default value in a second list.
    fn with_default(range: Range, default: i32) -> Vec<u8> {
        let mut bytes = description(range);
        bytes[32] = 2;
        bytes[40] = STEPPED_RANGES as u8;
        bytes.extend(&default_description(default)[40..]);
        bytes
    }

    #[test]
    fn reads_a_brio_300() {
        // Its exposure, word for word.
        let mut answer = vec![0; 40];
        answer[32] = 1;
        answer.extend(bytes_of(&[1, 0x10, 1, 0, 1, 0, 0xFFFF_FFF5, 0xFFFF_FFFE]));
        let range = Range {
            min: -11,
            max: -2,
            step: 1,
            default: None,
        };
        assert_eq!(read_range(&answer), Some(range));
        assert_eq!(read_default(&answer), None);
        answer.truncate(40);
        answer.extend(bytes_of(&[3, 4, 1, 1, 0xFFFF_FFFA]));
        assert_eq!(read_default(&answer), Some(-6));
        assert_eq!(read_range(&answer), None);
        assert_eq!(describe_default(Control::Exposure)[20..24], [0, 0, 1, 0]);
    }

    #[test]
    fn reads_a_range_and_refuses_a_broken_one() {
        let range = Range {
            min: -11,
            max: -2,
            step: 1,
            default: Some(-5),
        };
        let bytes = with_default(range, -5);
        assert_eq!(read_range(&bytes), Some(range));
        for cut in 0..bytes.len() {
            assert_eq!(read_range(&bytes[..cut]), None, "{cut} bytes");
        }
        let undefined = Range { default: None, ..range };
        assert_eq!(read_range(&description(range)), Some(undefined));
        // A range without a step: the minimum and the maximum alone.
        let mut plain = vec![0; 40];
        plain[32] = 1;
        plain.extend(bytes_of(&[RANGES, 8, 1, 0, 0, 255]));
        let read = read_range(&plain).unwrap();
        assert_eq!((read.min, read.max, read.step), (0, 255, 1));
        // Lists of an absurd size, a range upside down, a default outside.
        let mut absurd = bytes.clone();
        absurd[44..52].copy_from_slice(&[0xFF; 8]);
        assert_eq!(read_range(&absurd), None);
        assert_eq!(
            read_range(&description(Range {
                min: 5,
                max: 5,
                ..range
            })),
            None
        );
        assert_eq!(read_range(&with_default(range, 3)), Some(undefined));
    }
}
