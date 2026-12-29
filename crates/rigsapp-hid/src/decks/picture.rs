//! The pictures a deck shows, and the forms its models take them in: JPEG, BMP, PNG, RGB565.
//!
//! The JPEG writer is the baseline of ITU T.81 with its usual tables (annex K), one table of
//! quantisation for the three channels and no chroma subsampling: small coloured text stays
//! sharp. A picture of 96 × 96 pixels gives 2 to 8 KB.

use std::io::Write;
use std::sync::OnceLock;

use flate2::Compression;
use flate2::write::ZlibEncoder;

/// Upright, 3 bytes per pixel (red, green, blue), rows from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

/// How a model wants the pictures turned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    None,
    Half,
    /// A quarter turn, clockwise.
    Right,
    /// A quarter turn, counter-clockwise.
    Left,
    /// Rows become columns.
    Transposed,
}

impl Picture {
    pub fn plain(width: usize, height: usize, colour: [u8; 3]) -> Self {
        Self {
            width,
            height,
            rgb: colour.repeat(width * height),
        }
    }

    pub fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        let at = (y * self.width + x) * 3;
        [self.rgb[at], self.rgb[at + 1], self.rgb[at + 2]]
    }

    pub fn turned(&self, turn: Turn) -> Self {
        let (width, height) = match turn {
            Turn::None | Turn::Half => (self.width, self.height),
            Turn::Right | Turn::Left | Turn::Transposed => (self.height, self.width),
        };
        let mut rgb = Vec::with_capacity(self.rgb.len());
        for y in 0..height {
            for x in 0..width {
                let (from_x, from_y) = match turn {
                    Turn::None => (x, y),
                    Turn::Half => (width - 1 - x, height - 1 - y),
                    Turn::Right => (y, width - 1 - x),
                    Turn::Left => (height - 1 - y, x),
                    Turn::Transposed => (y, x),
                };
                rgb.extend(self.pixel(from_x, from_y));
            }
        }
        Self { width, height, rgb }
    }

    /// The same, smaller: each point is the mean of those it covers.
    pub fn shrunk(&self, width: usize, height: usize) -> Self {
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            let rows = y * self.height / height..((y + 1) * self.height).div_ceil(height);
            for x in 0..width {
                let columns = x * self.width / width..((x + 1) * self.width).div_ceil(width);
                let count = (rows.len() * columns.len()) as u32;
                let mut sum = [0u32; 3];
                for (from_x, from_y) in rows.clone().flat_map(|y| columns.clone().map(move |x| (x, y))) {
                    for (sum, value) in sum.iter_mut().zip(self.pixel(from_x, from_y)) {
                        *sum += u32::from(value);
                    }
                }
                rgb.extend(sum.map(|sum| ((sum + count / 2) / count) as u8));
            }
        }
        Self { width, height, rgb }
    }

    /// 24 bits per pixel, rows from the bottom, as the format has it.
    pub fn bmp(&self) -> Vec<u8> {
        const HEADER: usize = 54;
        /// 96 dots per inch, in dots per metre.
        const DENSITY: u32 = 0x0EC4;
        let row = (self.width * 3).next_multiple_of(4);
        let pixels = row * self.height;
        let mut bmp = Vec::with_capacity(HEADER + pixels);
        bmp.extend(b"BM");
        for value in [
            (HEADER + pixels) as u32,
            0,
            HEADER as u32,
            40,
            self.width as u32,
            self.height as u32,
        ] {
            bmp.extend(value.to_le_bytes());
        }
        bmp.extend([1, 0, 24, 0]);
        for value in [0, pixels as u32, DENSITY, DENSITY, 0, 0] {
            bmp.extend(value.to_le_bytes());
        }
        for y in (0..self.height).rev() {
            for x in 0..self.width {
                let [red, green, blue] = self.pixel(x, y);
                bmp.extend([blue, green, red]);
            }
            bmp.resize(HEADER + (self.height - y) * row, 0);
        }
        bmp
    }

    /// 5, 6 and 5 bits, the low byte first.
    pub fn rgb565(&self) -> Vec<u8> {
        self.rgb
            .chunks_exact(3)
            .flat_map(|pixel| {
                let [red, green, blue] = [0, 1, 2].map(|at| u16::from(pixel[at]));
                let value = (red >> 3) << 11 | (green >> 2) << 5 | (blue >> 3);
                value.to_le_bytes()
            })
            .collect()
    }

    pub fn png(&self) -> Vec<u8> {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut header = Vec::new();
        header.extend((self.width as u32).to_be_bytes());
        header.extend((self.height as u32).to_be_bytes());
        // 8 bits, true colour, not interlaced.
        header.extend([8, 2, 0, 0, 0]);
        chunk(&mut png, b"IHDR", &header);
        let mut packed = ZlibEncoder::new(Vec::new(), Compression::fast());
        for row in self.rgb.chunks_exact(self.width * 3) {
            // Each byte as its difference with the pixel on the left: flat areas become zeros.
            let mut line = vec![1];
            line.extend((0..row.len()).map(|at| row[at].wrapping_sub(if at < 3 { 0 } else { row[at - 3] })));
            // Writing into memory cannot fail.
            let _ = packed.write_all(&line);
        }
        chunk(&mut png, b"IDAT", &packed.finish().unwrap_or_default());
        chunk(&mut png, b"IEND", &[]);
        png
    }

    pub fn jpeg(&self) -> Vec<u8> {
        jpeg(self)
    }
}

fn chunk(png: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    png.extend((data.len() as u32).to_be_bytes());
    let from = png.len();
    png.extend(name);
    png.extend(data);
    let sum = crc32fast::hash(&png[from..]);
    png.extend(sum.to_be_bytes());
}

/// A ZIP archive of files kept as they are (the PNG inside are packed already).
pub fn zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut archive = Vec::new();
    let mut directory = Vec::new();
    for (name, data) in files {
        let mut common = Vec::new();
        // Version 2.0, no flag, stored, 1 January 1980.
        for value in [20u16, 0, 0, 0, 0x21] {
            common.extend(value.to_le_bytes());
        }
        common.extend(crc32fast::hash(data).to_le_bytes());
        common.extend((data.len() as u32).to_le_bytes().repeat(2));
        common.extend((name.len() as u16).to_le_bytes());
        common.extend([0, 0]);
        let at = archive.len() as u32;
        archive.extend(b"PK\x03\x04");
        archive.extend(&common);
        archive.extend(name.as_bytes());
        archive.extend(data);
        directory.extend(b"PK\x01\x02");
        directory.extend(20u16.to_le_bytes());
        directory.extend(&common);
        // No comment, first disk, no attributes.
        directory.extend([0; 10]);
        directory.extend(at.to_le_bytes());
        directory.extend(name.as_bytes());
    }
    let at = archive.len() as u32;
    let count = files.len() as u16;
    archive.extend(&directory);
    archive.extend(b"PK\x05\x06\0\0\0\0");
    archive.extend(count.to_le_bytes().repeat(2));
    archive.extend((directory.len() as u32).to_le_bytes());
    archive.extend(at.to_le_bytes());
    archive.extend([0, 0]);
    archive
}

/// The order the 64 values of a block are written in.
#[rustfmt::skip]
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21,
    28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61,
    54, 47, 55, 62, 63,
];

/// Table K.1, divided by 5 below: about quality 90.
#[rustfmt::skip]
const QUANT: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51,
    87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101,
    72, 92, 95, 98, 112, 100, 103, 99,
];

const DC_LENGTHS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_VALUES: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const AC_LENGTHS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7D];
/// The first values of table K.5; the rest follows a rule (`ac_values`).
const AC_FIRST: [u8; 37] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14,
    0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0, 0x24, 0x33, 0x62, 0x72, 0x82,
];

/// Each value (zeros before it, then its size in bits) once: the frequent ones, then the others
/// in order.
fn ac_values() -> Vec<u8> {
    let mut values = AC_FIRST.to_vec();
    let rest = (0..16u8).flat_map(|zeros| (1..=10u8).map(move |size| zeros << 4 | size));
    values.extend(rest.filter(|value| !AC_FIRST.contains(value)));
    values
}

struct Tables {
    quant: [u8; 64],
    ac_values: Vec<u8>,
    /// Code and length of each value.
    dc: [(u16, u8); 256],
    ac: [(u16, u8); 256],
    cosines: [[f32; 8]; 8],
}

fn codes(lengths: &[u8; 16], values: &[u8]) -> [(u16, u8); 256] {
    let mut table = [(0, 0); 256];
    let mut values = values.iter();
    let mut code = 0u16;
    for (length, &count) in (1u8..).zip(lengths) {
        for &value in values.by_ref().take(usize::from(count)) {
            table[usize::from(value)] = (code, length);
            code += 1;
        }
        code <<= 1;
    }
    table
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let ac_values = ac_values();
        Tables {
            quant: QUANT.map(|value| (value / 5).max(1)),
            dc: codes(&DC_LENGTHS, &DC_VALUES),
            ac: codes(&AC_LENGTHS, &ac_values),
            ac_values,
            cosines: std::array::from_fn(|frequency| {
                let scale = if frequency == 0 { 0.125f32.sqrt() } else { 0.5 };
                std::array::from_fn(|at| {
                    scale * ((2 * at + 1) as f32 * frequency as f32 * std::f32::consts::PI / 16.0).cos()
                })
            }),
        }
    })
}

/// The compressed bits: a byte 0xFF is followed by a 0, so that it is not taken for a marker.
struct Bits {
    out: Vec<u8>,
    held: u32,
    count: u8,
}

impl Bits {
    fn push(&mut self, value: u16, length: u8) {
        self.held = self.held << length | u32::from(value);
        self.count += length;
        while self.count >= 8 {
            self.count -= 8;
            let byte = (self.held >> self.count) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0);
            }
        }
    }

    /// A value in as few bits as it takes; a negative one as its complement.
    fn value(&mut self, value: i32, size: u8) {
        if size > 0 {
            let bits = if value < 0 { value - 1 } else { value };
            self.push((bits & ((1 << size) - 1)) as u16, size);
        }
    }
}

fn size(value: i32) -> u8 {
    (32 - value.unsigned_abs().leading_zeros()) as u8
}

fn jpeg(picture: &Picture) -> Vec<u8> {
    let tables = tables();
    let mut out = Vec::with_capacity(picture.rgb.len() / 8 + 700);
    // The JFIF header matters: some decks refuse a picture without it.
    out.extend(b"\xFF\xD8\xFF\xE0\x00\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    out.extend([0xFF, 0xDB, 0, 67, 0]);
    out.extend(ZIGZAG.map(|at| tables.quant[at]));
    out.extend([0xFF, 0xC0, 0, 17, 8]);
    out.extend((picture.height as u16).to_be_bytes());
    out.extend((picture.width as u16).to_be_bytes());
    out.extend([3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0]);
    for (class, lengths, values) in [
        (0x00, &DC_LENGTHS, &DC_VALUES[..]),
        (0x10, &AC_LENGTHS, &tables.ac_values[..]),
    ] {
        out.extend([0xFF, 0xC4, 0, (19 + values.len()) as u8, class]);
        out.extend(lengths);
        out.extend(values);
    }
    out.extend([0xFF, 0xDA, 0, 12, 3, 1, 0, 2, 0, 3, 0, 0, 63, 0]);
    let mut bits = Bits { out, held: 0, count: 0 };
    let mut previous = [0; 3];
    for top in (0..picture.height).step_by(8) {
        for left in (0..picture.width).step_by(8) {
            let samples: [[f32; 3]; 64] = std::array::from_fn(|at| {
                // Past the edge, the last pixel again.
                let x = (left + at % 8).min(picture.width - 1);
                let y = (top + at / 8).min(picture.height - 1);
                let [red, green, blue] = picture.pixel(x, y).map(f32::from);
                [
                    0.299 * red + 0.587 * green + 0.114 * blue - 128.0,
                    -0.168_736 * red - 0.331_264 * green + 0.5 * blue,
                    0.5 * red - 0.418_688 * green - 0.081_312 * blue,
                ]
            });
            let blocks: [[f32; 64]; 3] = std::array::from_fn(|channel| samples.map(|sample| sample[channel]));
            for (block, previous) in blocks.iter().zip(&mut previous) {
                write_block(&mut bits, tables, &frequencies(tables, block), previous);
            }
        }
    }
    // The last byte is completed with ones.
    bits.push(0x7F, 7);
    let mut out = bits.out;
    out.extend([0xFF, 0xD9]);
    out
}

fn frequencies(tables: &Tables, block: &[f32; 64]) -> [i32; 64] {
    // A block of one colour, most of a key: its average is all there is to know.
    if block.iter().all(|&value| value == block[0]) {
        let mut flat = [0; 64];
        flat[0] = (block[0] * 8.0 / f32::from(tables.quant[0])).round() as i32;
        return flat;
    }
    let mut rows = [0f32; 64];
    for (row, out) in block.chunks_exact(8).zip(rows.chunks_exact_mut(8)) {
        for (value, cosines) in out.iter_mut().zip(&tables.cosines) {
            *value = row.iter().zip(cosines).map(|(a, b)| a * b).sum();
        }
    }
    std::array::from_fn(|at| {
        let (vertical, horizontal) = (at / 8, at % 8);
        let sum: f32 = (0..8)
            .map(|y| rows[y * 8 + horizontal] * tables.cosines[vertical][y])
            .sum();
        (sum / f32::from(tables.quant[at])).round() as i32
    })
}

fn write_block(bits: &mut Bits, tables: &Tables, values: &[i32; 64], previous: &mut i32) {
    let change = values[0] - *previous;
    *previous = values[0];
    let length = size(change);
    let (code, code_length) = tables.dc[usize::from(length)];
    bits.push(code, code_length);
    bits.value(change, length);
    let mut zeros = 0;
    for &at in &ZIGZAG[1..] {
        let value = values[at];
        if value == 0 {
            zeros += 1;
            continue;
        }
        while zeros > 15 {
            let (code, code_length) = tables.ac[0xF0];
            bits.push(code, code_length);
            zeros -= 16;
        }
        // The table has no code for more than 10 bits; an 8-bit picture never needs them.
        let value = value.clamp(-1023, 1023);
        let length = size(value);
        let (code, code_length) = tables.ac[zeros << 4 | usize::from(length)];
        bits.push(code, code_length);
        bits.value(value, length);
        zeros = 0;
    }
    if zeros > 0 {
        let (code, code_length) = tables.ac[0];
        bits.push(code, code_length);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(width: usize, height: usize) -> Picture {
        Picture {
            width,
            height,
            rgb: (0..width * height).flat_map(|at| [at as u8, 0, 0]).collect(),
        }
    }

    fn reds(picture: &Picture) -> Vec<u8> {
        picture.rgb.iter().step_by(3).copied().collect()
    }

    #[test]
    fn pictures_turn_the_way_they_say() {
        // 0 1 2
        // 3 4 5
        let picture = numbered(3, 2);
        assert_eq!(reds(&picture.turned(Turn::Half)), [5, 4, 3, 2, 1, 0]);
        assert_eq!(reds(&picture.turned(Turn::Right)), [3, 0, 4, 1, 5, 2]);
        assert_eq!(reds(&picture.turned(Turn::Left)), [2, 5, 1, 4, 0, 3]);
        assert_eq!(reds(&picture.turned(Turn::Transposed)), [0, 3, 1, 4, 2, 5]);
        assert_eq!(picture.turned(Turn::Right).width, 2);
    }

    #[test]
    fn a_smaller_picture_keeps_its_colours() {
        let plain = Picture::plain(96, 96, [200, 30, 7]).shrunk(80, 80);
        assert_eq!(plain, Picture::plain(80, 80, [200, 30, 7]));
        let picture = numbered(4, 1).shrunk(2, 1);
        assert_eq!((picture.width, picture.height), (2, 1));
        assert_eq!(reds(&picture), [1, 3]);
    }

    #[test]
    fn a_bmp_has_its_rows_from_the_bottom_on_four_bytes() {
        let bmp = numbered(3, 2).bmp();
        assert_eq!(bmp.len(), 54 + 2 * 12);
        assert_eq!(&bmp[..6], [b'B', b'M', 78, 0, 0, 0]);
        assert_eq!(bmp[54..66], [0, 0, 3, 0, 0, 4, 0, 0, 5, 0, 0, 0]);
        assert_eq!(Picture::plain(72, 72, [0; 3]).bmp().len(), 54 + 72 * 72 * 3);
    }

    #[test]
    fn colours_take_sixteen_bits() {
        assert_eq!(Picture::plain(1, 1, [255, 0, 0]).rgb565(), [0x00, 0xF8]);
        assert_eq!(Picture::plain(1, 1, [0, 255, 0]).rgb565(), [0xE0, 0x07]);
        assert_eq!(Picture::plain(1, 1, [0, 0, 255]).rgb565(), [0x1F, 0x00]);
    }

    /// Read back by a decoder of our dependency tree, not by our own code.
    fn decoded(jpeg: &[u8]) -> image::RgbImage {
        image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
            .unwrap()
            .to_rgb8()
    }

    #[test]
    fn a_jpeg_is_read_back_as_it_was() {
        // Not a multiple of 8, with edges and every channel.
        let mut picture = Picture::plain(85, 60, [20, 22, 28]);
        for y in 0..60 {
            for x in 0..85 {
                let at = (y * 85 + x) * 3;
                if (20..40).contains(&x) && y > 10 {
                    picture.rgb[at..at + 3].copy_from_slice(&[176, 130, 247]);
                }
                if y > 40 {
                    picture.rgb[at] = (x * 3) as u8;
                }
            }
        }
        let jpeg = picture.jpeg();
        assert!(jpeg.len() < 4000, "{}", jpeg.len());
        let read = decoded(&jpeg);
        assert_eq!((read.width(), read.height()), (85, 60));
        let error: f64 = read
            .as_raw()
            .iter()
            .zip(&picture.rgb)
            .map(|(&a, &b)| (f64::from(a) - f64::from(b)).powi(2))
            .sum::<f64>()
            / picture.rgb.len() as f64;
        assert!(error < 12.0, "mean square error {error}");
    }

    #[test]
    fn the_hardest_jpeg_holds_too() {
        // Black and white dots: the largest values there are.
        let mut picture = Picture::plain(64, 64, [0; 3]);
        for at in 0..64 * 64 {
            if (at + at / 64) % 2 == 0 {
                picture.rgb[at * 3..at * 3 + 3].copy_from_slice(&[255; 3]);
            }
        }
        let read = decoded(&picture.jpeg());
        assert!(read.get_pixel(0, 0)[0] > 240 && read.get_pixel(1, 0)[0] < 15);
    }

    #[test]
    fn a_png_is_read_back_exactly() {
        let picture = numbered(30, 20);
        let read = image::load_from_memory_with_format(&picture.png(), image::ImageFormat::Png)
            .unwrap()
            .to_rgb8();
        assert_eq!(read.as_raw(), &picture.rgb);
    }

    #[test]
    fn an_archive_names_and_places_its_files() {
        let zip = zip(&[("a.txt".to_owned(), b"one".to_vec()), ("b/c".to_owned(), vec![0; 10])]);
        assert_eq!(&zip[..4], b"PK\x03\x04");
        assert_eq!(&zip[30..38], b"a.txtone");
        let end = &zip[zip.len() - 22..];
        assert_eq!((&end[..4], end[8], end[10]), (&b"PK\x05\x06"[..], 2, 2));
        let directory = u32::from_le_bytes(end[16..20].try_into().unwrap()) as usize;
        assert_eq!(&zip[directory..directory + 4], b"PK\x01\x02");
        let second = u32::from_le_bytes(zip[directory + 46 + 5 + 42..][..4].try_into().unwrap()) as usize;
        assert_eq!(&zip[second..second + 4], b"PK\x03\x04");
    }
}
