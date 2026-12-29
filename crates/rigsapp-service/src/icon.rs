/// Rigsapp's square and its thin edge, which keeps it visible on a dark taskbar (straight RGB).
const GRAPHITE: [u8; 3] = [0x1B, 0x1D, 0x1F];
const EDGE: [u8; 3] = [0x3B, 0x3E, 0x41];
const EDGE_WIDTH: f32 = 0.2;
/// The sliders: the handle, the track up to it, and the rest of the track.
const HANDLE: [u8; 3] = [0xEF, 0xF0, 0xF2];
const VIOLET: [u8; 3] = [0xB0, 0x82, 0xF7];
const TRACK: [u8; 3] = [0x6A, 0x6D, 0x70];
/// The square of a battery that needs nothing.
const ACCENT: [u8; 3] = [0x5B, 0x4B, 0xE0];
/// A device asleep, and the empty bars of a battery.
const OFF: [u8; 3] = [0x80, 0x80, 0x88];
const GLYPH: [u8; 3] = [0xFF, 0xFF, 0xFF];
/// The dot of a problem, and a low battery.
const PROBLEM: [u8; 3] = [0xF5, 0x8A, 0x07];
/// The glyph on orange: white would not stand out enough.
const DARK_GLYPH: [u8; 3] = [0x1E, 0x1E, 0x1E];
const CRITICAL: [u8; 3] = [0xD9, 0x2D, 0x20];
const CHARGING: [u8; 3] = [0x2F, 0x9E, 0x44];
/// The dot, and the transparent ring that sets it apart from the square.
const DOT_CENTRE: (f32, f32) = (12.25, 12.25);
const DOT_RADIUS: f32 = 3.25;
const RING_RADIUS: f32 = 4.25;
/// Samples per pixel along each axis.
const SUBSAMPLES: u32 = 4;

/// What the icon shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    /// The orange dot.
    pub problem: bool,
}

/// What a battery icon shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryLook {
    pub shows: Shows,
    pub tone: Tone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shows {
    /// The percentage: two digits, one below 10, a full battery at 100.
    Percent(u8),
    /// A battery with 1 to 4 bars: a device that only tells a rough level.
    Bars(u8),
    /// A question mark: not read yet.
    Unknown,
}

/// The colour of a battery icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Low,
    Critical,
    Charging,
    /// Asleep, switched off or out of range: what it said last.
    Asleep,
}

impl Tone {
    /// The square's colour, and the glyph's.
    fn colours(self) -> ([u8; 3], [u8; 3]) {
        match self {
            Self::Normal => (ACCENT, GLYPH),
            Self::Low => (PROBLEM, DARK_GLYPH),
            Self::Critical => (CRITICAL, GLYPH),
            Self::Charging => (CHARGING, GLYPH),
            Self::Asleep => (OFF, GLYPH),
        }
    }
}

/// The 3 × 5 dot font: digits 0 to 9, then `?`. One row per byte, top first; bit 2 is the
/// left dot.
const FONT: [[u8; 5]; 11] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b001, 0b001, 0b001],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
    [0b111, 0b001, 0b011, 0b000, 0b010],
];
const QUESTION_MARK: usize = 10;
/// Where the characters stand on the grid: their top, and the left of each.
const TEXT_TOP: f32 = 3.0;
const TWO_DIGITS: [f32; 2] = [1.0, 9.0];
const ONE_CHARACTER: f32 = 5.0;

/// A square image, rows from top to bottom, 4 bytes per pixel (straight, not premultiplied,
/// alpha).
pub struct Image {
    pub size: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    /// Pixel at (`x`, `y`) as `[r, g, b, a]`.
    #[cfg(test)]
    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * self.size + x) * 4) as usize;
        [self.rgba[at], self.rgba[at + 1], self.rgba[at + 2], self.rgba[at + 3]]
    }

    /// Pixels as Windows bitmaps store them: blue, green, red, alpha.
    pub fn bgra(&self) -> Vec<u8> {
        self.rgba
            .chunks_exact(4)
            .flat_map(|p| [p[2], p[1], p[0], p[3]])
            .collect()
    }

    /// The monochrome AND mask that every Windows icon carries: 1 bit per pixel, 1 = fully
    /// transparent, each row padded to 16 bits. (With an alpha channel Windows mostly uses
    /// the alpha, but the mask must still be right.)
    pub fn and_mask(&self) -> Vec<u8> {
        let row_bytes = self.size.div_ceil(16) as usize * 2;
        let mut mask = vec![0; row_bytes * self.size as usize];
        for y in 0..self.size as usize {
            for x in 0..self.size as usize {
                if self.rgba[(y * self.size as usize + x) * 4 + 3] == 0 {
                    mask[y * row_bytes + x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        mask
    }
}

/// Draws the Rigsapp icon, `size` pixels wide and high.
pub fn rigsapp(size: u32, look: Look) -> Image {
    render(size, |x, y| sample(x, y, look))
}

/// Draws a battery icon, `size` pixels wide and high.
pub fn battery(size: u32, look: BatteryLook) -> Image {
    let (background, glyph) = look.tone.colours();
    render(size, |x, y| {
        if !in_background(x, y) {
            None
        } else if in_battery_glyph(x, y, look.shows) {
            Some(glyph)
        } else {
            Some(background)
        }
    })
}

/// Draws `size` × `size` pixels from `sample`, which gives the colour at a point of the
/// 16-unit grid (`None`: transparent).
fn render(size: u32, sample: impl Fn(f32, f32) -> Option<[u8; 3]>) -> Image {
    let size = size.max(1);
    let scale = 16.0 / size as f32; // pixels → design units
    let step = 1.0 / SUBSAMPLES as f32;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            // Sum of the colours of the covered samples, and their count.
            let (mut sum, mut covered) = ([0u32; 3], 0u32);
            for sy in 0..SUBSAMPLES {
                for sx in 0..SUBSAMPLES {
                    let x = (px as f32 + (sx as f32 + 0.5) * step) * scale;
                    let y = (py as f32 + (sy as f32 + 0.5) * step) * scale;
                    if let Some(colour) = sample(x, y) {
                        covered += 1;
                        for (total, channel) in sum.iter_mut().zip(colour) {
                            *total += u32::from(channel);
                        }
                    }
                }
            }
            rgba.extend(shade(sum, covered));
        }
    }
    Image { size, rgba }
}

/// The colour at (`x`, `y`) on the 16-unit grid, or `None` where it is transparent.
fn sample(x: f32, y: f32, look: Look) -> Option<[u8; 3]> {
    if look.problem {
        let from_dot = distance(x, y, DOT_CENTRE.0, DOT_CENTRE.1);
        if from_dot <= DOT_RADIUS {
            return Some(PROBLEM);
        }
        if from_dot <= RING_RADIUS {
            return None;
        }
    }
    let from_edge = background_distance(x, y);
    if from_edge > 0.0 {
        None
    } else if let Some(colour) = slider(x, y) {
        Some(colour)
    } else if from_edge > -EDGE_WIDTH {
        Some(EDGE)
    } else {
        Some(GRAPHITE)
    }
}

/// Average colour of the covered samples, and coverage as alpha.
fn shade(sum: [u32; 3], covered: u32) -> [u8; 4] {
    if covered == 0 {
        return [0; 4];
    }
    let samples = SUBSAMPLES * SUBSAMPLES;
    // An average of u8 values fits in a u8.
    let mix = |total: u32| ((total + covered / 2) / covered) as u8;
    let alpha = ((255 * covered + samples / 2) / samples) as u8;
    [mix(sum[0]), mix(sum[1]), mix(sum[2]), alpha]
}

/// The square of the battery icons, on the 16-unit grid. Their look is settled: keep it as it is.
fn in_background(x: f32, y: f32) -> bool {
    rounded_rect_distance(x, y, (0.5, 0.5, 15.5, 15.5), 3.5) <= 0.0
}

/// Rigsapp's own square: negative inside.
fn background_distance(x: f32, y: f32) -> f32 {
    rounded_rect_distance(x, y, (0.5, 0.5, 15.5, 15.5), 3.0)
}

/// The colour of the two sliders, `None` beside them. Whole pixels at 16 px.
fn slider(x: f32, y: f32) -> Option<[u8; 3]> {
    // The top of each handle (the track is 2 units below), and its left.
    for (top, left) in [(3.0, 9.0), (8.0, 5.0)] {
        if rounded_rect_distance(x, y, (left, top, left + 2.0, top + 5.0), 0.5) <= 0.0 {
            return Some(HANDLE);
        }
        if (3.0..13.0).contains(&x) && (top + 2.0..top + 3.0).contains(&y) {
            return Some(if x < left + 1.0 { VIOLET } else { TRACK });
        }
    }
    None
}

fn in_battery_glyph(x: f32, y: f32, shows: Shows) -> bool {
    match shows {
        Shows::Percent(percent) if percent >= 100 => in_battery(x, y, 4),
        Shows::Percent(percent) if percent >= 10 => {
            let digits = [usize::from(percent / 10), usize::from(percent % 10)];
            TWO_DIGITS
                .iter()
                .zip(digits)
                .any(|(&left, digit)| in_character(x, y, left, digit))
        }
        Shows::Percent(percent) => in_character(x, y, ONE_CHARACTER, usize::from(percent)),
        Shows::Bars(bars) => in_battery(x, y, bars.clamp(1, 4)),
        Shows::Unknown => in_character(x, y, ONE_CHARACTER, QUESTION_MARK),
    }
}

/// A character of [`FONT`] whose left edge is at `left`.
fn in_character(x: f32, y: f32, left: f32, character: usize) -> bool {
    let (column, row) = ((x - left) / 2.0, (y - TEXT_TOP) / 2.0);
    if !(0.0..3.0).contains(&column) || !(0.0..5.0).contains(&row) {
        return false;
    }
    // In range, checked above: the casts only drop the fraction.
    FONT[character][row as usize] & (0b100 >> column as u32) != 0
}

/// A battery lying down, its terminal on the right, with `bars` bars of 1 unit (whole pixels
/// at 16 px) out of 4.
fn in_battery(x: f32, y: f32, bars: u8) -> bool {
    let within = |(left, top, right, bottom): (f32, f32, f32, f32)| x >= left && x < right && y >= top && y < bottom;
    let outline = within((2.0, 4.0, 13.0, 12.0)) && !within((3.0, 5.0, 12.0, 11.0));
    let terminal = within((13.0, 6.0, 14.0, 10.0));
    let bar = (0..bars).any(|bar| {
        let left = 4.0 + 2.0 * f32::from(bar);
        within((left, 6.0, left + 1.0, 10.0))
    });
    outline || terminal || bar
}

/// Signed distance to a rectangle (`left`, `top`, `right`, `bottom`) with rounded corners:
/// negative inside.
fn rounded_rect_distance(x: f32, y: f32, (left, top, right, bottom): (f32, f32, f32, f32), radius: f32) -> f32 {
    let half_width = (right - left) / 2.0 - radius;
    let half_height = (bottom - top) / 2.0 - radius;
    let dx = (x - (left + right) / 2.0).abs() - half_width;
    let dy = (y - (top + bottom) / 2.0).abs() - half_height;
    let outside = dx.max(0.0).hypot(dy.max(0.0));
    let inside = dx.max(dy).min(0.0);
    outside + inside - radius
}

fn distance(x: f32, y: f32, to_x: f32, to_y: f32) -> f32 {
    (x - to_x).hypot(y - to_y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: Look = Look { problem: false };

    #[test]
    fn draws_at_every_tray_size() {
        for size in [16, 20, 24, 32, 40, 48] {
            let image = rigsapp(size, ON);
            assert_eq!(image.size, size);
            assert_eq!(image.rgba.len(), (size * size * 4) as usize);
            let last = size - 1;
            for (x, y) in [(0, 0), (last, 0), (0, last), (last, last)] {
                assert_eq!(image.pixel(x, y)[3], 0, "corner ({x}, {y}) at {size} px is transparent");
            }
            // Beside the sliders, on a handle, and on the track before and after it.
            let at = |x: u32, y: u32| image.pixel(size * x / 32, size * y / 32);
            assert_eq!(at(5, 16), opaque(GRAPHITE), "square at {size} px");
            assert_eq!(at(20, 8), opaque(HANDLE), "handle at {size} px");
            // Between two pixels at some sizes: compared with the square only.
            assert_ne!(at(10, 11), opaque(GRAPHITE), "track before the handle at {size} px");
            assert_ne!(at(24, 11), opaque(GRAPHITE), "track after the handle at {size} px");
        }
    }

    #[test]
    fn edges_are_anti_aliased() {
        let image = rigsapp(16, ON);
        let partly_covered = image.rgba.chunks_exact(4).filter(|p| p[3] > 0 && p[3] < 255).count();
        assert!(partly_covered > 0, "the rounded corners are smoothed");
    }

    #[test]
    fn converts_to_windows_layouts() {
        let image = rigsapp(20, ON);
        let bgra = image.bgra();
        assert_eq!(bgra.len(), image.rgba.len());
        let edge = ((10 * 20 + 2) * 4) as usize;
        assert_eq!(&bgra[edge..edge + 4], &[GRAPHITE[2], GRAPHITE[1], GRAPHITE[0], 255]);

        // 20 pixels per row → 32 bits (4 bytes) per mask row.
        let mask = image.and_mask();
        assert_eq!(mask.len(), 4 * 20);
        assert_eq!(mask[0] & 0x80, 0x80, "the top-left corner is transparent");
        assert_eq!(mask[10 * 4] & 0x20, 0, "pixel (2, 10) is opaque");
        assert_eq!(mask[3], 0, "the row padding stays at zero");
    }

    fn battery_icon(shows: Shows, tone: Tone) -> Image {
        battery(16, BatteryLook { shows, tone })
    }

    const WHITE: [u8; 4] = [255, 255, 255, 255];

    fn opaque(colour: [u8; 3]) -> [u8; 4] {
        [colour[0], colour[1], colour[2], 255]
    }

    #[test]
    fn batteries_show_their_percentage() {
        // 87: an 8 from x = 1, a 7 from x = 9, rows from y = 3, each dot 2 pixels at 16 px.
        let icon = battery_icon(Shows::Percent(87), Tone::Normal);
        assert_eq!(icon.pixel(1, 3), WHITE, "the 8's top left dot");
        assert_eq!(icon.pixel(3, 5), opaque(ACCENT), "the hole in the 8");
        assert_eq!(icon.pixel(9, 3), WHITE, "the 7's top bar");
        assert_eq!(icon.pixel(9, 7), opaque(ACCENT), "the 7 has nothing on its left below");
        assert_eq!(icon.pixel(13, 11), WHITE, "the 7's foot");
        // 4: one digit, centred.
        let icon = battery_icon(Shows::Percent(4), Tone::Critical);
        assert_eq!(icon.pixel(5, 3), WHITE);
        assert_eq!(icon.pixel(7, 3), opaque(CRITICAL), "a 4 is open at the top");
        assert_eq!(
            icon.pixel(1, 7),
            opaque(CRITICAL),
            "nothing where a second digit would be"
        );
        // Low: dark digits on orange.
        let icon = battery_icon(Shows::Percent(12), Tone::Low);
        assert_eq!(icon.pixel(11, 3), opaque(DARK_GLYPH));
        assert_eq!(icon.pixel(2, 8), opaque(PROBLEM));
    }

    #[test]
    fn batteries_show_bars_a_question_mark_and_their_tone() {
        let full = battery_icon(Shows::Percent(100), Tone::Charging);
        assert_eq!(full.pixel(2, 4), WHITE, "the outline");
        assert_eq!(full.pixel(3, 5), opaque(CHARGING), "inside the outline");
        assert_eq!(full.pixel(13, 7), WHITE, "the terminal");
        for bar in [4, 6, 8, 10] {
            assert_eq!(full.pixel(bar, 7), WHITE, "bar at {bar}");
            assert_eq!(full.pixel(bar + 1, 7), opaque(CHARGING), "gap after {bar}");
        }
        let one_bar = battery_icon(Shows::Bars(1), Tone::Asleep);
        assert_eq!(one_bar.pixel(4, 7), WHITE);
        assert_eq!(one_bar.pixel(6, 7), opaque(OFF), "1 bar of 4");
        let unknown = battery_icon(Shows::Unknown, Tone::Normal);
        assert_eq!(unknown.pixel(5, 3), WHITE, "the question mark's top");
        assert_eq!(unknown.pixel(7, 10), opaque(ACCENT), "between its curve and its dot");
        assert_eq!(unknown.pixel(7, 12), WHITE, "its dot");
        for size in [16, 20, 24, 32, 40, 48] {
            let icon = battery(
                size,
                BatteryLook {
                    shows: Shows::Percent(55),
                    tone: Tone::Normal,
                },
            );
            assert_eq!(icon.rgba.len(), (size * size * 4) as usize);
            assert_eq!(icon.pixel(0, 0)[3], 0, "transparent corner at {size} px");
        }
    }

    #[test]
    fn shows_problems() {
        let icon = rigsapp(16, ON);
        assert_eq!(icon.pixel(2, 8), opaque(GRAPHITE));
        assert_eq!(icon.pixel(4, 5), opaque(VIOLET));
        assert_eq!(icon.pixel(9, 5), opaque(HANDLE));
        assert_eq!(icon.pixel(12, 5), opaque(TRACK));
        assert_eq!(icon.pixel(8, 12)[3], 255);

        let problem = rigsapp(16, Look { problem: true });
        assert_eq!(
            problem.pixel(12, 12),
            [PROBLEM[0], PROBLEM[1], PROBLEM[2], 255],
            "the dot"
        );
        assert_eq!(problem.pixel(8, 12)[3], 0, "the ring around the dot is transparent");
        assert_eq!(problem.pixel(2, 8), opaque(GRAPHITE), "the rest is unchanged");
    }
}
