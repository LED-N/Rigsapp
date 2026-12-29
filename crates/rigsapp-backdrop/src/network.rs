//! A small convolutional network, run on the processor: just the operations the person cut-out
//! needs (`model/person.bin`, made by `scripts/person_model.py`, which documents the format).
//! Written here rather than taken from a runtime: those weigh megabytes, and this code is loaded
//! by Windows' camera service.
//!
//! A tensor is a picture of `channels` numbers per point, line by line. Nothing is allocated once
//! loaded: the tensors share a few buffers, each reused once its content is no longer needed.

#![allow(unsafe_code)]

/// Why a network file is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadNetwork(pub &'static str);

impl std::fmt::Display for BadNetwork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unusable network: {}", self.0)
    }
}

impl std::error::Error for BadNetwork {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub height: usize,
    pub width: usize,
    pub channels: usize,
}

impl Shape {
    fn len(self) -> usize {
        self.height * self.width * self.channels
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Convolution,
    /// One kernel per channel.
    Depthwise,
    /// The mean of each channel.
    Mean,
    /// By a tensor of the same shape, or of one point.
    Multiply,
    Add,
    /// Twice as large, bilinear.
    Double,
    /// Twice as large, each point giving its own 2 × 2 square.
    Spread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Activation {
    None,
    Relu,
    HardSwish,
    Sigmoid,
}

struct Step {
    kind: Kind,
    activation: Activation,
    kernel: usize,
    stride: usize,
    /// Tensors, by number.
    first: usize,
    second: Option<usize>,
    output: usize,
    weights: Vec<f32>,
    biases: Vec<f32>,
}

pub struct Network {
    shapes: Vec<Shape>,
    steps: Vec<Step>,
    input: usize,
    output: usize,
    /// The buffer of each tensor.
    places: Vec<usize>,
    buffers: Vec<Vec<f32>>,
    wide: bool,
}

/// Reads little-endian numbers, and never past the end.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], BadNetwork> {
        let (head, rest) = self.0.split_at_checked(count).ok_or(BadNetwork("cut short"))?;
        self.0 = rest;
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8, BadNetwork> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<usize, BadNetwork> {
        let bytes = self.take(2)?;
        Ok(usize::from(u16::from_le_bytes([bytes[0], bytes[1]])))
    }

    fn u32(&mut self) -> Result<usize, BadNetwork> {
        let low = self.u16()?;
        Ok(low | self.u16()? << 16)
    }
}

/// A 16-bit float.
fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from(bits >> 10 & 0x1F);
    let fraction = f32::from(bits & 0x3FF) / 1024.0;
    sign * match exponent {
        0 => fraction * 2f32.powi(-14),
        31 => f32::NAN,
        _ => (1.0 + fraction) * 2f32.powi(exponent - 15),
    }
}

impl Network {
    pub fn load(file: &[u8]) -> Result<Self, BadNetwork> {
        let mut reader = Reader(file);
        if reader.take(4)? != b"RGPN" || reader.u16()? != 1 {
            return Err(BadNetwork("not one, or another version"));
        }
        let (tensors, steps) = (reader.u16()?, reader.u16()?);
        let (input, output) = (reader.u16()?, reader.u16()?);
        let mut shapes = Vec::with_capacity(tensors);
        for _ in 0..tensors {
            let shape = Shape {
                height: reader.u16()?,
                width: reader.u16()?,
                channels: reader.u16()?,
            };
            if shape.len() == 0 || shape.height > 1024 || shape.width > 1024 || shape.channels > 1024 {
                return Err(BadNetwork("impossible size"));
            }
            shapes.push(shape);
        }
        if input >= tensors || output >= tensors {
            return Err(BadNetwork("unknown tensor"));
        }
        let mut list = Vec::with_capacity(steps);
        for _ in 0..steps {
            list.push(step(&mut reader, &shapes)?);
        }
        let (places, buffers) = share(&shapes, &list, input, output)?;
        Ok(Self {
            shapes,
            steps: list,
            input,
            output,
            places,
            buffers,
            wide: wide_available(),
        })
    }

    pub fn input_shape(&self) -> Shape {
        self.shapes[self.input]
    }

    pub fn output_shape(&self) -> Shape {
        self.shapes[self.output]
    }

    /// Where to put the picture before [`run`](Self::run).
    pub fn input(&mut self) -> &mut [f32] {
        let len = self.shapes[self.input].len();
        &mut self.buffers[self.places[self.input]][..len]
    }

    pub fn run(&mut self) -> &[f32] {
        for step in &self.steps {
            let place = self.places[step.output];
            // Taken out, so that the inputs can be read meanwhile: `share` never gives a step's
            // output the buffer of its inputs.
            let mut buffer = std::mem::take(&mut self.buffers[place]);
            let shape = self.shapes[step.output];
            let view = |tensor: usize| {
                let shape = self.shapes[tensor];
                (&self.buffers[self.places[tensor]][..shape.len()], shape)
            };
            let first = view(step.first);
            let second = step.second.map(view);
            let output = &mut buffer[..shape.len()];
            #[cfg(target_arch = "x86_64")]
            if self.wide {
                // SAFETY: `wide` says that this processor has AVX2 and FMA.
                unsafe { perform_wide(step, first, second, output, shape) };
                self.buffers[place] = buffer;
                continue;
            }
            perform::<false>(step, first, second, output, shape);
            self.buffers[place] = buffer;
        }
        let len = self.shapes[self.output].len();
        &self.buffers[self.places[self.output]][..len]
    }
}

fn wide_available() -> bool {
    #[cfg(target_arch = "x86_64")]
    return is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

/// Reads a step, and checks everything `perform` relies on.
fn step(reader: &mut Reader, shapes: &[Shape]) -> Result<Step, BadNetwork> {
    let kind = match reader.u8()? {
        0 => Kind::Convolution,
        1 => Kind::Depthwise,
        2 => Kind::Mean,
        3 => Kind::Multiply,
        4 => Kind::Add,
        5 => Kind::Double,
        6 => Kind::Spread,
        _ => return Err(BadNetwork("unknown operation")),
    };
    let activation = match reader.u8()? {
        0 => Activation::None,
        1 => Activation::Relu,
        2 => Activation::HardSwish,
        3 => Activation::Sigmoid,
        _ => return Err(BadNetwork("unknown activation")),
    };
    let (kernel, stride) = (usize::from(reader.u8()?), usize::from(reader.u8()?));
    let (first, second, output) = (reader.u16()?, reader.u16()?, reader.u16()?);
    let second = (second != 0xFFFF).then_some(second);
    let count = reader.u32()?;
    let mut numbers = Vec::new();
    for pair in reader
        .take(count.checked_mul(2).ok_or(BadNetwork("cut short"))?)?
        .chunks_exact(2)
    {
        numbers.push(half(u16::from_le_bytes([pair[0], pair[1]])));
    }
    let shape = |tensor: usize| shapes.get(tensor).copied().ok_or(BadNetwork("unknown tensor"));
    let (from, to) = (shape(first)?, shape(output)?);
    second.map(shape).transpose()?;
    let one = Shape {
        height: 1,
        width: 1,
        channels: from.channels,
    };
    let twice = to.height == from.height * 2 && to.width == from.width * 2;
    let filtered = (1..=7).contains(&kernel)
        && (1..=2).contains(&stride)
        && to.height == from.height.div_ceil(stride)
        && to.width == from.width.div_ceil(stride);
    let (sizes, weights) = match kind {
        Kind::Convolution => (filtered, kernel * kernel * from.channels * to.channels),
        Kind::Depthwise => (filtered && to.channels == from.channels, kernel * kernel * to.channels),
        Kind::Mean => (to == one, 0),
        Kind::Multiply | Kind::Add => {
            let other = shape(second.ok_or(BadNetwork("missing input"))?)?;
            (to == from && (other == from || other == one), 0)
        }
        Kind::Double => (twice && to.channels == from.channels, 0),
        Kind::Spread => (twice, 4 * from.channels * to.channels),
    };
    let biases = if weights == 0 { 0 } else { to.channels };
    if !sizes || numbers.len() != weights + biases {
        return Err(BadNetwork("sizes that do not match"));
    }
    if numbers.iter().any(|number| !number.is_finite()) {
        return Err(BadNetwork("a weight that is not a number"));
    }
    let biases = numbers.split_off(weights);
    Ok(Step {
        kind,
        activation,
        kernel,
        stride,
        first,
        second,
        output,
        weights: numbers,
        biases,
    })
}

/// Gives each tensor a buffer, reused once the last step reading it is done.
fn share(
    shapes: &[Shape],
    steps: &[Step],
    input: usize,
    output: usize,
) -> Result<(Vec<usize>, Vec<Vec<f32>>), BadNetwork> {
    let mut last_use = vec![0; shapes.len()];
    for (at, step) in steps.iter().enumerate() {
        for tensor in [Some(step.first), step.second].into_iter().flatten() {
            last_use[tensor] = at;
        }
    }
    last_use[output] = usize::MAX;
    let mut places = vec![usize::MAX; shapes.len()];
    let mut sizes = vec![shapes[input].len()];
    // The step after which each buffer is free.
    let mut busy = vec![last_use[input]];
    places[input] = 0;
    for (at, step) in steps.iter().enumerate() {
        let known = |tensor: usize| places[tensor] != usize::MAX;
        if !known(step.first) || !step.second.is_none_or(known) || known(step.output) {
            return Err(BadNetwork("steps in the wrong order"));
        }
        let len = shapes[step.output].len();
        let place = (0..busy.len()).find(|place| busy[*place] < at).unwrap_or_else(|| {
            busy.push(0);
            sizes.push(0);
            busy.len() - 1
        });
        sizes[place] = sizes[place].max(len);
        busy[place] = last_use[step.output].max(at);
        places[step.output] = place;
    }
    if places[output] == usize::MAX {
        return Err(BadNetwork("no result"));
    }
    Ok((places, sizes.into_iter().map(|len| vec![0.0; len]).collect()))
}

type View<'a> = (&'a [f32], Shape);

/// The same code compiled for processors with AVX2 and FMA (every PC since 2013, or nearly):
/// about three times as fast.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
fn perform_wide(step: &Step, first: View, second: Option<View>, output: &mut [f32], shape: Shape) {
    perform::<true>(step, first, second, output, shape);
}

/// `FMA`: the processor multiplies and adds in one go (in software, this would be very slow).
#[inline(always)]
fn perform<const FMA: bool>(step: &Step, first: View, second: Option<View>, output: &mut [f32], shape: Shape) {
    let (from, size) = first;
    match step.kind {
        Kind::Convolution => convolution::<FMA>(step, from, size, output, shape),
        Kind::Depthwise => depthwise::<FMA>(step, from, size, output, shape),
        Kind::Spread => spread::<FMA>(step, from, size, output, shape),
        Kind::Double => double(from, size, output, shape),
        Kind::Mean => {
            output.fill(0.0);
            for point in from.chunks_exact(size.channels) {
                for (sum, value) in output.iter_mut().zip(point) {
                    *sum += value;
                }
            }
            let share = 1.0 / (size.height * size.width) as f32;
            output.iter_mut().for_each(|sum| *sum *= share);
        }
        Kind::Multiply | Kind::Add => {
            let (other, _) = second.unwrap_or(first);
            let add = step.kind == Kind::Add;
            for ((out, one), two) in output
                .chunks_exact_mut(other.len())
                .zip(from.chunks_exact(other.len()))
                .zip(std::iter::repeat(other))
            {
                for ((out, one), two) in out.iter_mut().zip(one).zip(two) {
                    *out = if add { one + two } else { one * two };
                }
            }
        }
    }
    match step.activation {
        Activation::None => {}
        Activation::Relu => output.iter_mut().for_each(|x| *x = x.max(0.0)),
        Activation::HardSwish => output
            .iter_mut()
            .for_each(|x| *x *= (*x + 3.0).clamp(0.0, 6.0) * (1.0 / 6.0)),
        Activation::Sigmoid => output.iter_mut().for_each(|x| *x = 1.0 / (1.0 + (-*x).exp())),
    }
}

/// `sum += values * factor`
#[inline(always)]
fn add_scaled<const FMA: bool>(sum: &mut [f32], values: &[f32], factor: f32) {
    for (sum, value) in sum.iter_mut().zip(values) {
        *sum = if FMA {
            value.mul_add(factor, *sum)
        } else {
            value * factor + *sum
        };
    }
}

/// The points under a kernel placed for the output point `at`, along one side: the first one,
/// and the part of the kernel that is inside the picture. Centred like TensorFlow's "same".
#[inline(always)]
fn under(at: usize, from: usize, to: usize, kernel: usize, stride: usize) -> (usize, std::ops::Range<usize>) {
    let around = ((to - 1) * stride + kernel).saturating_sub(from);
    let start = (at * stride) as isize - (around / 2) as isize;
    let inside = (-start).max(0) as usize..kernel.min((from as isize - start).max(0) as usize);
    ((start + inside.start as isize) as usize, inside)
}

#[inline(always)]
fn convolution<const FMA: bool>(step: &Step, from: &[f32], size: Shape, output: &mut [f32], shape: Shape) {
    let (inputs, outputs) = (size.channels, shape.channels);
    let block = inputs * outputs;
    for (at, out) in output.chunks_exact_mut(outputs).enumerate() {
        out.copy_from_slice(&step.biases);
        let (y, rows) = under(at / shape.width, size.height, shape.height, step.kernel, step.stride);
        let (x, columns) = under(at % shape.width, size.width, shape.width, step.kernel, step.stride);
        for (line, row) in rows.enumerate() {
            for (place, column) in columns.clone().enumerate() {
                let point = &from[((y + line) * size.width + x + place) * inputs..][..inputs];
                let weights = &step.weights[(row * step.kernel + column) * block..][..block];
                for (value, weights) in point.iter().zip(weights.chunks_exact(outputs)) {
                    add_scaled::<FMA>(out, weights, *value);
                }
            }
        }
    }
}

#[inline(always)]
fn depthwise<const FMA: bool>(step: &Step, from: &[f32], size: Shape, output: &mut [f32], shape: Shape) {
    let channels = shape.channels;
    for (at, out) in output.chunks_exact_mut(channels).enumerate() {
        out.copy_from_slice(&step.biases);
        let (y, rows) = under(at / shape.width, size.height, shape.height, step.kernel, step.stride);
        let (x, columns) = under(at % shape.width, size.width, shape.width, step.kernel, step.stride);
        for (line, row) in rows.enumerate() {
            for (place, column) in columns.clone().enumerate() {
                let point = &from[((y + line) * size.width + x + place) * channels..][..channels];
                let weights = &step.weights[(row * step.kernel + column) * channels..][..channels];
                for ((sum, value), weight) in out.iter_mut().zip(point).zip(weights) {
                    *sum = if FMA {
                        value.mul_add(*weight, *sum)
                    } else {
                        value * weight + *sum
                    };
                }
            }
        }
    }
}

#[inline(always)]
fn spread<const FMA: bool>(step: &Step, from: &[f32], size: Shape, output: &mut [f32], shape: Shape) {
    let (inputs, outputs) = (size.channels, shape.channels);
    let block = inputs * outputs;
    for (at, out) in output.chunks_exact_mut(outputs).enumerate() {
        out.copy_from_slice(&step.biases);
        let (y, x) = (at / shape.width, at % shape.width);
        let point = &from[(y / 2 * size.width + x / 2) * inputs..][..inputs];
        let weights = &step.weights[(y % 2 * 2 + x % 2) * block..][..block];
        for (value, weights) in point.iter().zip(weights.chunks_exact(outputs)) {
            add_scaled::<FMA>(out, weights, *value);
        }
    }
}

/// Points at the centres of their squares: each one is ¾ of the nearest and ¼ of the next.
#[inline(always)]
fn double(from: &[f32], size: Shape, output: &mut [f32], shape: Shape) {
    let channels = size.channels;
    let sides = |at: usize, last: usize| {
        let near = at / 2;
        let far = if at.is_multiple_of(2) {
            near.saturating_sub(1)
        } else {
            (near + 1).min(last)
        };
        (near, far)
    };
    for (at, out) in output.chunks_exact_mut(channels).enumerate() {
        let (y, far_y) = sides(at / shape.width, size.height - 1);
        let (x, far_x) = sides(at % shape.width, size.width - 1);
        let point = |y: usize, x: usize| &from[(y * size.width + x) * channels..][..channels];
        let (a, b, c, d) = (point(y, x), point(y, far_x), point(far_y, x), point(far_y, far_x));
        for (channel, out) in out.iter_mut().enumerate() {
            *out = 0.5625 * a[channel] + 0.1875 * (b[channel] + c[channel]) + 0.0625 * d[channel];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERSON: &[u8] = include_bytes!("../model/person.bin");

    #[test]
    fn half_floats() {
        for (bits, value) in [
            (0x3C00, 1.0),
            (0xC000, -2.0),
            (0x3555, 0.333_251_95),
            (0x0001, 2f32.powi(-24)),
        ] {
            assert_eq!(half(bits), value);
        }
    }

    #[test]
    fn a_damaged_file_is_refused_and_never_panics() {
        assert!(Network::load(PERSON).is_ok());
        assert!(Network::load(&[]).is_err());
        for cut in (0..PERSON.len()).step_by(997) {
            assert!(Network::load(&PERSON[..cut]).is_err(), "cut at {cut}");
        }
        for at in 0..2000 {
            let mut file = PERSON.to_vec();
            file[at] ^= 0x55;
            if let Ok(mut network) = Network::load(&file) {
                network.run();
            }
        }
    }

    /// The same answer with and without the wide instructions.
    #[test]
    fn both_ways_agree() {
        let mut network = Network::load(PERSON).unwrap();
        let picture = |network: &mut Network| {
            for (at, value) in network.input().iter_mut().enumerate() {
                *value = (at * 7919 % 1000) as f32 / 1000.0;
            }
        };
        picture(&mut network);
        let one = network.run().to_vec();
        network.wide = false;
        picture(&mut network);
        for (one, two) in one.iter().zip(network.run()) {
            assert!((one - two).abs() < 1e-3);
        }
    }
}
