//! Reads a GIF file: its pictures in grey, one after the other, and how long each stays. No
//! input or output here. Written for Rigsapp from the format's description (GIF89a): the
//! window's toolkit reads still pictures only.

/// The most points a side has: a file cannot ask for gigabytes.
const MAX_SIDE: usize = 4096;
/// The most points one picture has.
const MAX_AREA: usize = 4_000_000;
/// The pictures after these are left out.
const MAX_FRAMES: usize = 600;
/// The most points kept, all pictures together.
const MAX_KEPT: usize = 32_000_000;
/// How long a picture stays when the file says nothing, or less than browsers accept.
const USUAL_MS: u32 = 100;

/// One picture of the animation, whole (what it leaves unchanged is drawn too).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// 0 to 255, row by row; what is transparent is black.
    pub grey: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub ms: u32,
}

/// The pictures of `file`, made smaller than `width` across; `None`: not a GIF. A file cut
/// short gives the pictures it holds.
pub fn read(file: &[u8], width: usize) -> Option<Vec<Frame>> {
    read_as(file, width, GREY)
}

/// The same with their colours: three bytes for each point, instead of one in `grey`.
pub fn read_colours(file: &[u8], width: usize) -> Option<Vec<Frame>> {
    let one = |part: usize| {
        let mut share = [0; 3];
        share[part] = 1000;
        read_as(file, width, share)
    };
    let (mut red, green, blue) = (one(0)?, one(1)?, one(2)?);
    for ((red, green), blue) in red.iter_mut().zip(&green).zip(&blue) {
        let points = red.grey.iter().zip(&green.grey).zip(&blue.grey);
        red.grey = points.flat_map(|((&red, &green), &blue)| [red, green, blue]).collect();
    }
    Some(red)
}

/// What red, green and blue give to the light of a colour, in thousandths.
const GREY: [u32; 3] = [299, 587, 114];

fn read_as(file: &[u8], width: usize, share: [u32; 3]) -> Option<Vec<Frame>> {
    let mut from = Bytes(file);
    let start = from.take(6)?;
    if start != b"GIF87a" && start != b"GIF89a" {
        return None;
    }
    let (columns, rows) = (from.number()?, from.number()?);
    let area = columns * rows;
    if area == 0 || columns > MAX_SIDE || rows > MAX_SIDE || area > MAX_AREA {
        return None;
    }
    let packed = from.byte()?;
    from.take(2)?;
    let common = palette(&mut from, packed, share)?;
    let mut reader = Reader {
        columns,
        rows,
        step: columns.div_ceil(width.max(1)),
        share,
        common,
        screen: vec![0; area],
        frames: Vec::new(),
        kept: 0,
    };
    while reader.frames.len() < MAX_FRAMES && reader.kept < MAX_KEPT && reader.block(&mut from).is_some() {}
    (!reader.frames.is_empty()).then_some(reader.frames)
}

struct Reader {
    columns: usize,
    rows: usize,
    /// So many points across and down become one.
    step: usize,
    /// What is read of the colours ([`GREY`]).
    share: [u32; 3],
    common: Vec<u8>,
    screen: Vec<u8>,
    frames: Vec<Frame>,
    /// Points in `frames`.
    kept: usize,
}

/// What is said of the picture that follows.
#[derive(Default)]
struct Control {
    /// What becomes of its points after it: 2, black again; 3, what was there before.
    after: u8,
    ms: u32,
    transparent: Option<u8>,
}

impl Reader {
    /// Reads up to the next picture, and draws it; `None`: there is none, or it is cut short.
    fn block(&mut self, from: &mut Bytes) -> Option<()> {
        let mut control = Control::default();
        loop {
            match from.byte()? {
                0x21 => {
                    let kind = from.byte()?;
                    let data = from.blocks()?;
                    if kind == 0xF9 && data.len() >= 4 {
                        control = Control {
                            after: data[0] >> 2 & 7,
                            // In hundredths of a second.
                            ms: 10 * u32::from(u16::from_le_bytes([data[1], data[2]])),
                            transparent: (data[0] & 1 == 1).then_some(data[3]),
                        };
                    }
                }
                0x2C => return self.picture(from, &control),
                _ => return None,
            }
        }
    }

    fn picture(&mut self, from: &mut Bytes, control: &Control) -> Option<()> {
        let (left, top) = (from.number()?, from.number()?);
        let (width, height) = (from.number()?, from.number()?);
        if width > MAX_SIDE || height > MAX_SIDE || width * height > MAX_AREA {
            return None;
        }
        let packed = from.byte()?;
        let own = palette(from, packed, self.share)?;
        let bits = from.byte()?;
        let points = unpacked(bits, &from.blocks()?, width * height)?;
        let colours = if own.is_empty() { &self.common } else { &own };
        let before = (control.after == 3).then(|| self.screen.clone());
        let order = rows_of(height, packed & 0x40 != 0);
        let mut covered = Vec::new();
        for (line, row) in points.chunks(width.max(1)).zip(order) {
            for (column, &colour) in line.iter().enumerate() {
                let (x, y) = (left + column, top + row);
                if x >= self.columns || y >= self.rows {
                    continue;
                }
                let at = y * self.columns + x;
                if control.after == 2 {
                    covered.push(at);
                }
                if Some(colour) != control.transparent {
                    self.screen[at] = colours.get(usize::from(colour)).copied().unwrap_or(0);
                }
            }
        }
        self.keep(if control.ms < 20 { USUAL_MS } else { control.ms });
        if let Some(before) = before {
            self.screen = before;
        }
        for at in covered {
            self.screen[at] = 0;
        }
        Some(())
    }

    /// The screen as it is now becomes a picture.
    fn keep(&mut self, ms: u32) {
        let (width, height) = (self.columns.div_ceil(self.step), self.rows.div_ceil(self.step));
        let mut grey = Vec::with_capacity(width * height);
        for row in 0..height {
            for column in 0..width {
                let (mut sum, mut count) = (0u32, 0u32);
                for y in row * self.step..((row + 1) * self.step).min(self.rows) {
                    let line = &self.screen[y * self.columns..(y + 1) * self.columns];
                    for &point in &line[column * self.step..((column + 1) * self.step).min(self.columns)] {
                        sum += u32::from(point);
                        count += 1;
                    }
                }
                grey.push(u8::try_from(sum / count.max(1)).unwrap_or(u8::MAX));
            }
        }
        self.kept += grey.len();
        self.frames.push(Frame {
            grey,
            width,
            height,
            ms,
        });
    }
}

/// The colours that follow, in grey; none if `packed` says so.
fn palette(from: &mut Bytes, packed: u8, share: [u32; 3]) -> Option<Vec<u8>> {
    if packed & 0x80 == 0 {
        return Some(Vec::new());
    }
    let colours = from.take(3 << (usize::from(packed & 7) + 1))?;
    Some(
        colours
            .as_chunks::<3>()
            .0
            .iter()
            .map(|colour| {
                let light: u32 = colour
                    .iter()
                    .zip(share)
                    .map(|(&part, share)| share * u32::from(part))
                    .sum();
                u8::try_from(light / 1000).unwrap_or(u8::MAX)
            })
            .collect(),
    )
}

/// The order the rows come in: an interlaced picture gives every eighth row first.
fn rows_of(height: usize, interlaced: bool) -> Vec<usize> {
    if !interlaced {
        return (0..height).collect();
    }
    [(0, 8), (4, 8), (2, 4), (1, 2)]
        .into_iter()
        .flat_map(|(first, step)| (first..height).step_by(step))
        .collect()
}

/// Undoes the compression (LZW, codes of `bits` + 1 to 12 bits): `count` points at most.
fn unpacked(bits: u8, data: &[u8], count: usize) -> Option<Vec<u8>> {
    if !(1..=8).contains(&bits) {
        return None;
    }
    let clear = 1usize << bits;
    let end = clear + 1;
    // Each code: the code before its last point, that point, its first one and its length.
    let mut table: Vec<(u16, u8, u8, u16)> = Vec::with_capacity(4096);
    let reset = |table: &mut Vec<(u16, u8, u8, u16)>| {
        table.clear();
        table.extend((0..clear + 2).map(|code| (0, code as u8, code as u8, 1)));
    };
    reset(&mut table);
    let mut points: Vec<u8> = Vec::with_capacity(count);
    let mut size = u32::from(bits) + 1;
    let mut last: Option<usize> = None;
    let (mut held, mut holds) = (0u32, 0u32);
    let mut bytes = data.iter();
    while points.len() < count {
        while holds < size {
            let Some(&byte) = bytes.next() else { return Some(points) };
            held |= u32::from(byte) << holds;
            holds += 8;
        }
        let code = (held & ((1 << size) - 1)) as usize;
        held >>= size;
        holds -= size;
        if code == clear {
            reset(&mut table);
            size = u32::from(bits) + 1;
            last = None;
            continue;
        }
        if code == end {
            break;
        }
        // The code being made now is the one before, and its first point again.
        let known = code < table.len();
        let from = match last {
            _ if known => code,
            Some(last) if code == table.len() => last,
            _ => return Some(points),
        };
        let first = table[from].2;
        let start = points.len();
        let length = usize::from(table[from].3);
        points.resize(start + length, 0);
        let mut at = from;
        for point in points[start..].iter_mut().rev() {
            *point = table[at].1;
            at = usize::from(table[at].0);
        }
        if !known {
            points.push(first);
        }
        if let Some(last) = last
            && table.len() < 4096
        {
            let (_, _, start, length) = table[last];
            table.push((last as u16, first, start, length + 1));
            if table.len() == 1 << size && size < 12 {
                size += 1;
            }
        }
        last = Some(code);
    }
    points.truncate(count);
    Some(points)
}

/// What is left to read.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, left) = self.0.split_at_checked(count)?;
        self.0 = left;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|taken| taken[0])
    }

    fn number(&mut self) -> Option<usize> {
        self.take(2)
            .map(|taken| usize::from(u16::from_le_bytes([taken[0], taken[1]])))
    }

    /// Blocks of up to 255 bytes, ended by an empty one, put together.
    fn blocks(&mut self) -> Option<Vec<u8>> {
        let mut data = Vec::new();
        loop {
            let length = usize::from(self.byte()?);
            if length == 0 {
                return Some(data);
            }
            data.extend(self.take(length)?);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 40 × 20 points, black: a white square of 10 at the left, then a grey one drawn over it 5
    /// further (what is around it is transparent), then all white, interlaced.
    const MOVING: &[u8] = include_bytes!("testdata/moving.gif");

    fn point(frame: &Frame, x: usize, y: usize) -> u8 {
        frame.grey[y * frame.width + x]
    }

    #[test]
    fn each_picture_is_whole() {
        let frames = read(MOVING, 256).unwrap();
        assert_eq!(frames.iter().map(|frame| frame.ms).collect::<Vec<_>>(), [120, 80, 100]);
        assert!(frames.iter().all(|frame| (frame.width, frame.height) == (40, 20)));
        let row = |frame: &Frame| [2, 7, 12, 30].map(|x| point(frame, x, 8));
        assert_eq!(row(&frames[0]), [255, 255, 0, 0]);
        assert_eq!(row(&frames[1]), [255, 128, 128, 0]);
        let last = &frames[2];
        assert_eq!([point(last, 0, 0), point(last, 0, 19)], [255, 0]);
        assert!((0..20).all(|y| point(last, 39, y) == if y < 10 { 255 } else { 0 }));
    }

    #[test]
    fn its_colours_are_read_too() {
        let (colours, grey) = (read_colours(MOVING, 10).unwrap(), read(MOVING, 10).unwrap());
        assert_eq!(
            (colours.len(), colours[0].grey.len()),
            (grey.len(), 3 * grey[0].grey.len())
        );
        // White, then black.
        assert_eq!(colours[0].grey[3 * 20..][..3], [255; 3]);
        assert_eq!(colours[0].grey[3 * 29..][..3], [0; 3]);
        assert_eq!(read_colours(b"no", 10), None);
    }

    #[test]
    fn a_large_one_is_made_smaller() {
        let frames = read(MOVING, 10).unwrap();
        assert_eq!((frames[0].width, frames[0].height, frames[0].grey.len()), (10, 5, 50));
        assert_eq!([point(&frames[0], 0, 2), point(&frames[0], 9, 2)], [255, 0]);
    }

    #[test]
    fn what_is_not_a_gif_or_is_cut_short_does_no_harm() {
        assert_eq!(read(b"\x89PNG\r\n", 256), None);
        assert_eq!(read(b"", 256), None);
        let whole = read(MOVING, 256).unwrap();
        for length in 0..MOVING.len() {
            let some = read(&MOVING[..length], 256).unwrap_or_default();
            assert!(some.iter().zip(&whole).all(|(read, right)| read == right), "{length}");
            // One byte wrong: anything but a panic.
            let mut wrong = MOVING.to_vec();
            wrong[length] ^= 0xA5;
            let _ = read(&wrong, 256);
        }
    }
}
