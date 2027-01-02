//! What the PC's firmware says of its parts (SMBIOS): the memory modules one by one, and whether
//! it is a laptop. The serial numbers beside them are never read.

use rigsapp_core::tuning::memory::Module;

const CASE: u8 = 3;
const MEMORY: u8 = 17;

/// One structure of the firmware's tables: its fixed part, and its texts.
struct Entry<'a> {
    fixed: &'a [u8],
    texts: &'a [u8],
}

impl Entry<'_> {
    fn byte(&self, at: usize) -> Option<u8> {
        self.fixed.get(at).copied()
    }

    fn number(&self, at: usize) -> Option<u32> {
        Some(u16::from_le_bytes([self.byte(at)?, self.byte(at + 1)?]).into())
    }

    fn long(&self, at: usize) -> Option<u32> {
        Some(self.number(at)? | self.number(at + 2)? << 16)
    }

    /// Texts are counted from 1; 0: none.
    fn text(&self, at: usize) -> String {
        let text = self
            .byte(at)
            .and_then(|number| usize::from(number).checked_sub(1))
            .and_then(|number| self.texts.split(|byte| *byte == 0).nth(number));
        String::from_utf8_lossy(text.unwrap_or_default()).trim().to_owned()
    }
}

/// Stops at the first one that makes no sense.
fn entries(mut tables: &[u8]) -> impl Iterator<Item = Entry<'_>> {
    std::iter::from_fn(move || {
        let length = usize::from(*tables.get(1)?);
        let fixed = tables.get(..length).filter(|_| length >= 4)?;
        let rest = &tables[length..];
        let end = rest.windows(2).position(|pair| pair == [0, 0])?;
        tables = &rest[end + 2..];
        Some(Entry {
            fixed,
            texts: &rest[..end],
        })
    })
}

pub(super) fn modules(tables: &[u8]) -> Vec<Module> {
    entries(tables)
        .filter(|entry| entry.byte(0) == Some(MEMORY))
        .filter_map(|entry| {
            let mib = match entry.number(0x0C)? {
                // An empty place, or a size that is not known.
                0 | 0xFFFF => return None,
                // Too large for this field: written further.
                0x7FFF => entry.long(0x1C)? & 0x7FFF_FFFF,
                size if size & 0x8000 != 0 => (size & 0x7FFF) / 1024,
                size => size,
            };
            let speed = |at| entry.number(at).filter(|speed| (200..0xFFFF).contains(speed));
            Some(Module {
                ddr: match entry.byte(0x12)? {
                    0x18 => 3,
                    0x1A => 4,
                    0x22 => 5,
                    _ => 0,
                },
                mib,
                part: entry.text(0x1A),
                announced: speed(0x15),
                running: speed(0x20),
            })
        })
        .collect()
}

/// `None`: the firmware does not say what the case is.
pub(super) fn is_laptop(tables: &[u8]) -> Option<bool> {
    let case = entries(tables).find(|entry| entry.byte(0) == Some(CASE))?.byte(5)? & 0x7F;
    match case {
        // Other, and unknown.
        0..=2 => None,
        // Portable, laptop, notebook, hand held, sub notebook, tablet, convertible, detachable.
        8..=11 | 14 | 30..=32 => Some(true),
        _ => Some(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: u8, length: u8, texts: &[u8], fill: impl Fn(&mut [u8])) -> Vec<u8> {
        let mut bytes = vec![0; length.into()];
        (bytes[0], bytes[1]) = (kind, length);
        fill(&mut bytes);
        bytes.extend(texts);
        bytes.extend([0, 0]);
        bytes
    }

    fn module(size: u16, ddr: u8, can: u16, set: u16) -> Vec<u8> {
        entry(MEMORY, 0x28, b"DIMM A1\0Maker\0SERIAL\0CMK16GX4M2B3200C16  ", |fixed| {
            fixed[0x0C..0x0E].copy_from_slice(&size.to_le_bytes());
            fixed[0x12] = ddr;
            fixed[0x15..0x17].copy_from_slice(&can.to_le_bytes());
            fixed[0x1A] = 4;
            fixed[0x1C..0x20].copy_from_slice(&49152u32.to_le_bytes());
            fixed[0x20..0x22].copy_from_slice(&set.to_le_bytes());
        })
    }

    #[test]
    fn modules_are_read_one_by_one_without_their_serial_numbers() {
        let mut tables = entry(1, 0x1B, b"Maker\0PC", |_| ());
        tables.extend(module(0, 2, 0, 0));
        tables.extend(module(8192, 0x1A, 2133, 2133));
        tables.extend(module(0x7FFF, 0x22, 4800, 0));
        tables.extend([127, 4, 0, 0, 0, 0]);
        let found = modules(&tables);
        assert_eq!(found.len(), 2);
        assert_eq!(
            found[0],
            Module {
                ddr: 4,
                mib: 8192,
                part: "CMK16GX4M2B3200C16".to_owned(),
                announced: Some(2133),
                running: Some(2133),
            }
        );
        assert_eq!((found[1].ddr, found[1].mib, found[1].running), (5, 49152, None));
        // Cut anywhere, it never fails.
        for end in 0..tables.len() {
            assert!(modules(&tables[..end]).len() <= 2);
        }
        assert!(modules(&[17, 0, 1]).is_empty());
    }

    #[test]
    fn a_laptop_says_so() {
        let case = |kind: u8| entry(CASE, 0x15, b"Maker", |fixed| fixed[5] = kind);
        assert_eq!(is_laptop(&case(10)), Some(true));
        assert_eq!(is_laptop(&case(0x80 | 31)), Some(true));
        assert_eq!(is_laptop(&case(3)), Some(false));
        assert_eq!(is_laptop(&case(2)), None);
        assert_eq!(is_laptop(&[]), None);
    }
}
