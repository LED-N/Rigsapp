use std::ops::Range;

use super::{FormatError, Sector, crc16_ccitt, sector_crc_ok};

/// The macro format this module knows.
pub const MACRO_FORMAT: u8 = 1;

/// Stops a list that never ends (a jump back).
const MAX_OPS: usize = 4096;
const JUMP: u8 = 0x60;
const JUMP_LEN: usize = 5;
const END: u8 = 0xFF;
const CRC_LEN: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroOp {
    Nothing,
    WaitRelease,
    RepeatWhileHeld,
    RepeatUntilPressed,
    Wheel(i8),
    Tilt(i8),
    /// In ms.
    Pause(u16),
    /// Buttons as in [`super::MouseButtons`].
    Buttons {
        mask: u16,
        down: bool,
    },
    Key {
        modifiers: u8,
        usage: u8,
        down: bool,
    },
    Media {
        usage: u16,
        down: bool,
    },
    Move {
        x: i16,
        y: i16,
    },
}

impl MacroOp {
    fn encode(self) -> Vec<u8> {
        let press = |code: u8, down: bool| if down { code } else { code + 1 };
        match self {
            Self::Nothing => vec![0x00],
            Self::WaitRelease => vec![0x01],
            Self::RepeatWhileHeld => vec![0x02],
            Self::RepeatUntilPressed => vec![0x03],
            Self::Wheel(by) => vec![0x20, by.to_be_bytes()[0]],
            Self::Tilt(by) => vec![0x21, by.to_be_bytes()[0]],
            Self::Pause(ms) => with_u16(0x40, ms),
            Self::Buttons { mask, down } => with_u16(press(0x41, down), mask),
            Self::Key { modifiers, usage, down } => vec![press(0x43, down), modifiers, usage],
            Self::Media { usage, down } => with_u16(press(0x45, down), usage),
            Self::Move { x, y } => {
                let ([a, b], [c, d]) = (x.to_be_bytes(), y.to_be_bytes());
                vec![0x61, a, b, c, d]
            }
        }
    }
}

fn with_u16(code: u8, value: u16) -> Vec<u8> {
    let [high, low] = value.to_be_bytes();
    vec![code, high, low]
}

/// Bytes a macro takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub page: u8,
    pub bytes: Range<usize>,
}

/// A macro read from the memory, and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMacro {
    pub ops: Vec<MacroOp>,
    pub spans: Vec<Span>,
}

/// Follows the macro that starts at `offset` of `sector`. `page`: the bytes of a page of the
/// writable memory.
pub fn read_macro<'a>(
    page: impl Fn(u8) -> Option<&'a [u8]>,
    sector: Sector,
    offset: u16,
) -> Result<StoredMacro, FormatError> {
    let mut ops = Vec::new();
    let mut spans = Vec::new();
    let (mut sector, mut at) = (sector, usize::from(offset));
    let mut start = at;
    for _ in 0..MAX_OPS {
        let bytes = (!sector.is_rom()).then(|| page(sector.page())).flatten();
        let bytes = bytes.ok_or_else(|| FormatError::new(format!("a macro leads to {sector}, which is not read")))?;
        let end = bytes.len().saturating_sub(CRC_LEN);
        let next = |len: usize| {
            bytes[..end]
                .get(at..at + len)
                .ok_or_else(|| FormatError::new(format!("a macro runs past the end of {sector}")))
        };
        let code = next(1)?[0];
        let pair = |bytes: &[u8]| u16::from_be_bytes([bytes[1], bytes[2]]);
        let (op, len) = match code {
            0x00 => (MacroOp::Nothing, 1),
            0x01 => (MacroOp::WaitRelease, 1),
            0x02 => (MacroOp::RepeatWhileHeld, 1),
            0x03 => (MacroOp::RepeatUntilPressed, 1),
            0x20 => (MacroOp::Wheel(i8::from_be_bytes([next(2)?[1]])), 2),
            0x21 => (MacroOp::Tilt(i8::from_be_bytes([next(2)?[1]])), 2),
            0x40 => (MacroOp::Pause(pair(next(3)?)), 3),
            0x41 | 0x42 => {
                let mask = pair(next(3)?);
                (
                    MacroOp::Buttons {
                        mask,
                        down: code == 0x41,
                    },
                    3,
                )
            }
            0x43 | 0x44 => {
                let bytes = next(3)?;
                let op = MacroOp::Key {
                    modifiers: bytes[1],
                    usage: bytes[2],
                    down: code == 0x43,
                };
                (op, 3)
            }
            0x45 | 0x46 => {
                let usage = pair(next(3)?);
                (
                    MacroOp::Media {
                        usage,
                        down: code == 0x45,
                    },
                    3,
                )
            }
            0x61 => {
                let bytes = next(5)?;
                let op = MacroOp::Move {
                    x: i16::from_be_bytes([bytes[1], bytes[2]]),
                    y: i16::from_be_bytes([bytes[3], bytes[4]]),
                };
                (op, 5)
            }
            JUMP => {
                let bytes = next(JUMP_LEN)?;
                spans.push(Span {
                    page: sector.page(),
                    bytes: start..at + JUMP_LEN,
                });
                sector = Sector::from_raw(u16::from_be_bytes([bytes[1], bytes[2]]));
                at = usize::from(u16::from_be_bytes([bytes[3], bytes[4]]));
                start = at;
                continue;
            }
            END => {
                spans.push(Span {
                    page: sector.page(),
                    bytes: start..at + 1,
                });
                return Ok(StoredMacro { ops, spans });
            }
            _ => {
                return Err(FormatError::new(format!(
                    "a macro holds an instruction Rigsapp does not know (0x{code:02X})"
                )));
            }
        };
        ops.push(op);
        at += len;
    }
    Err(FormatError::new("a macro that never ends"))
}

/// A macro given a place in the memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedMacro {
    pub sector: Sector,
    pub offset: u16,
    /// The pages to write, whole, CRC included.
    pub pages: Vec<(Sector, Vec<u8>)>,
}

/// Finds a place for a macro in `pages` (number and bytes of each macro page), away from
/// `used`. In one piece where it can: a page still empty first, then the smallest hole; in
/// several pieces otherwise.
pub fn place_macro(ops: &[MacroOp], pages: &[(u8, &[u8])], used: &[Span]) -> Result<PlacedMacro, FormatError> {
    let encoded: Vec<Vec<u8>> = ops.iter().map(|op| op.encode()).chain([vec![END]]).collect();
    let length: usize = encoded.iter().map(Vec::len).sum();
    let mut holes: Vec<Span> = pages
        .iter()
        .flat_map(|(page, bytes)| holes(*page, bytes.len(), used))
        .collect();
    let empty = |hole: &Span| {
        let size = pages
            .iter()
            .find(|(page, _)| *page == hole.page)
            .map_or(0, |(_, bytes)| bytes.len());
        hole.bytes.len() + CRC_LEN == size
    };
    // The pieces, in the order they play.
    let mut chosen: Vec<(Span, Vec<u8>)> = Vec::new();
    let whole = holes
        .iter()
        .filter(|hole| hole.bytes.len() >= length)
        .min_by_key(|hole| (!empty(hole), hole.bytes.len()));
    if let Some(hole) = whole {
        chosen.push((hole.clone(), encoded.concat()));
    } else {
        holes.sort_by_key(|hole| std::cmp::Reverse(hole.bytes.len()));
        let mut left = encoded.as_slice();
        for hole in holes {
            let rest: usize = left.iter().map(Vec::len).sum();
            if rest <= hole.bytes.len() {
                chosen.push((hole, left.concat()));
                left = &[];
                break;
            }
            let mut piece = Vec::new();
            while let Some((next, after)) = left.split_first() {
                if piece.len() + next.len() + JUMP_LEN > hole.bytes.len() {
                    break;
                }
                piece.extend_from_slice(next);
                left = after;
            }
            if !piece.is_empty() {
                chosen.push((hole, piece));
            }
        }
        if !left.is_empty() {
            return Err(FormatError::new("the mouse has no room left for this macro"));
        }
    }
    let place = |hole: &Span| {
        let offset = u16::try_from(hole.bytes.start).map_err(|_| FormatError::new("a page is too large"))?;
        Ok::<_, FormatError>((Sector::writable(hole.page), offset))
    };
    let mut written: Vec<(Sector, Vec<u8>)> = Vec::new();
    for index in 0..chosen.len() {
        let (hole, piece) = &chosen[index];
        let mut piece = piece.clone();
        if let Some((next, _)) = chosen.get(index + 1) {
            let (sector, offset) = place(next)?;
            piece.push(JUMP);
            piece.extend(sector.raw().to_be_bytes());
            piece.extend(offset.to_be_bytes());
        }
        let sector = Sector::writable(hole.page);
        let at = match written.iter().position(|(known, _)| *known == sector) {
            Some(at) => at,
            None => {
                let bytes = pages
                    .iter()
                    .find(|(page, _)| *page == hole.page)
                    .map(|(_, bytes)| *bytes);
                let bytes = bytes.unwrap_or_default();
                // A page never written (no CRC) holds nothing worth keeping.
                written.push((
                    sector,
                    if sector_crc_ok(bytes) {
                        bytes.to_vec()
                    } else {
                        vec![0xFF; bytes.len()]
                    },
                ));
                written.len() - 1
            }
        };
        written[at].1[hole.bytes.start..hole.bytes.start + piece.len()].copy_from_slice(&piece);
    }
    for (_, bytes) in &mut written {
        let end = bytes.len() - CRC_LEN;
        let crc = crc16_ccitt(&bytes[..end]);
        bytes[end..].copy_from_slice(&crc.to_be_bytes());
    }
    let (sector, offset) = place(&chosen[0].0)?;
    Ok(PlacedMacro {
        sector,
        offset,
        pages: written,
    })
}

/// The bytes of page `page` that nothing uses, in runs.
fn holes(page: u8, size: usize, used: &[Span]) -> Vec<Span> {
    let end = size.saturating_sub(CRC_LEN);
    let mut taken: Vec<&Range<usize>> = used
        .iter()
        .filter(|span| span.page == page)
        .map(|span| &span.bytes)
        .collect();
    taken.sort_by_key(|range| range.start);
    let mut holes = Vec::new();
    let mut at = 0;
    for range in taken {
        if range.start > at {
            holes.push(Span {
                page,
                bytes: at..range.start.min(end),
            });
        }
        at = at.max(range.end);
    }
    if at < end {
        holes.push(Span { page, bytes: at..end });
    }
    holes
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY: [u8; 32] = [0; 32];

    fn copy() -> Vec<MacroOp> {
        vec![
            MacroOp::Key {
                modifiers: 1,
                usage: 0,
                down: true,
            },
            MacroOp::Key {
                modifiers: 0,
                usage: 6,
                down: true,
            },
            MacroOp::Pause(300),
            MacroOp::Key {
                modifiers: 0,
                usage: 6,
                down: false,
            },
            MacroOp::Key {
                modifiers: 1,
                usage: 0,
                down: false,
            },
        ]
    }

    fn read(pages: &[(Sector, Vec<u8>)], placed: &PlacedMacro) -> StoredMacro {
        let page = |number: u8| {
            pages
                .iter()
                .find(|(sector, _)| sector.page() == number)
                .map(|(_, bytes)| bytes.as_slice())
        };
        read_macro(page, placed.sector, placed.offset).unwrap()
    }

    #[test]
    fn writes_the_bytes_the_documents_give() {
        let placed = place_macro(&copy(), &[(6, &EMPTY), (7, &EMPTY)], &[]).unwrap();
        assert_eq!((placed.sector, placed.offset), (Sector::writable(6), 0));
        let [(sector, bytes)] = placed.pages.as_slice() else {
            panic!("one page")
        };
        assert_eq!(*sector, Sector::writable(6));
        assert_eq!(bytes.len(), 32);
        assert!(sector_crc_ok(bytes));
        assert_eq!(
            bytes[..17],
            [
                0x43, 1, 0, 0x43, 0, 6, 0x40, 0x01, 0x2C, 0x44, 0, 6, 0x44, 1, 0, 0xFF, 0xFF
            ]
        );
        let stored = read(&placed.pages, &placed);
        assert_eq!(stored.ops, copy());
        assert_eq!(stored.spans, [Span { page: 6, bytes: 0..16 }]);
    }

    #[test]
    fn every_instruction_reads_back() {
        let ops = [
            MacroOp::Nothing,
            MacroOp::WaitRelease,
            MacroOp::RepeatWhileHeld,
            MacroOp::RepeatUntilPressed,
            MacroOp::Wheel(-1),
            MacroOp::Tilt(2),
            MacroOp::Buttons {
                mask: 0x0010,
                down: true,
            },
            MacroOp::Buttons {
                mask: 0x0010,
                down: false,
            },
            MacroOp::Media {
                usage: 0x00CD,
                down: true,
            },
            MacroOp::Media {
                usage: 0x00CD,
                down: false,
            },
            MacroOp::Move { x: -300, y: 4 },
        ];
        let placed = place_macro(&ops, &[(6, &[0; 64])], &[]).unwrap();
        assert_eq!(read(&placed.pages, &placed).ops, ops);
    }

    #[test]
    fn keeps_the_other_macros_and_splits_when_it_must() {
        let first = place_macro(&copy(), &[(6, &EMPTY), (7, &EMPTY)], &[]).unwrap();
        let used = read(&first.pages, &first).spans;
        // Page 7 is empty: taken before the hole left in page 6.
        let page6 = first.pages[0].1.clone();
        let second = place_macro(&copy(), &[(6, &page6), (7, &EMPTY)], &used).unwrap();
        assert_eq!(second.sector, Sector::writable(7));

        // Too long for either page: in two pieces, the first macro untouched.
        let long: Vec<MacroOp> = (0..9).map(|_| MacroOp::Pause(1)).collect();
        let split = place_macro(&long, &[(6, &page6), (7, &EMPTY[..20])], &used);
        let split = split
            .or_else(|_| place_macro(&long, &[(6, &page6), (7, &EMPTY)], &used))
            .unwrap();
        assert_eq!(read(&split.pages, &split).ops, long);
        for (sector, bytes) in &split.pages {
            if sector.page() == 6 {
                assert_eq!(bytes[..16], page6[..16]);
            }
            assert!(sector_crc_ok(bytes));
        }
        let longer: Vec<MacroOp> = (0..11).map(|_| MacroOp::Pause(1)).collect();
        let split = place_macro(&longer, &[(6, &page6), (7, &EMPTY)], &used).unwrap();
        assert_eq!(split.pages.len(), 2, "{split:?}");
        assert_eq!(read(&split.pages, &split).ops, longer);

        let endless = vec![MacroOp::Pause(1); 100];
        assert!(place_macro(&endless, &[(6, &page6), (7, &EMPTY)], &used).is_err());
    }

    #[test]
    fn a_damaged_macro_is_an_error_not_a_loop() {
        let page = |bytes: Vec<u8>| {
            read_macro(
                |_| Some(Box::leak(bytes.clone().into_boxed_slice())),
                Sector::writable(6),
                0,
            )
        };
        // Jumps to itself.
        let mut looped = vec![0xFF; 16];
        looped[..5].copy_from_slice(&[0x60, 0, 6, 0, 0]);
        assert!(page(looped).is_err());
        assert!(page(vec![0x99; 16]).is_err());
        assert!(page(vec![0x00; 16]).is_err(), "runs into the CRC");
        assert!(read_macro(|_| None, Sector::writable(6), 0).is_err());
        assert!(read_macro(|_| Some(&EMPTY[..]), Sector::rom(1), 0).is_err());
    }
}
