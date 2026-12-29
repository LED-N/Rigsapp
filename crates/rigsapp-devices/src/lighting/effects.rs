//! Time-based colours shared by the software preview and Windows LampArray.
//! An effect never opens a device. Index order is only a fallback when a lamp
//! array does not provide usable physical coordinates.
use super::Paint;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Effect {
    #[default]
    Still,
    Breathe,
    Fade,
    Wave,
    Spectrum,
    Rain,
    Stars,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scene {
    pub paint: Paint,
    pub effect: Effect,
    pub seconds: u8,
    pub reverse: bool,
}

impl From<Paint> for Scene {
    fn from(paint: Paint) -> Self {
        Self {
            paint,
            effect: Effect::Still,
            seconds: 6,
            reverse: false,
        }
    }
}

impl Scene {
    pub const PERIODS: [u8; 6] = [2, 4, 6, 8, 12, 16];
    pub fn from_controls(paint: Paint, mode: i32, duration: i32, reverse: bool) -> Option<Self> {
        let effect = match mode {
            0 => Effect::Still,
            1 => Effect::Breathe,
            2 => Effect::Fade,
            3 => Effect::Wave,
            4 => Effect::Spectrum,
            5 => Effect::Rain,
            6 => Effect::Stars,
            _ => return None,
        };
        let seconds = *Self::PERIODS.get(usize::try_from(duration).ok()?)?;
        (paint.brightness <= 100).then_some(Self {
            paint,
            effect,
            seconds,
            reverse,
        })
    }

    /// The caller sets master brightness once on the device or preview surface.
    pub fn preview(self, index: u32, count: u32, milliseconds: u32) -> [u8; 3] {
        let p = Point::fallback(index, count);
        self.sample(p, self.phase(milliseconds.into()))
    }

    pub(super) fn phase(self, milliseconds: u64) -> f32 {
        let period = u64::from(self.seconds.max(1)) * 1000;
        (milliseconds % period) as f32 / period as f32
    }

    pub(super) fn sample(self, point: Point, time: f32) -> [u8; 3] {
        let [a, b] = [self.paint.from, self.paint.to];
        let mix = |f| lerp(a, b, f);
        let x = if self.reverse { 1. - point.x } else { point.x };
        let y = if self.reverse { 1. - point.y } else { point.y };
        let base = mix(x);
        match self.effect {
            Effect::Still => base,
            Effect::Breathe => lerp([0; 3], base, 0.1 + 0.9 * swell(time)),
            Effect::Fade => mix(swell(time)),
            Effect::Wave => mix(swell(x * 0.85 - time)),
            Effect::Spectrum => spectrum(x * 0.85 - time),
            // Deterministic columns. A key never flashes just because the renderer
            // missed a frame. The start and end of each cycle have equal values.
            Effect::Rain => {
                let col = (point.x * 17.).round() as u32;
                let t = (time + offset(col) - y * 0.42).rem_euclid(1.);
                let drop = if t < 0.46 { swell(t / 0.46).powi(3) } else { 0. };
                lerp(lerp([0; 3], a, 0.14), b, drop)
            }
            Effect::Stars => {
                let time = (time + offset(point.index)).rem_euclid(1.);
                lerp(lerp([0; 3], base, 0.09), base, swell(time).powi(9))
            }
        }
    }
}

fn swell(t: f32) -> f32 {
    (1. - (t * std::f32::consts::TAU).cos()) * 0.5
}

fn offset(index: u32) -> f32 {
    ((index as f64 + 0.5) * 0.618_033_988_75).fract() as f32
}

fn lerp(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    std::array::from_fn(|i| (f32::from(a[i]) * (1. - t) + f32::from(b[i]) * t).round() as u8)
}

fn spectrum(position: f32) -> [u8; 3] {
    const STOPS: [[u8; 3]; 7] = [
        [255, 26, 42],
        [255, 183, 15],
        [72, 255, 75],
        [15, 235, 254],
        [54, 74, 255],
        [230, 34, 246],
        [255, 26, 42],
    ];
    let sector = position.rem_euclid(1.) * 6.;
    let i = (sector as usize).min(5);
    lerp(STOPS[i], STOPS[i + 1], sector - i as f32)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Point {
    index: u32,
    x: f32,
    y: f32,
}

impl Point {
    fn fallback(index: u32, count: u32) -> Self {
        let last = count.saturating_sub(1).max(1);
        let f = index.min(last) as f32 / last as f32;
        Self { index, x: f, y: f }
    }
}

/// Normalize actual device coordinates once. Some firmware reports all lamps
/// at the origin, or supplies only a single useful axis.
#[cfg(any(windows, test))]
pub(super) fn layout(count: u32, positions: &[[f32; 2]]) -> Vec<Point> {
    let axis = |d: usize| {
        if positions.is_empty() || positions.len() != count as usize || positions.iter().any(|p| !p[d].is_finite()) {
            return None;
        }
        let min = positions.iter().map(|p| p[d]).fold(f32::INFINITY, f32::min);
        let max = positions.iter().map(|p| p[d]).fold(f32::NEG_INFINITY, f32::max);
        ((max - min).is_finite() && max > min).then_some((min, max - min))
    };
    let (a, b) = (axis(0), axis(1));
    (0..count)
        .map(|i| {
            let mut p = Point::fallback(i, count);
            let x = a.map(|(min, span)| (positions[i as usize][0] - min) / span);
            let y = b.map(|(min, span)| (positions[i as usize][1] - min) / span);
            p.x = x.or(y).unwrap_or(p.x);
            p.y = y.or(x).unwrap_or(p.y);
            p
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    const PAINT: Paint = Paint {
        from: [0, 0, 250],
        to: [200, 125, 10],
        brightness: 60,
    };

    #[test]
    fn layout_uses_positions_not_the_order_of_an_unsorted_keyboard() {
        let p = layout(3, &[[20., 60.], [50., 60.], [5., 30.]]);
        let scene = Scene::from(PAINT);
        assert_eq!(scene.sample(p[2], 0.), PAINT.from);
        assert_eq!(scene.sample(p[1], 0.), PAINT.to);
        assert_eq!(scene.sample(p[0], 0.), [67, 42, 170]);
        assert_eq!(p[1].y, 1.);
        let reverse = Scene { reverse: true, ..scene };
        assert_eq!(reverse.sample(p[2], 0.), PAINT.to);
        assert_eq!(reverse.sample(p[1], 0.), PAINT.from);
    }

    #[test]
    fn absent_or_degenerate_layout_falls_back_to_strip_or_valid_axis() {
        for p in [
            layout(2, &[]),
            layout(2, &[[1., 1.]; 2]),
            layout(2, &[[0., 0.], [f32::NAN, f32::INFINITY]]),
        ] {
            assert_eq!(p[0].x, 0.);
            assert_eq!(p[1].x, 1.);
        }
        let vertical = layout(2, &[[0., 40.], [0., 0.]]);
        assert_eq!(vertical[0].x, 1.);
        assert_eq!(vertical[1].x, 0.);
        assert!(layout(0, &[]).is_empty());
    }

    #[test]
    fn animations_are_periodic_even_on_one_led_and_never_depend_on_frame_rate() {
        let still = Scene::from(PAINT);
        assert_eq!(still.preview(0, 1, 13), PAINT.from);
        for effect in 1..=6 {
            for rate in 0..6 {
                let scene = Scene::from_controls(PAINT, effect, rate, false).unwrap();
                let period = u32::from(scene.seconds) * 1000;
                let start = scene.preview(0, 1, 0);
                assert_eq!(start, scene.preview(0, 1, period));
                assert!((1..16).any(|i| scene.preview(0, 1, i * period / 16) != start));
                assert_eq!(scene.preview(4, 8, 537), scene.preview(4, 8, period * 16 + 537));
            }
        }
        assert!(Scene::from_controls(PAINT, 7, 0, false).is_none());
        assert!(Scene::from_controls(PAINT, 1, -1, false).is_none());
    }
}
