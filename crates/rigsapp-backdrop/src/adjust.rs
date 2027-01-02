//! What Rigsapp does to a webcam's picture where the camera has no setting for it: zoom,
//! framing (by hand, or following the person), mirror, upside down, tint, vibrance, shadows.
//! It works on the pictures, so on any webcam; it costs some processor time while filming.

use crate::compose::{Backdrop, Frame};

/// One thing to adjust. All are whole numbers; 0 or 1 for those that are on or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adjustment {
    /// In percent.
    Zoom,
    /// Where the zoomed picture looks: -100 and 100 are the edges, 0 the middle. Positive is
    /// right as one sees oneself in the preview, and up.
    Across,
    Up,
    /// Zooms and moves by itself to keep the person in the middle.
    Follow,
    Mirror,
    /// For a webcam fixed head down: turned half around.
    UpsideDown,
    /// From green to magenta.
    Tint,
    /// Colours made stronger, the dull ones most.
    Vibrance,
    Shadows,
    /// The outline of the person is cut sharp, instead of soft.
    Sharp,
}

impl Adjustment {
    pub const ALL: [Self; 10] = [
        Self::Zoom,
        Self::Across,
        Self::Up,
        Self::Follow,
        Self::Mirror,
        Self::UpsideDown,
        Self::Tint,
        Self::Vibrance,
        Self::Shadows,
        Self::Sharp,
    ];

    /// Its name for the files, the CLI and the window; never one of the camera's own settings.
    pub fn id(self) -> &'static str {
        match self {
            Self::Zoom => "software-zoom",
            Self::Across => "software-pan",
            Self::Up => "software-tilt",
            Self::Follow => "auto-framing",
            Self::Mirror => "mirror",
            Self::UpsideDown => "upside-down",
            Self::Tint => "tint",
            Self::Vibrance => "vibrance",
            Self::Shadows => "shadows",
            Self::Sharp => "sharp-outline",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|adjustment| adjustment.id() == id)
    }

    /// Minimum, maximum, and the value that changes nothing.
    pub fn range(self) -> (i32, i32, i32) {
        match self {
            Self::Zoom => (100, 400, 100),
            Self::Follow | Self::Mirror | Self::UpsideDown | Self::Sharp => (0, 1, 0),
            Self::Across | Self::Up | Self::Tint | Self::Vibrance | Self::Shadows => (-100, 100, 0),
        }
    }
}

/// A value for each [`Adjustment`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Adjust([i32; Adjustment::ALL.len()]);

impl Default for Adjust {
    fn default() -> Self {
        Self(Adjustment::ALL.map(|adjustment| adjustment.range().2))
    }
}

impl Adjust {
    pub fn get(&self, adjustment: Adjustment) -> i32 {
        self.0[adjustment as usize]
    }

    /// Brought into its range.
    pub fn set(&mut self, adjustment: Adjustment, value: i32) {
        let (min, max, _) = adjustment.range();
        self.0[adjustment as usize] = value.clamp(min, max);
    }

    /// Those that change something, by name.
    pub fn changes(&self) -> impl Iterator<Item = (&'static str, i32)> + '_ {
        Adjustment::ALL
            .into_iter()
            .filter(|adjustment| self.get(*adjustment) != adjustment.range().2)
            .map(|adjustment| (adjustment.id(), self.get(adjustment)))
    }

    /// Whether the picture comes out as it came in.
    pub fn is_neutral(&self) -> bool {
        let zoomed = self.on(Adjustment::Follow) || self.get(Adjustment::Zoom) != 100;
        // Where to look says nothing of a whole picture, nor an outline without a background.
        self.changes().all(|(id, _)| {
            id == Adjustment::Sharp.id() || (!zoomed && (id == Adjustment::Across.id() || id == Adjustment::Up.id()))
        })
    }

    fn on(&self, adjustment: Adjustment) -> bool {
        self.get(adjustment) != 0
    }

    /// `name value` by line; what changes nothing is left out.
    pub(crate) fn text(&self) -> String {
        self.changes().map(|(id, value)| format!("{id} {value}\n")).collect()
    }

    /// Lines that make no sense, or that a newer Rigsapp wrote, are passed over.
    pub(crate) fn parse(text: &str) -> Self {
        let mut adjust = Self::default();
        for line in text.lines() {
            if let Some((id, value)) = line.split_once(' ')
                && let (Some(adjustment), Ok(value)) = (Adjustment::from_id(id), value.trim().parse())
            {
                adjust.set(adjustment, value);
            }
        }
        adjust
    }
}

/// The part of the picture shown: its middle, and its size (1: whole), from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
struct View {
    x: f32,
    y: f32,
    size: f32,
}

impl View {
    const WHOLE: Self = Self {
        x: 0.5,
        y: 0.5,
        size: 1.0,
    };

    /// Kept inside the picture.
    fn inside(self) -> Self {
        let size = self.size.clamp(0.25, 1.0);
        let half = size / 2.0;
        Self {
            x: self.x.clamp(half, 1.0 - half),
            y: self.y.clamp(half, 1.0 - half),
            size,
        }
    }

    fn by_hand(adjust: &Adjust) -> Self {
        let size = 100.0 / adjust.get(Adjustment::Zoom) as f32;
        let room = (1.0 - size) / 2.0;
        // The preview shows the picture as a mirror does.
        let right = if adjust.on(Adjustment::Mirror) { 1.0 } else { -1.0 };
        Self {
            x: 0.5 + right * room * adjust.get(Adjustment::Across) as f32 / 100.0,
            y: 0.5 - room * adjust.get(Adjustment::Up) as f32 / 100.0,
            size,
        }
        .inside()
    }

    /// Head and shoulders, with some air above.
    fn around(person: &Person) -> Self {
        let size = ((person.bottom - person.top) * 1.25)
            .max(person.width * 1.1)
            .clamp(0.4, 1.0);
        Self {
            x: person.head,
            y: person.top + size * 0.36,
            size,
        }
        .inside()
    }

    fn far_from(self, other: Self) -> bool {
        (self.x - other.x).abs() > 0.04 || (self.y - other.y).abs() > 0.05 || (self.size - other.size).abs() > 0.08
    }
}

/// Where the person is, from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Person {
    pub top: f32,
    pub bottom: f32,
    pub width: f32,
    /// The middle of the head, across.
    pub head: f32,
}

impl Person {
    /// From how surely each point of a small picture belongs to someone.
    pub(crate) fn find(sure: &[f32], width: usize) -> Option<Self> {
        let height = sure.len() / width.max(1);
        let is = |x: usize, y: usize| sure[y * width + x] > 0.6;
        let across = |y: usize| (0..width).filter(move |x| is(*x, y));
        // A few points here and there are no one.
        let least = (width / 24).max(2);
        let mut lines = (0..height).filter(|y| across(*y).count() >= least);
        let top = lines.next()?;
        let bottom = lines.next_back()? + 1;
        let (tall, wide) = (height as f32, width as f32);
        if ((bottom - top) as f32) < tall * 0.12 {
            return None;
        }
        let neck = top + (bottom - top).div_ceil(3);
        let (sum, count) = (top..neck)
            .flat_map(across)
            .fold((0.0, 0.0), |(sum, count), x| (sum + x as f32 + 0.5, count + 1.0));
        let columns = (top..bottom).flat_map(across);
        let (left, right) = columns.fold((width, 0), |(left, right), x| (left.min(x), right.max(x + 1)));
        Some(Self {
            top: top as f32 / tall,
            bottom: bottom as f32 / tall,
            width: right.saturating_sub(left) as f32 / wide,
            head: sum / f32::max(count, 1.0) / wide,
        })
    }
}

/// Looks for the person once in so many pictures: people move slowly, the search is what costs.
const SEARCH: u32 = 5;
/// After so many searches that find no one, the whole picture again.
const ALONE: u32 = 20;
/// How much of the way left is made at each picture.
const PACE: f32 = 0.07;

/// Follows the person from a picture to the next.
struct Follower {
    finder: Backdrop,
    pictures: u32,
    alone: u32,
    wanted: View,
    now: View,
}

impl Follower {
    fn new() -> Self {
        Self {
            finder: Backdrop::new(),
            pictures: 0,
            alone: 0,
            wanted: View::WHOLE,
            now: View::WHOLE,
        }
    }

    fn view(&mut self, frame: &Frame) -> View {
        if self.pictures.is_multiple_of(SEARCH) {
            let person = self.finder.person(frame);
            self.found(person);
        }
        self.pictures = self.pictures.wrapping_add(1);
        let towards = |now: f32, wanted: f32| now + (wanted - now) * PACE;
        self.now = View {
            x: towards(self.now.x, self.wanted.x),
            y: towards(self.now.y, self.wanted.y),
            size: towards(self.now.size, self.wanted.size),
        }
        .inside();
        self.now
    }

    /// Small moves are let go: a picture that never rests is worse than one a little off.
    fn found(&mut self, person: Option<Person>) {
        match person {
            Some(person) => {
                self.alone = 0;
                let view = View::around(&person);
                if view.far_from(self.wanted) {
                    self.wanted = view;
                }
            }
            None => {
                self.alone = self.alone.saturating_add(1);
                if self.alone >= ALONE {
                    self.wanted = View::WHOLE;
                }
            }
        }
    }
}

/// The colours that come out for each that comes in.
struct Colours {
    /// Tint, vibrance, shadows.
    of: [i32; 3],
    luma: Option<Box<[u8; 256]>>,
    /// By U, then V.
    chroma: Option<Vec<[u8; 2]>>,
}

impl Colours {
    fn new(of: [i32; 3]) -> Self {
        let [tint, vibrance, shadows] = of.map(|value| value as f32 / 100.0);
        let luma = (shadows != 0.0).then(|| {
            // Black and white stay where they are.
            let power = (-shadows * 0.75).exp2();
            Box::new(std::array::from_fn(|y| {
                let light = ((y as f32 - 16.0) / 219.0).clamp(0.0, 1.0);
                (16.5 + 219.0 * light.powf(power)) as u8
            }))
        });
        let chroma = (tint != 0.0 || vibrance != 0.0).then(|| {
            (0..256 * 256)
                .map(|at| {
                    let colour = [(at / 256) as f32 - 128.0, (at % 256) as f32 - 128.0];
                    let strong = (colour[0].hypot(colour[1]) / 112.0).min(1.0);
                    let gain = if vibrance > 0.0 {
                        1.0 + vibrance * (1.0 - strong)
                    } else {
                        1.0 + vibrance * 0.8
                    };
                    colour.map(|value| (128.5 + value * gain + tint * 14.0).clamp(0.0, 255.0) as u8)
                })
                .collect()
        });
        Self { of, luma, chroma }
    }

    fn apply(&self, frame: &mut Frame) {
        let width = frame.width;
        if let Some(table) = &self.luma {
            for line in frame.luma.chunks_mut(frame.stride).take(frame.height) {
                for value in &mut line[..width] {
                    *value = table[usize::from(*value)];
                }
            }
        }
        if let Some(table) = &self.chroma {
            for line in frame.chroma.chunks_mut(frame.stride).take(frame.height / 2) {
                for pair in line[..width].chunks_exact_mut(2) {
                    pair.copy_from_slice(&table[usize::from(pair[0]) * 256 + usize::from(pair[1])]);
                }
            }
        }
    }
}

/// Adjusts one picture after another.
#[derive(Default)]
pub(crate) struct Lens {
    follower: Option<Box<Follower>>,
    colours: Option<Colours>,
    copy: Vec<u8>,
    line: Vec<u16>,
}

impl Lens {
    pub(crate) fn apply(&mut self, frame: &mut Frame, adjust: &Adjust) {
        if adjust.on(Adjustment::UpsideDown) {
            turn(frame);
        }
        let view = if adjust.on(Adjustment::Follow) {
            self.follower
                .get_or_insert_with(|| Box::new(Follower::new()))
                .view(frame)
        } else {
            self.follower = None;
            View::by_hand(adjust)
        };
        let mirror = adjust.on(Adjustment::Mirror);
        if mirror || view.size < 0.999 {
            self.show(frame, view, mirror);
        }
        let of = [Adjustment::Tint, Adjustment::Vibrance, Adjustment::Shadows].map(|one| adjust.get(one));
        if self.colours.as_ref().is_none_or(|colours| colours.of != of) {
            self.colours = Some(Colours::new(of));
        }
        if let Some(colours) = &self.colours {
            colours.apply(frame);
        }
    }

    /// Fills the picture with a part of itself.
    fn show(&mut self, frame: &mut Frame, view: View, mirror: bool) {
        let (width, height, stride) = (frame.width, frame.height, frame.stride);
        for (plane, columns, lines, channels) in [
            (&mut *frame.luma, width, height, 1),
            (&mut *frame.chroma, width / 2, height / 2, 2),
        ] {
            self.copy.clear();
            for line in plane.chunks(stride).take(lines) {
                self.copy.extend(&line[..width]);
            }
            let across: Vec<_> = (0..columns)
                .map(|x| if mirror { columns - 1 - x } else { x })
                .map(|x| place(x, columns, view.x, view.size))
                .collect();
            for (y, out) in plane.chunks_mut(stride).take(lines).enumerate() {
                let (top, down) = place(y, lines, view.y, view.size);
                let one = &self.copy[top * width..][..width];
                let two = &self.copy[(top + 1).min(lines - 1) * width..][..width];
                self.line.clear();
                self.line.extend(
                    one.iter()
                        .zip(two)
                        .map(|(one, two)| blend(u16::from(*one), u16::from(*two), down)),
                );
                for (point, (left, along)) in out[..width].chunks_exact_mut(channels).zip(&across) {
                    let next = (left + 1).min(columns - 1);
                    for (channel, value) in point.iter_mut().enumerate() {
                        let one = u32::from(self.line[left * channels + channel]);
                        let two = u32::from(self.line[next * channels + channel]);
                        let along = u32::from(*along);
                        *value = ((one * (256 - along) + two * along + 0x8000) >> 16) as u8;
                    }
                }
            }
        }
    }
}

/// 256 times the mean of two bytes, `part` 256ths of the second.
fn blend(one: u16, two: u16, part: u16) -> u16 {
    one * (256 - part) + two * part
}

/// Which source point an output point takes, and how much (in 256ths) of the next one.
fn place(at: usize, count: usize, middle: f32, size: f32) -> (usize, u16) {
    let count = count as f32;
    let from = ((middle - size / 2.0) * count + (at as f32 + 0.5) * size - 0.5).clamp(0.0, count - 1.0);
    // Rounded to a 256th first: the whole picture falls on whole points.
    let from = (from * 256.0).round() as usize;
    (from / 256, (from % 256) as u16)
}

/// Half a turn.
fn turn(frame: &mut Frame) {
    let (width, height, stride) = (frame.width, frame.height, frame.stride);
    for (plane, lines, channels) in [(&mut *frame.luma, height, 1), (&mut *frame.chroma, height / 2, 2)] {
        for y in 0..lines / 2 {
            let (above, below) = plane.split_at_mut((lines - 1 - y) * stride);
            above[y * stride..][..width].swap_with_slice(&mut below[..width]);
        }
        for line in plane.chunks_mut(stride).take(lines) {
            let line = &mut line[..width];
            line.reverse();
            // The two colours of a point keep their order.
            if channels == 2 {
                line.chunks_exact_mut(2).for_each(|pair| pair.swap(0, 1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 64;
    const H: usize = 48;
    const STRIDE: usize = 70;

    /// Brighter to the right and to the bottom; U follows the column, V the line.
    fn scene() -> (Vec<u8>, Vec<u8>) {
        let luma = (0..H * STRIDE).map(|at| {
            if at % STRIDE < W {
                40 + at % STRIDE + at / STRIDE
            } else {
                7
            }
        });
        let chroma = (0..H / 2 * STRIDE).map(|at| match at % STRIDE {
            x if x >= W => 7,
            x if x % 2 == 0 => 90 + x / 2,
            _ => 100 + at / STRIDE,
        });
        (luma.map(|v| v as u8).collect(), chroma.map(|v| v as u8).collect())
    }

    fn adjusted(changes: &[(Adjustment, i32)]) -> (Vec<u8>, Vec<u8>) {
        let mut adjust = Adjust::default();
        for (adjustment, value) in changes {
            adjust.set(*adjustment, *value);
        }
        let (mut luma, mut chroma) = scene();
        let mut frame = Frame {
            width: W,
            height: H,
            stride: STRIDE,
            luma: &mut luma,
            chroma: &mut chroma,
        };
        Lens::default().apply(&mut frame, &adjust);
        // Nothing is written beyond the lines.
        assert!(
            luma.iter()
                .chain(&chroma)
                .enumerate()
                .all(|(at, v)| at % STRIDE < W || *v == 7)
        );
        (luma, chroma)
    }

    #[test]
    fn mirror_and_half_a_turn_move_whole_points() {
        let (luma, chroma) = scene();
        assert_eq!(adjusted(&[]), (luma.clone(), chroma.clone()));
        let (mirrored, colours) = adjusted(&[(Adjustment::Mirror, 1)]);
        let (turned, turned_colours) = adjusted(&[(Adjustment::UpsideDown, 1)]);
        for (y, x) in (0..H).flat_map(|y| (0..W).map(move |x| (y, x))) {
            assert_eq!(mirrored[y * STRIDE + x], luma[y * STRIDE + W - 1 - x]);
            assert_eq!(turned[y * STRIDE + x], luma[(H - 1 - y) * STRIDE + W - 1 - x]);
        }
        for (y, x) in (0..H / 2).flat_map(|y| (0..W).step_by(2).map(move |x| (y, x))) {
            let from = |y: usize| &chroma[y * STRIDE + W - 2 - x..][..2];
            assert_eq!(&colours[y * STRIDE + x..][..2], from(y));
            assert_eq!(&turned_colours[y * STRIDE + x..][..2], from(H / 2 - 1 - y));
        }
    }

    #[test]
    fn zoom_looks_where_asked() {
        let corner = |changes: &[(Adjustment, i32)]| {
            let (luma, _) = adjusted(changes);
            (luma[0], luma[(H - 1) * STRIDE + W - 1])
        };
        let zoom = (Adjustment::Zoom, 200);
        let (first, last) = corner(&[zoom]);
        assert!(first.abs_diff(40 + 16 + 12) <= 1 && last.abs_diff(40 + 47 + 35) <= 1);
        // To the right in the preview: the left of the camera's picture; and up.
        let aside = [zoom, (Adjustment::Across, 100), (Adjustment::Up, 100)];
        assert_eq!(corner(&aside).0, 40);
        let (mirrored, _) = corner(&[zoom, (Adjustment::Across, 100), (Adjustment::Mirror, 1)]);
        assert!(mirrored.abs_diff(40 + 63 + 12) <= 1);
        // Where to look says nothing of a whole picture.
        assert_eq!(adjusted(&[(Adjustment::Across, 50)]), scene());
    }

    #[test]
    fn colours_change_as_said() {
        let at = |changes: &[(Adjustment, i32)]| {
            let (luma, chroma) = adjusted(changes);
            (luma[10 * STRIDE + 10], [chroma[0], chroma[1]])
        };
        let plain = at(&[]);
        assert!(at(&[(Adjustment::Shadows, 60)]).0 > plain.0);
        assert!(at(&[(Adjustment::Shadows, -60)]).0 < plain.0);
        let magenta = at(&[(Adjustment::Tint, 100)]).1;
        assert_eq!(magenta, plain.1.map(|value| value + 14));
        let strong = at(&[(Adjustment::Vibrance, 100)]).1;
        assert!(strong[0] < plain.1[0] && strong[1] < plain.1[1]);
        let dull = at(&[(Adjustment::Vibrance, -100)]).1;
        assert!(dull[0] > plain.1[0]);
        // Grey stays grey, black black and white white.
        let table = Colours::new([0, 100, 100]);
        assert_eq!(table.chroma.unwrap()[128 * 257], [128, 128]);
        let luma = table.luma.unwrap();
        assert_eq!((luma[16], luma[235]), (16, 235));
    }

    #[test]
    fn follows_someone_and_not_a_speck() {
        let person = |centre: usize, top: usize| {
            let mut sure = vec![0.0; 100 * 100];
            for y in top..100 {
                let half = if y < top + 25 { 8 } else { 20 };
                sure[y * 100 + centre - half..y * 100 + centre + half].fill(1.0);
            }
            sure
        };
        let found = Person::find(&person(30, 40), 100).unwrap();
        assert_eq!((found.top, found.bottom, found.width), (0.4, 1.0, 0.4));
        assert!((found.head - 0.3).abs() < 0.01);
        let mut speck = vec![0.0; 100 * 100];
        speck[5050..5053].fill(1.0);
        assert_eq!(Person::find(&speck, 100), None);
        assert_eq!(Person::find(&[0.0; 100], 100), None);

        let mut follower = Follower::new();
        follower.found(Some(found));
        let first = follower.wanted;
        assert!(first.size < 0.8 && first.x < 0.45 && first.y > 0.55, "{first:?}");
        // The head stays in the picture.
        assert!(first.y - first.size / 2.0 < found.top);
        follower.found(Person::find(&person(31, 40), 100));
        assert_eq!(follower.wanted, first);
        for _ in 0..ALONE {
            follower.found(None);
        }
        assert_eq!(follower.wanted, View::WHOLE);
        // Someone very close: the whole picture, not more.
        let close = View::around(&Person {
            top: 0.0,
            bottom: 1.0,
            width: 1.0,
            head: 0.9,
        });
        assert_eq!(close, View::WHOLE);
    }

    #[test]
    fn an_empty_scene_is_shown_whole_while_following() {
        assert_eq!(adjusted(&[(Adjustment::Follow, 1)]), scene());
    }

    #[test]
    fn written_and_read_again() {
        let mut adjust = Adjust::default();
        assert!(adjust.is_neutral() && adjust.text().is_empty());
        adjust.set(Adjustment::Across, 30);
        assert!(adjust.is_neutral());
        adjust.set(Adjustment::Zoom, 9999);
        adjust.set(Adjustment::Tint, -20);
        assert!(!adjust.is_neutral());
        assert_eq!(adjust.text(), "software-zoom 400\nsoftware-pan 30\ntint -20\n");
        assert_eq!(Adjust::parse(&adjust.text()), adjust);
        assert_eq!(Adjust::parse("tint\nsoon 5\ntint 1 2\nmirror x\n\0"), Adjust::default());
        for (index, adjustment) in Adjustment::ALL.into_iter().enumerate() {
            assert_eq!(adjustment as usize, index);
            assert_eq!(Adjustment::from_id(adjustment.id()), Some(adjustment));
        }
    }
}
