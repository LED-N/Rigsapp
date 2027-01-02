//! The page shown before, while it leaves (`ui/motion.slint`), and the colour of the new one, that
//! spreads from where the user clicked (`ui/backdrop.slint`). Both are pictures kept for less than
//! half a second: nothing of them stays in memory, and nothing runs between two pages.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Global, Image, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode};

use crate::{AppWindow, Backdrop, Motion};

/// A little more than the page takes to leave.
const GONE: Duration = Duration::from_millis(450);
const SPREAD: Duration = Duration::from_millis(420);
const FRAME: Duration = Duration::from_millis(16);

thread_local! {
    static FORGET: Timer = Timer::default();
    static SPREADING: Timer = Timer::default();
    static STARTED: Cell<Option<Instant>> = const { Cell::new(None) };
    static TWO: RefCell<Option<[SharedPixelBuffer<Rgb8Pixel>; 2]>> = const { RefCell::new(None) };
}

pub fn connect(window: &AppWindow) {
    let weak = window.as_weak();
    window.global::<Motion>().on_taken(move || {
        let Some(window) = weak.upgrade() else { return };
        let Ok(shown) = window.window().take_snapshot() else {
            return;
        };
        // Over a picture of another size, what belongs to the page cannot be told apart.
        let Some(page) = behind(&window.global::<Backdrop>().get_page(), shown.width(), shown.height()) else {
            return;
        };
        window
            .global::<Motion>()
            .set_gone(Image::from_rgba8_premultiplied(alone(shown, &page)));
        let weak = window.as_weak();
        FORGET.with(|timer| {
            timer.start(TimerMode::SingleShot, GONE, move || {
                if let Some(window) = weak.upgrade() {
                    window.global::<Motion>().set_gone(Image::default());
                }
            });
        });
    });
}

fn behind(picture: &Image, width: u32, height: u32) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
    picture
        .to_rgb8()
        .filter(|picture| (picture.width(), picture.height()) == (width, height))
}

/// How dark a shadow makes `under` look like `pixel`; `None`: it is no shadow.
fn shade(pixel: Rgba8Pixel, under: Rgb8Pixel) -> Option<u8> {
    let most = under.r.max(under.g).max(under.b);
    let of = |pixel: u8, under: u8| i32::from(under) * 255 - i32::from(pixel) * 255;
    let dark = if most == under.r {
        of(pixel.r, under.r)
    } else if most == under.g {
        of(pixel.g, under.g)
    } else {
        of(pixel.b, under.b)
    } / i32::from(most.max(1));
    let same = |pixel: u8, under: u8| (i32::from(under) * (255 - dark) / 255 - i32::from(pixel)).abs() <= 2;
    let shadow =
        (1..=255).contains(&dark) && same(pixel.r, under.r) && same(pixel.g, under.g) && same(pixel.b, under.b);
    shadow.then_some(dark as u8)
}

/// The page without what is behind it: what is exactly the background shows nothing, and a shadow
/// on it is a shadow on any other.
fn alone(
    mut shown: SharedPixelBuffer<Rgba8Pixel>,
    page: &SharedPixelBuffer<Rgb8Pixel>,
) -> SharedPixelBuffer<Rgba8Pixel> {
    for (pixel, under) in shown.make_mut_slice().iter_mut().zip(page.as_slice()) {
        if (pixel.r, pixel.g, pixel.b) == (under.r, under.g, under.b) {
            *pixel = Rgba8Pixel::new(0, 0, 0, 0);
        } else if let Some(dark) = shade(*pixel, *under) {
            *pixel = Rgba8Pixel::new(0, 0, 0, dark);
        }
    }
    shown
}

/// `true`: the new background covers the one before from the last click on, by itself.
pub fn spread(window: &AppWindow, before: &Image, page: &Image) -> bool {
    let motion = window.global::<Motion>();
    if !motion.get_clicked() {
        return false;
    }
    motion.set_clicked(false);
    let (Some(before), Some(page)) = (before.to_rgb8(), page.to_rgb8()) else {
        return false;
    };
    if !motion.get_awake() || (before.width(), before.height()) != (page.width(), page.height()) {
        return false;
    }
    let scale = window.window().scale_factor();
    let from = (motion.get_click_x() * scale, motion.get_click_y() * scale);
    Backdrop::get(window).set_spread(Image::from_rgb8(before.clone()));
    TWO.set(Some([before, page]));
    STARTED.set(Some(Instant::now()));
    let weak = window.as_weak();
    SPREADING.with(|timer| {
        timer.start(TimerMode::Repeated, FRAME, move || {
            let Some(window) = weak.upgrade() else { return };
            let part = STARTED
                .get()
                .map_or(1.0, |started| started.elapsed().as_secs_f32() / SPREAD.as_secs_f32());
            let drawn = (part < 1.0)
                .then(|| TWO.with_borrow(|two| two.as_ref().map(|[before, page]| covered(before, page, from, part))))
                .flatten();
            if drawn.is_none() {
                SPREADING.with(Timer::stop);
                TWO.set(None);
            }
            Backdrop::get(&window).set_spread(drawn.map_or_else(Image::default, Image::from_rgb8));
        });
    });
    true
}

/// `page` inside a circle that reaches the farthest corner at 1, `before` around it.
fn covered(
    before: &SharedPixelBuffer<Rgb8Pixel>,
    page: &SharedPixelBuffer<Rgb8Pixel>,
    (x, y): (f32, f32),
    part: f32,
) -> SharedPixelBuffer<Rgb8Pixel> {
    let (width, height) = (before.width(), before.height());
    let far = x.max(width as f32 - x).hypot(y.max(height as f32 - y));
    let radius = far * (1.0 - (1.0 - part).powi(3));
    let mut drawn = before.clone();
    let row = width as usize;
    for (line, (to, new)) in drawn
        .make_mut_slice()
        .chunks_exact_mut(row)
        .zip(page.as_slice().chunks_exact(row))
        .enumerate()
    {
        let away = line as f32 + 0.5 - y;
        let half = (radius * radius - away * away).max(0.0).sqrt();
        let start = (x - half).clamp(0.0, width as f32) as usize;
        let end = (x + half).clamp(0.0, width as f32) as usize;
        if start < end {
            to[start..end].copy_from_slice(&new[start..end]);
        }
    }
    drawn
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(width: u32, height: u32, shade: u8) -> SharedPixelBuffer<Rgb8Pixel> {
        let mut picture = SharedPixelBuffer::new(width, height);
        picture.make_mut_slice().fill(Rgb8Pixel::new(shade, shade, shade));
        picture
    }

    #[test]
    fn the_new_colour_grows_from_the_click_to_every_corner() {
        let (before, page) = (plain(40, 20, 10), plain(40, 20, 90));
        let new = |part| {
            covered(&before, &page, (5.0, 5.0), part)
                .as_slice()
                .iter()
                .filter(|pixel| pixel.r == 90)
                .count()
        };
        assert_eq!(new(0.0), 0);
        assert!(new(0.1) > 0);
        assert!(new(0.1) < new(0.4));
        assert_eq!(new(1.0), 800);
    }

    #[test]
    fn only_what_is_over_the_background_leaves() {
        let page = plain(2, 1, 10);
        let mut shown = SharedPixelBuffer::<Rgba8Pixel>::new(2, 1);
        shown.make_mut_slice()[0] = Rgba8Pixel::new(10, 10, 10, 255);
        shown.make_mut_slice()[1] = Rgba8Pixel::new(200, 10, 10, 255);
        let left = alone(shown, &page);
        assert_eq!([left.as_slice()[0].a, left.as_slice()[1].a], [0, 255]);
    }

    #[test]
    fn a_shadow_leaves_as_a_shadow() {
        let blue = Rgb8Pixel::new(20, 80, 100);
        let half = Rgba8Pixel::new(10, 40, 50, 255);
        assert!(shade(half, blue).is_some_and(|dark| (125..=130).contains(&dark)));
        assert_eq!(shade(Rgba8Pixel::new(100, 40, 50, 255), blue), None);
        assert_eq!(shade(Rgba8Pixel::new(40, 90, 110, 255), blue), None);
    }
}
