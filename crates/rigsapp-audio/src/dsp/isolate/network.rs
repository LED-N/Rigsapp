#![allow(unsafe_code)]

use std::sync::{Arc, Mutex, PoisonError, Weak};

/// Bands of the whole spectrum, and lines at its bottom, the network looks at.
pub const BANDS: usize = 32;
pub const LINES: usize = 96;
/// Frames the filter of a line spans.
pub const ORDER: usize = 5;
/// What the network says of a frame, it says once it has seen this many more.
pub const AHEAD: usize = 2;

/// Channels of the convolutions, size of a GRU, size of the encoder's description.
const CHANNELS: usize = 64;
const HIDDEN: usize = 256;
const DESCRIPTION: usize = 512;
/// Channels of the filters: a real and an imaginary part for each frame.
const TAPS: usize = 2 * ORDER;
/// What a frame gives to the taps of its own and to those of the four after it: five for each half
/// of the channels, padded to eight.
const LATER: usize = 8;
const GIVEN: usize = ORDER * LATER;
/// Rows of 64 outputs in the matrices of a GRU: three gates of 256.
const BLOCKS: usize = 3 * HIDDEN / CHANNELS;

const WEIGHTS: &[u8] = include_bytes!("../../../model/voice.bin");

type Point = [f32; CHANNELS];

/// Weights by input, then output.
type Dense<const N: usize> = Vec<[f32; N]>;

/// Takes the weights from the file (`scripts/voice_model.py`) in their order.
struct Reader(&'static [u8]);

impl Reader {
    fn bytes(&mut self, count: usize) -> &'static [u8] {
        let (bytes, rest) = self.0.split_at(count);
        self.0 = rest;
        bytes
    }

    fn rows<const N: usize>(&mut self, count: usize) -> Dense<N> {
        let mut rows = vec![[0.0; N]; count];
        let bytes = self.bytes(2 * N * count);
        for (value, bytes) in rows.as_flattened_mut().iter_mut().zip(bytes.chunks_exact(2)) {
            *value = half(u16::from_le_bytes([bytes[0], bytes[1]]));
        }
        rows
    }

    fn row<const N: usize>(&mut self) -> [f32; N] {
        self.rows(1)[0]
    }
}

/// A 16-bit float.
fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from(bits >> 10 & 0x1F);
    let fraction = f32::from(bits & 0x3FF) / 1024.0;
    sign * if exponent == 0 {
        fraction * 2f32.powi(-14)
    } else {
        (1.0 + fraction) * 2f32.powi(exponent - 15)
    }
}

/// A convolution over three points, each channel on its own, then one over the channels.
struct Convolution {
    across: [Point; 3],
    channels: Dense<CHANNELS>,
    bias: Point,
}

impl Convolution {
    fn read(from: &mut Reader) -> Self {
        Self {
            across: std::array::from_fn(|_| from.row()),
            channels: from.rows(CHANNELS),
            bias: from.row(),
        }
    }
}

/// What the encoder saw, passed on to a decoder: a factor and an offset for each channel.
struct Shortcut {
    factor: Point,
    offset: Point,
}

impl Shortcut {
    fn read(from: &mut Reader) -> Self {
        Self {
            factor: from.row(),
            offset: from.row(),
        }
    }
}

/// A matrix of 8-bit numbers for the three gates of a GRU: by block of 64 outputs, then two
/// inputs at once, as the processor's instruction wants them.
struct Matrix {
    weights: Vec<[[i8; 2]; CHANNELS]>,
    scale: Dense<CHANNELS>,
}

impl Matrix {
    fn read(from: &mut Reader) -> Self {
        let scale = from.rows(BLOCKS);
        let mut weights = vec![[[0; 2]; CHANNELS]; BLOCKS * HIDDEN / 2];
        let bytes = from.bytes(BLOCKS * HIDDEN * CHANNELS);
        let numbers = weights.as_flattened_mut().as_flattened_mut();
        for (weight, byte) in numbers.iter_mut().zip(bytes) {
            *weight = i8::from_ne_bytes([*byte]);
        }
        Self { weights, scale }
    }
}

struct Gru {
    input: Matrix,
    state: Matrix,
    /// Offsets of the three gates; the last one's is in two parts (`input_bias`, `state_bias`).
    input_bias: [[f32; HIDDEN]; 3],
    state_bias: [f32; HIDDEN],
}

impl Gru {
    fn read(from: &mut Reader) -> Self {
        Self {
            input: Matrix::read(from),
            state: Matrix::read(from),
            input_bias: std::array::from_fn(|_| from.row()),
            state_bias: from.row(),
        }
    }
}

struct Weights {
    bands_in: Dense<CHANNELS>,
    bands_bias: Point,
    bands: [Convolution; 3],
    /// The real parts, then the imaginary ones, each for half of the channels.
    lines_in: [Dense<32>; 2],
    lines_channels: Dense<CHANNELS>,
    lines_bias: Point,
    lines: Convolution,
    lines_out: Dense<16>,
    encoder_in: Dense<16>,
    encoder: Gru,
    encoder_out: Dense<32>,
    voice: [f32; DESCRIPTION],
    voice_bias: f32,

    gains_in: Dense<16>,
    gains: [Gru; 2],
    gains_out: Dense<32>,
    /// Back to 32 bands, from the narrowest: a shortcut, then a convolution.
    widen: [(Shortcut, Convolution); 3],
    last: Shortcut,
    gain: [Point; 3],
    gain_bias: f32,

    taps_in: Dense<32>,
    taps: [Gru; 2],
    taps_around: Dense<16>,
    /// By channel: what it gives to the taps of its own frame, then to those of the next ones.
    taps_past: Dense<GIVEN>,
    taps_mix: Dense<16>,
    taps_bias: [f32; 16],
    taps_out: Dense<CHANNELS>,
}

impl Weights {
    /// The file is part of the program: its size is checked by a test.
    fn read_from(from: &mut Reader) -> Self {
        Self {
            bands_in: from.rows(9),
            bands_bias: from.row(),
            bands: std::array::from_fn(|_| Convolution::read(from)),
            lines_in: std::array::from_fn(|_| from.rows(9)),
            lines_channels: from.rows(CHANNELS),
            lines_bias: from.row(),
            lines: Convolution::read(from),
            lines_out: from.rows(LINES / 2 * CHANNELS),
            encoder_in: from.rows(DESCRIPTION),
            encoder: Gru::read(from),
            encoder_out: from.rows(HIDDEN),
            voice: from.row(),
            voice_bias: from.row::<1>()[0],
            gains_in: from.rows(DESCRIPTION),
            gains: std::array::from_fn(|_| Gru::read(from)),
            gains_out: from.rows(HIDDEN),
            widen: std::array::from_fn(|_| (Shortcut::read(from), Convolution::read(from))),
            last: Shortcut::read(from),
            gain: std::array::from_fn(|_| from.row()),
            gain_bias: from.row::<1>()[0],
            taps_in: from.rows(DESCRIPTION),
            taps: std::array::from_fn(|_| Gru::read(from)),
            taps_around: from.rows(DESCRIPTION),
            taps_past: spread_out(&std::array::from_fn(|_| std::array::from_fn(|_| from.row()))),
            taps_mix: from.rows(TAPS),
            taps_bias: from.row(),
            taps_out: from.rows(HIDDEN),
        }
    }

    /// The same weights for everyone who uses them at the same time; freed after the last one.
    fn shared() -> Arc<Self> {
        static SHARED: Mutex<Weak<Weights>> = Mutex::new(Weak::new());
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.upgrade().unwrap_or_else(|| {
            let weights = Arc::new(Self::read_from(&mut Reader(WEIGHTS)));
            *shared = Arc::downgrade(&weights);
            weights
        })
    }
}

/// The weights of the last frames by output, then frame (the oldest first), turned around: by
/// channel, for the frame it is in, then the four after it. The first half of the outputs reads
/// the first half of the channels.
fn spread_out(weights: &[[[f32; CHANNELS / 2]; ORDER]; TAPS]) -> Dense<GIVEN> {
    let mut spread = vec![[0.0; GIVEN]; CHANNELS];
    for (output, frames) in weights.iter().enumerate() {
        let (half, output) = (output / ORDER, output % ORDER);
        for (frame, channels) in frames.iter().enumerate() {
            for (channel, weight) in channels.iter().enumerate() {
                spread[half * CHANNELS / 2 + channel][(ORDER - 1 - frame) * LATER + output] = *weight;
            }
        }
    }
    spread
}

/// What the network makes of a frame.
pub struct Answer {
    /// The gain of each band, 0 to 1.
    pub gains: [f32; BANDS],
    /// The filter of each line: a complex factor for each frame, the oldest first.
    pub taps: Vec<[f32; TAPS]>,
}

pub struct Network {
    weights: Arc<Weights>,
    wide: bool,
    answer: Answer,
    /// The last three inputs.
    bands: [[f32; BANDS]; 3],
    lines: [[[f32; LINES]; 2]; 3],
    /// What the first convolution made of the last lines; `newest` is the latest.
    past: [Vec<Point>; ORDER],
    newest: usize,
    /// What the last frames give to the taps of each line, for the newest one and the four to
    /// come; and how many of the last frames have not given theirs yet.
    given: [Vec<[[f32; LATER]; 2]>; ORDER],
    behind: usize,
    encoder: Memory,
    description: [f32; DESCRIPTION],
    gains: [Memory; 2],
    taps: [Memory; 2],
    /// Work: the convolutions' outputs, going down to 8 bands, then up again.
    down: [Vec<Point>; 4],
    up: [Vec<Point>; 4],
    narrow_lines: Vec<Point>,
}

impl Network {
    pub fn new() -> Self {
        let points = |count: usize| vec![[0.0; CHANNELS]; count];
        Self {
            weights: Weights::shared(),
            wide: wide_available(),
            answer: Answer {
                gains: [0.0; BANDS],
                taps: vec![[0.0; TAPS]; LINES],
            },
            bands: [[0.0; BANDS]; 3],
            lines: [[[0.0; LINES]; 2]; 3],
            past: std::array::from_fn(|_| points(LINES)),
            newest: 0,
            given: std::array::from_fn(|_| vec![[[0.0; LATER]; 2]; LINES]),
            behind: 0,
            encoder: Memory::new(),
            description: [0.0; DESCRIPTION],
            gains: std::array::from_fn(|_| Memory::new()),
            taps: std::array::from_fn(|_| Memory::new()),
            down: [points(BANDS), points(BANDS / 2), points(BANDS / 4), points(BANDS / 4)],
            up: [points(BANDS / 4), points(BANDS / 4), points(BANDS / 2), points(BANDS)],
            narrow_lines: points(LINES / 2),
        }
    }

    /// The next frame: the level of each band, and each line as its real and imaginary parts.
    /// Returns how far the voice is above everything else, in dB, from -15 to 35. Never allocates.
    pub fn listen(&mut self, bands: &[f32; BANDS], lines: &[[f32; LINES]; 2]) -> f32 {
        self.bands.rotate_left(1);
        self.bands[2] = *bands;
        self.lines.rotate_left(1);
        self.lines[2] = *lines;
        #[cfg(target_arch = "x86_64")]
        if self.wide {
            // SAFETY: `wide` is only set when the processor has AVX2 and FMA.
            return unsafe { self.encode_wide() };
        }
        self.encode::<false>()
    }

    /// What to do with the frame given to `listen` (more than half of the work: not needed where
    /// there is no voice). Never allocates.
    pub fn answer(&mut self) -> &Answer {
        #[cfg(target_arch = "x86_64")]
        if self.wide {
            // SAFETY: `wide` is only set when the processor has AVX2 and FMA.
            unsafe { self.decode_wide() };
            return &self.answer;
        }
        self.decode::<false>();
        &self.answer
    }

    // The same code compiled for processors with AVX2 and FMA (nearly every PC since 2013).

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    fn encode_wide(&mut self) -> f32 {
        self.encode::<true>()
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    fn decode_wide(&mut self) {
        self.decode::<true>();
    }

    #[inline(always)]
    fn decode<const WIDE: bool>(&mut self) {
        let weights = Arc::clone(&self.weights);
        self.find_gains::<WIDE>(&weights);
        self.find_taps::<WIDE>(&weights);
    }

    #[inline(always)]
    fn encode<const WIDE: bool>(&mut self) -> f32 {
        let weights = Arc::clone(&self.weights);
        for (band, out) in self.down[0].iter_mut().enumerate() {
            let around: [f32; 9] = std::array::from_fn(|i| beside(&self.bands[i / 3], band, i % 3));
            *out = weights.bands_bias;
            product::<CHANNELS, WIDE>(&weights.bands_in, &around, out);
            relu(out);
        }
        for (layer, convolution) in weights.bands.iter().enumerate() {
            let (before, after) = self.down.split_at_mut(layer + 1);
            let stride = if layer < 2 { 2 } else { 1 };
            convolve::<WIDE>(convolution, &before[layer], stride, &mut after[0]);
        }

        self.newest = (self.newest + 1) % ORDER;
        let seen = &mut self.past[self.newest];
        for (line, out) in seen.iter_mut().enumerate() {
            let mut halves = [[0.0; 32]; 2];
            for (part, half) in halves.iter_mut().enumerate() {
                let around: [f32; 9] = std::array::from_fn(|i| beside(&self.lines[i / 3][part], line, i % 3));
                product::<32, WIDE>(&weights.lines_in[part], &around, half);
            }
            *out = weights.lines_bias;
            product::<CHANNELS, WIDE>(&weights.lines_channels, halves.as_flattened(), out);
            relu(out);
        }
        self.behind = (self.behind + 1).min(ORDER);
        convolve::<WIDE>(&weights.lines, seen, 2, &mut self.narrow_lines);

        let mut both = [0.0; DESCRIPTION];
        grouped::<16, 4, WIDE>(&weights.lines_out, self.narrow_lines.as_flattened(), 16, &mut both);
        relu(&mut both);
        for (sum, band) in both.iter_mut().zip(self.down[3].as_flattened()) {
            *sum += band;
        }
        let mut input = [0.0; HIDDEN];
        grouped::<16, 4, WIDE>(&weights.encoder_in, &both, 16, &mut input);
        relu(&mut input);
        remember::<WIDE>(&weights.encoder, &input, &mut self.encoder);
        grouped::<32, 2, WIDE>(&weights.encoder_out, &self.encoder.state, 32, &mut self.description);
        relu(&mut self.description);
        let voice = self.description.iter().zip(&weights.voice).map(|(a, b)| a * b);
        50.0 * sigmoid::<WIDE>(voice.sum::<f32>() + weights.voice_bias) - 15.0
    }

    #[inline(always)]
    fn find_gains<const WIDE: bool>(&mut self, weights: &Weights) {
        let mut input = [0.0; HIDDEN];
        grouped::<16, 4, WIDE>(&weights.gains_in, &self.description, 16, &mut input);
        relu(&mut input);
        for (gru, memory) in weights.gains.iter().zip(&mut self.gains) {
            remember::<WIDE>(gru, &input, memory);
            input = memory.state;
        }
        let first = self.up[0].as_flattened_mut();
        grouped::<32, 2, WIDE>(&weights.gains_out, &input, 32, first);
        relu(first);
        for (layer, (shortcut, convolution)) in weights.widen.iter().enumerate() {
            let (before, after) = self.up.split_at_mut(layer + 1);
            let points = &mut before[layer];
            join::<WIDE>(shortcut, &self.down[3 - layer], points);
            if layer == 0 {
                convolve::<WIDE>(convolution, points, 1, &mut after[0]);
            } else {
                double::<WIDE>(convolution, points, &mut after[0]);
            }
        }
        let last = &mut self.up[3];
        join::<WIDE>(&weights.last, &self.down[0], last);
        for (band, gain) in self.answer.gains.iter_mut().enumerate() {
            let mut sum = weights.gain_bias;
            for (place, factors) in weights.gain.iter().enumerate() {
                if let Some(point) = (band + place).checked_sub(1).and_then(|at| last.get(at)) {
                    sum += dot::<CHANNELS, WIDE>([(factors, point)]);
                }
            }
            *gain = sigmoid::<WIDE>(sum);
        }
    }

    #[inline(always)]
    fn find_taps<const WIDE: bool>(&mut self, weights: &Weights) {
        let mut input = [0.0; HIDDEN];
        grouped::<32, 2, WIDE>(&weights.taps_in, &self.description, 32, &mut input);
        relu(&mut input);
        for (gru, memory) in weights.taps.iter().zip(&mut self.taps) {
            remember::<WIDE>(gru, &input, memory);
            input = memory.state;
        }
        let mut around = [0.0; HIDDEN];
        grouped::<16, 4, WIDE>(&weights.taps_around, &self.description, 16, &mut around);
        for (input, around) in input.iter_mut().zip(&around) {
            *input += around;
        }
        // Six lines of ten to a group of outputs, padded to 64.
        let taps = self.answer.taps.as_flattened_mut();
        grouped::<CHANNELS, 1, WIDE>(&weights.taps_out, &input, 6 * TAPS, taps);
        for tap in taps {
            *tap = tanh::<WIDE>(*tap);
        }
        self.give_taps::<WIDE>(weights);
        for (sums, taps) in self.given[self.newest].iter_mut().zip(&mut self.answer.taps) {
            let mut mixed = weights.taps_bias;
            for (weights, sums) in weights.taps_mix.chunks_exact(ORDER).zip(&*sums) {
                product::<16, WIDE>(weights, &sums[..ORDER], &mut mixed);
            }
            for (tap, mixed) in taps.iter_mut().zip(mixed) {
                *tap += mixed.max(0.0);
            }
            // Its place is that of the frame after the four to come.
            *sums = [[0.0; LATER]; 2];
        }
    }

    /// Adds what the frames not counted yet give to the taps. One, except after a rest.
    #[inline(always)]
    fn give_taps<const WIDE: bool>(&mut self, weights: &Weights) {
        if self.behind == ORDER {
            self.given.iter_mut().for_each(|given| given.fill([[0.0; LATER]; 2]));
        }
        for age in (0..std::mem::take(&mut self.behind)).rev() {
            let from = self.newest + ORDER - age;
            for (line, point) in self.past[from % ORDER].iter().enumerate() {
                let halves = weights.taps_past.chunks_exact(CHANNELS / 2);
                for (half, (weights, channels)) in halves.zip(point.chunks_exact(CHANNELS / 2)).enumerate() {
                    let mut sums = [0.0; GIVEN];
                    product::<GIVEN, WIDE>(weights, channels, &mut sums);
                    // Nothing for the frames already past.
                    for (later, sums) in sums.chunks_exact(LATER).enumerate().skip(age) {
                        let given = &mut self.given[(from + later) % ORDER][line][half];
                        for (given, sum) in given.iter_mut().zip(sums) {
                            *given += sum;
                        }
                    }
                }
            }
        }
    }
}

fn wide_available() -> bool {
    #[cfg(target_arch = "x86_64")]
    return is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

/// The value under place `place` (0 to 2) of a kernel centred on `at`; nothing past the ends.
#[inline(always)]
fn beside(values: &[f32], at: usize, place: usize) -> f32 {
    (at + place)
        .checked_sub(1)
        .and_then(|at| values.get(at))
        .copied()
        .unwrap_or(0.0)
}

/// `a * b + c`. `WIDE`: the processor does it in one go (in software, this would be very slow).
#[inline(always)]
fn add<const WIDE: bool>(a: f32, b: f32, c: f32) -> f32 {
    if WIDE { a.mul_add(b, c) } else { a * b + c }
}

/// Adds to `sums` the product of `values` and their weights.
#[inline(always)]
fn product<const N: usize, const WIDE: bool>(weights: &[[f32; N]], values: &[f32], sums: &mut [f32; N]) {
    // A copy: the compiler then keeps it in registers.
    let mut kept = *sums;
    for (weights, value) in weights.iter().zip(values) {
        for (sum, weight) in kept.iter_mut().zip(weights) {
            *sum = add::<WIDE>(*weight, *value, *sum);
        }
    }
    *sums = kept;
}

/// Cuts `values` in as many equal parts as `width` goes in `output`; each has its own weights and
/// gives `width` outputs (`N` or fewer: the weights are padded). The sums are made in `ROWS`
/// parts: the processor starts the next addition before the last one is done.
#[inline(always)]
fn grouped<const N: usize, const ROWS: usize, const WIDE: bool>(
    weights: &[[f32; N]],
    values: &[f32],
    width: usize,
    output: &mut [f32],
) {
    let part = values.len() * width / output.len();
    let parts = weights.chunks_exact(part).zip(values.chunks_exact(part));
    for ((weights, values), output) in parts.zip(output.chunks_exact_mut(width)) {
        let mut rows = [[0.0; N]; ROWS];
        for (weights, values) in weights.chunks_exact(ROWS).zip(values.chunks_exact(ROWS)) {
            for ((sums, weights), value) in rows.iter_mut().zip(weights).zip(values) {
                for (sum, weight) in sums.iter_mut().zip(weights) {
                    *sum = add::<WIDE>(*weight, *value, *sum);
                }
            }
        }
        for (at, output) in output.iter_mut().enumerate() {
            *output = rows.iter().map(|sums| sums[at]).sum();
        }
    }
}

#[inline(always)]
fn dot<'a, const N: usize, const WIDE: bool>(pairs: impl IntoIterator<Item = (&'a [f32; N], &'a [f32; N])>) -> f32 {
    let mut sums = [0.0; N];
    for (one, two) in pairs {
        for ((sum, one), two) in sums.iter_mut().zip(one).zip(two) {
            *sum = add::<WIDE>(*one, *two, *sum);
        }
    }
    sums.iter().sum()
}

#[inline(always)]
fn relu(values: &mut [f32]) {
    for value in values {
        *value = value.max(0.0);
    }
}

/// e to the power `x`, to about 1e-7 of its value.
#[inline(always)]
fn exp<const WIDE: bool>(x: f32) -> f32 {
    /// Adding this leaves the nearest whole number in the lowest bits.
    const ROUND: f32 = 12_582_912.0;
    let power = x.clamp(-87.0, 87.0) * std::f32::consts::LOG2_E;
    let rounded = power + ROUND;
    let rest = power - (rounded - ROUND);
    // 2 to the power `rest` (-0.5 to 0.5), by its series.
    let mut value = 1.540_353e-4;
    for factor in [
        1.333_355_8e-3,
        9.618_129e-3,
        5.550_41e-2,
        2.402_265e-1,
        std::f32::consts::LN_2,
        1.0,
    ] {
        value = add::<WIDE>(value, rest, factor);
    }
    // The whole part goes straight to the exponent.
    f32::from_bits(value.to_bits().wrapping_add(rounded.to_bits() << 23))
}

#[inline(always)]
fn sigmoid<const WIDE: bool>(x: f32) -> f32 {
    1.0 / (1.0 + exp::<WIDE>(-x))
}

#[inline(always)]
fn tanh<const WIDE: bool>(x: f32) -> f32 {
    1.0 - 2.0 / (1.0 + exp::<WIDE>(2.0 * x))
}

/// Mixes the channels of a point once its neighbours are in.
#[inline(always)]
fn mix<const WIDE: bool>(convolution: &Convolution, point: &Point, output: &mut Point) {
    *output = convolution.bias;
    product::<CHANNELS, WIDE>(&convolution.channels, point, output);
    relu(output);
}

#[inline(always)]
fn convolve<const WIDE: bool>(convolution: &Convolution, points: &[Point], stride: usize, output: &mut [Point]) {
    for (at, output) in output.iter_mut().enumerate() {
        let mut sums = [0.0; CHANNELS];
        for (place, factors) in convolution.across.iter().enumerate() {
            if let Some(point) = (at * stride + place).checked_sub(1).and_then(|at| points.get(at)) {
                scale::<WIDE>(factors, point, &mut sums);
            }
        }
        mix::<WIDE>(convolution, &sums, output);
    }
}

/// A convolution backwards: twice as many points, each point spread over the three around it.
#[inline(always)]
fn double<const WIDE: bool>(convolution: &Convolution, points: &[Point], output: &mut [Point]) {
    for (at, output) in output.iter_mut().enumerate() {
        let mut sums = [0.0; CHANNELS];
        for (place, factors) in convolution.across.iter().enumerate() {
            let from = (at + 1).checked_sub(place).filter(|twice| twice % 2 == 0);
            if let Some(point) = from.and_then(|twice| points.get(twice / 2)) {
                scale::<WIDE>(factors, point, &mut sums);
            }
        }
        mix::<WIDE>(convolution, &sums, output);
    }
}

/// Adds `factors * point` to `sums`, channel by channel.
#[inline(always)]
fn scale<const WIDE: bool>(factors: &Point, point: &Point, sums: &mut Point) {
    for ((sum, factor), value) in sums.iter_mut().zip(factors).zip(point) {
        *sum = add::<WIDE>(*factor, *value, *sum);
    }
}

#[inline(always)]
fn join<const WIDE: bool>(shortcut: &Shortcut, seen: &[Point], points: &mut [Point]) {
    for (seen, point) in seen.iter().zip(points) {
        for (channel, value) in point.iter_mut().enumerate() {
            *value += add::<WIDE>(seen[channel], shortcut.factor[channel], shortcut.offset[channel]).max(0.0);
        }
    }
}

/// A matrix's product, kept from one frame to the next with the inputs it was made of: an input
/// that moved by less than `STILL` is left as it was. Whole numbers: nothing adds up over time.
struct Product {
    unit: f32,
    still: f32,
    inputs: [[i16; 2]; HIDDEN / 2],
    sums: [[i32; CHANNELS]; BLOCKS],
}

/// What the whole number 1 stands for, and how far a value may move before it is multiplied again
/// (the largest change without a consequence to be heard: at twice as much, noise comes through):
/// for what a GRU reads (from -1 to 16: nothing over 7 was seen), and for what it remembers (-1
/// to 1). Between any two values, the difference still fits in 16 bits.
const READ_UNIT: f32 = 1.0 / 2048.0;
const READ_STILL: f32 = 0.04;
const STATE_UNIT: f32 = 1.0 / 16_000.0;
const STATE_STILL: f32 = 0.02;

impl Product {
    fn new(unit: f32, still: f32) -> Self {
        Self {
            unit,
            still,
            inputs: [[0; 2]; HIDDEN / 2],
            sums: [[0; CHANNELS]; BLOCKS],
        }
    }

    #[inline(always)]
    fn follow<const WIDE: bool>(&mut self, matrix: &Matrix, values: &[f32; HIDDEN]) {
        let per_unit = 1.0 / self.unit;
        let mut now = [[0i16; 2]; HIDDEN / 2];
        for (now, value) in now.as_flattened_mut().iter_mut().zip(values) {
            *now = (value * per_unit) as i16;
        }
        let still = (self.still * per_unit) as u16;
        let mut moved = [Move::default(); HIDDEN / 2];
        let mut count = 0;
        for (at, (now, before)) in now.iter().zip(&mut self.inputs).enumerate() {
            let by = [now[0].wrapping_sub(before[0]), now[1].wrapping_sub(before[1])];
            // Without a branch the processor would guess wrong half of the time.
            moved[count] = Move { at, by };
            let far = by[0].unsigned_abs().max(by[1].unsigned_abs()) > still;
            count += usize::from(far);
            *before = if far { *now } else { *before };
        }
        for (block, sums) in matrix.weights.chunks_exact(HIDDEN / 2).zip(&mut self.sums) {
            #[cfg(target_arch = "x86_64")]
            if WIDE {
                // SAFETY: `WIDE` code only runs on processors with AVX2 and FMA (`Network::listen`).
                unsafe { pairs_wide(block, &moved[..count], sums) };
                continue;
            }
            pairs(block, &moved[..count], sums);
        }
    }

    /// Adds block `block` of the product to `sums`.
    #[inline(always)]
    fn add_to(&self, matrix: &Matrix, block: usize, sums: &mut Point) {
        for ((sum, whole), scale) in sums.iter_mut().zip(&self.sums[block]).zip(&matrix.scale[block]) {
            *sum += *whole as f32 * scale * self.unit;
        }
    }
}

/// Two inputs that moved: their place, and by how much.
#[derive(Clone, Copy, Default)]
struct Move {
    at: usize,
    by: [i16; 2],
}

#[inline(always)]
fn pairs(weights: &[[[i8; 2]; CHANNELS]], moved: &[Move], sums: &mut [i32; CHANNELS]) {
    for Move { at, by } in moved {
        let [one, two] = by.map(i32::from);
        for (sum, weight) in sums.iter_mut().zip(&weights[*at]) {
            *sum += i32::from(weight[0]) * one + i32::from(weight[1]) * two;
        }
    }
}

/// `pairs`, with the instruction made for it (`vpmaddwd`), which the compiler does not find.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
fn pairs_wide(weights: &[[[i8; 2]; CHANNELS]], moved: &[Move], sums: &mut [i32; CHANNELS]) {
    use std::arch::x86_64::{
        __m128i, __m256i, _MM_HINT_T0, _mm_loadu_si128, _mm_prefetch, _mm256_add_epi32, _mm256_cvtepi8_epi16,
        _mm256_loadu_si256, _mm256_madd_epi16, _mm256_set1_epi32, _mm256_storeu_si256,
    };
    const LANES: usize = 8;
    const AHEAD_BY: usize = 8;
    // SAFETY: AVX2 is there (the function asks for it); each load reads 16 of the 128 bytes of
    // a row of `weights`, at `2 * LANES * lane` with `lane` under 8; the registers are read from
    // and written to the 8 x 8 `i32` of `sums`.
    unsafe {
        let place = |lane: usize| LANES * lane;
        let mut kept: [__m256i; CHANNELS / LANES] =
            std::array::from_fn(|lane| _mm256_loadu_si256(sums.as_ptr().add(place(lane)).cast()));
        for (next, Move { at, by }) in (AHEAD_BY..).zip(moved) {
            // The rows are not one after the other: the processor cannot guess the next ones.
            if let Some(next) = moved.get(next) {
                let next = weights.as_ptr().add(next.at).cast::<i8>();
                _mm_prefetch::<_MM_HINT_T0>(next);
                _mm_prefetch::<_MM_HINT_T0>(next.add(CHANNELS));
            }
            let weights = &weights[*at];
            let [low, high] = by.map(i32::from);
            let by = _mm256_set1_epi32(low & 0xFFFF | high << 16);
            for (lane, sum) in kept.iter_mut().enumerate() {
                let weights = _mm_loadu_si128(weights.as_ptr().add(place(lane)).cast::<__m128i>());
                *sum = _mm256_add_epi32(*sum, _mm256_madd_epi16(_mm256_cvtepi8_epi16(weights), by));
            }
        }
        for (lane, sum) in kept.into_iter().enumerate() {
            _mm256_storeu_si256(sums.as_mut_ptr().add(place(lane)).cast(), sum);
        }
    }
}

/// What a GRU keeps from one frame to the next: its state, and its two products.
struct Memory {
    state: [f32; HIDDEN],
    read: Product,
    recalled: Product,
}

impl Memory {
    fn new() -> Self {
        Self {
            state: [0.0; HIDDEN],
            read: Product::new(READ_UNIT, READ_STILL),
            recalled: Product::new(STATE_UNIT, STATE_STILL),
        }
    }
}

/// One step of a GRU: its state becomes what it keeps of itself and takes of `input`.
#[inline(always)]
fn remember<const WIDE: bool>(gru: &Gru, input: &[f32; HIDDEN], memory: &mut Memory) {
    const ROWS: usize = HIDDEN / CHANNELS;
    let Memory { state, read, recalled } = memory;
    read.follow::<WIDE>(&gru.input, input);
    recalled.follow::<WIDE>(&gru.state, state);
    let mut gates = [[[0.0; CHANNELS]; ROWS]; 3];
    let mut content = [[0.0; CHANNELS]; ROWS];
    for (gate, rows) in gates.iter_mut().enumerate() {
        for (row, sums) in rows.iter_mut().enumerate() {
            let block = gate * ROWS + row;
            read.add_to(&gru.input, block, sums);
            // The new content counts what it recalls apart: the second gate decides how much.
            let sums = if gate < 2 { sums } else { &mut content[row] };
            recalled.add_to(&gru.state, block, sums);
        }
    }
    let [keep, reset, new] = [0, 1, 2].map(|gate| gates[gate].as_flattened());
    let content = content.as_flattened();
    let [keep_bias, reset_bias, new_bias] = &gru.input_bias;
    for (at, state) in state.iter_mut().enumerate() {
        let keep = sigmoid::<WIDE>(keep[at] + keep_bias[at]);
        let reset = sigmoid::<WIDE>(reset[at] + reset_bias[at]);
        let new = tanh::<WIDE>(new[at] + new_bias[at] + reset * (content[at] + gru.state_bias[at]));
        *state = keep * *state + (1.0 - keep) * new;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Twelve frames of made-up inputs: what the voice is found to be above the rest in each, and
    /// the last answer.
    fn listen_to_waves(network: &mut Network) -> Vec<f32> {
        let mut voice_db = Vec::new();
        for frame in 0..12 {
            let at = frame as f32;
            let bands = std::array::from_fn(|band| 0.5 * (0.7 * at + 0.3 * band as f32).sin());
            let lines = [
                std::array::from_fn(|line| (0.5 * at + 0.2 * line as f32).cos()),
                std::array::from_fn(|line| (0.4 * at - 0.1 * line as f32).sin()),
            ];
            voice_db.push(network.listen(&bands, &lines));
            network.answer();
        }
        voice_db
    }

    #[track_caller]
    fn near(got: f32, wanted: f32, within: f32) {
        assert!((got - wanted).abs() < within, "{got} for {wanted}");
    }

    #[test]
    fn the_weights_fill_the_file() {
        let mut from = Reader(WEIGHTS);
        Weights::read_from(&mut from);
        assert!(from.0.is_empty(), "{} bytes left", from.0.len());
    }

    #[test]
    fn answers_as_the_original_network() {
        let mut network = Network::new();
        for memory in [&mut network.encoder]
            .into_iter()
            .chain(&mut network.gains)
            .chain(&mut network.taps)
        {
            // Every input counts, as small as its moves are.
            memory.read.still = 0.0;
            memory.recalled.still = 0.0;
        }
        let voice_db = listen_to_waves(&mut network);
        for (frame, wanted) in [(0, 17.115), (5, -5.756), (11, -14.439)] {
            near(voice_db[frame], wanted, 0.5);
        }
        for (band, wanted) in [(0, 0.4803), (10, 0.2799), (20, 0.3795), (31, 0.0047)] {
            near(network.answer.gains[band], wanted, 0.02);
        }
        for (line, tap, wanted) in [(0, 0, 0.0163), (0, 4, 0.0639), (50, 4, 0.3422), (50, 6, 0.0177)] {
            near(network.answer.taps[line][tap], wanted, 0.02);
        }
    }

    #[test]
    fn every_processor_gets_the_same_answer() {
        let mut wide = Network::new();
        let mut plain = Network::new();
        plain.wide = false;
        for (wide, plain) in listen_to_waves(&mut wide).iter().zip(listen_to_waves(&mut plain)) {
            near(*wide, plain, 0.01);
        }
        for (wide, plain) in wide.answer.gains.iter().zip(plain.answer.gains) {
            near(*wide, plain, 0.001);
        }
        let taps = plain.answer.taps.as_flattened();
        for (wide, plain) in wide.answer.taps.as_flattened().iter().zip(taps) {
            near(*wide, *plain, 0.001);
        }
    }
}
