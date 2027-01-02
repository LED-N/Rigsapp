//! The drawings of the devices as pictures: each is drawn once at its size, then only copied.
//! Hundreds of lines left to the window would all be looked at again each time anything moves on
//! the page, a level meter included.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use rigsapp_core::device_pictures::{self, Picture};
use slint::{Brush, Color, ComponentHandle, Image, Model, ModelExt, ModelRc, Rgba8Pixel, SharedPixelBuffer};

mod keyboards;

use crate::view::gear::{kind_of, model_name};
use crate::{AppWindow, Drawings, KeyCap, Paint, Theme, WirelessCard, drawings};

/// Around a drawing, in parts of its width: for its line and its contour (`margin` in
/// `model.slint`).
const MARGIN: f32 = 0.04;
/// Pictures kept: more than a full desk shows, and those of a window being resized go.
const KEPT: usize = 64;
/// How bright a key's name is at least, for a contrast of 4.5 on the lightest part of its cap
/// (`Shades.keycap`).
const LETTER_LUMINANCE: f32 = 0.46;

/// A shadow has no detail: drawn this wide, whatever the device's size.
const SHADE_WIDTH: i32 = 120;

#[derive(PartialEq, Eq, Hash)]
struct Key {
    id: String,
    width: u32,
    /// `None`: its contour alone.
    light: Option<u32>,
}

thread_local! {
    static PICTURES: RefCell<HashMap<Key, Image>> = RefCell::default();
}

pub fn connect(window: &AppWindow) {
    let drawings = window.global::<Drawings>();
    let weak = window.as_weak();
    drawings.on_picture(move |id, width, light| {
        let Some(window) = weak.upgrade() else {
            return Image::default();
        };
        let light_code = light.as_argb_encoded();
        kept(&id, width, Some(light_code), || {
            from_svg(&model(&window.global::<Paint>(), &id, width, light)?)
        })
    });
    let weak = window.as_weak();
    drawings.on_contour(move |id, width, thickness| {
        let Some(window) = weak.upgrade() else {
            return Image::default();
        };
        kept(&id, width, None, || {
            let picture = from_svg(&model(&window.global::<Paint>(), &id, width, Color::default())?)?;
            Some(contour(&picture, thickness))
        })
    });
    let shaded = window.as_weak();
    drawings.on_shade(move |id| {
        let Some(window) = shaded.upgrade() else {
            return Image::default();
        };
        kept(&format!("{id}/shade"), SHADE_WIDTH, None, || {
            let picture = from_svg(&model(&window.global::<Paint>(), &id, SHADE_WIDTH, Color::default())?)?;
            Some(shade(&picture))
        })
    });
    let weak = window.as_weak();
    drawings.on_letter(letter);
    let lit_window = window.as_weak();
    drawings.on_lit(move |id, keys, columns, rows, width, named| {
        lit_window
            .upgrade()
            .and_then(|window| {
                keyboards::lit(&window.global::<Paint>(), &id, width, named, |board| {
                    board.colours(&keys, [columns, rows])
                })
            })
            .map(Image::from_rgba8_premultiplied)
            .unwrap_or_default()
    });
    drawings.on_names(|id, keys, columns, rows| keyboards::names(&id, &keys, [columns, rows]));
    drawings.on_foot(|id| keyboards::foot(&id));
    drawings.on_spot(|id, keys, columns, rows, x, y| keyboards::spot(&id, &keys, [columns, rows], [x, y]));
    drawings.on_keys(move |keys, columns, rows, width, pixels| {
        weak.upgrade()
            .and_then(|window| {
                from_svg(&keyboard(
                    &window.global::<Paint>(),
                    &keys,
                    [columns, rows],
                    width,
                    pixels,
                )?)
            })
            .map(Image::from_rgba8_premultiplied)
            .unwrap_or_default()
    });
}

fn kept(
    id: &str,
    width: i32,
    light: Option<u32>,
    draw: impl FnOnce() -> Option<SharedPixelBuffer<Rgba8Pixel>>,
) -> Image {
    let key = Key {
        id: id.to_owned(),
        width: width.max(0).unsigned_abs(),
        light,
    };
    if let Some(known) = PICTURES.with_borrow(|pictures| pictures.get(&key).cloned()) {
        return known;
    }
    let picture = draw().map(Image::from_rgba8_premultiplied).unwrap_or_default();
    PICTURES.with_borrow_mut(|pictures| {
        if pictures.len() >= KEPT {
            pictures.clear();
        }
        pictures.insert(key, picture.clone());
    });
    picture
}

fn from_svg(svg: &str) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    Image::load_from_svg_data(svg.as_bytes()).ok()?.to_rgba8_premultiplied()
}

/// The drawing of a model, `width` pixels wide with its margins.
fn model(paint: &Paint, id: &str, width: i32, light: Color) -> Option<String> {
    let model = drawings::of(id).filter(|_| width > 0)?;
    let margin = MARGIN * model.width;
    let (across, down) = (model.width + 2.0 * margin, model.height + 2.0 * margin);
    let mut svg = Svg::new(width, [-margin, -margin, across, down]);
    for part in model.parts() {
        let material = i32::from(part.material);
        let own = Color::from_argb_encoded(0xFF00_0000 | part.colour);
        let fill = svg.paint(&paint.invoke_fill(material, own, light), part.bounds);
        let stroke = paint.invoke_stroke(material, own);
        let line = paint.invoke_line(material, part.line);
        svg.shape(&format!("<path d=\"{}\"", part.path), &fill, stroke, line);
    }
    Some(svg.end())
}

/// The longest side of the pictures left for the tray menu: enough at every scale of Windows.
const MENU_SIDE: f32 = 160.0;

/// Leaves the drawings of the wireless devices for the menu of the tray icon
/// (`device_pictures`): once for each while the window is open.
pub fn leave_for_menu(window: &AppWindow, cards: &[WirelessCard]) {
    thread_local! {
        static LEFT: RefCell<HashSet<String>> = RefCell::default();
    }
    for card in cards {
        if !LEFT.with_borrow_mut(|left| left.insert(card.name.to_string())) {
            continue;
        }
        if let Some(picture) = for_menu(window, &card.kind, &card.name) {
            // The menu has an icon for a device without a picture.
            if let Err(error) = device_pictures::save(&card.name, &picture) {
                crate::log::line(format_args!("Picture of {} not left for the menu: {error}", card.name));
            }
        }
    }
}

/// `None`: no drawing of its own, or a keyboard, too wide to be recognised that small.
pub fn for_menu(window: &AppWindow, kind: &str, name: &str) -> Option<Picture> {
    let kind = kind_of(Some(kind));
    let model = drawings::named(kind, model_name(name)).filter(|model| model.kind != "keyboard")?;
    // As `model` below draws it: its margins on every side.
    let margins = 2.0 * MARGIN * model.width;
    let (across, down) = (model.width + margins, model.height + margins);
    let width = MENU_SIDE * across / across.max(down);
    let light = window.global::<Theme>().get_ok();
    let picture = from_svg(&self::model(
        &window.global::<Paint>(),
        model.id,
        width.round() as i32,
        light,
    )?)?;
    Some(Picture {
        width: picture.width(),
        height: picture.height(),
        rgba: picture.as_bytes().to_vec(),
    })
}

/// A device in the dark, and its lights alone.
pub struct Unlit {
    /// Its lights off.
    pub picture: SharedPixelBuffer<Rgba8Pixel>,
    /// The same size, in its alpha: where it lights up.
    pub lights: SharedPixelBuffer<Rgba8Pixel>,
}

/// The drawing of a model without its margins, `width` pixels wide, its lights apart: what a
/// drawing shows in a bright colour of its own is a light (a keyboard's, a wheel, a logo).
/// A model drawn without any is lit all around.
pub fn unlit(paint: &Paint, id: &str, width: i32) -> Option<Unlit> {
    let model = drawings::of(id).filter(|_| width > 0)?;
    let (picture, mut lights) = apart(paint, model, width, 0.0, |_| true, is_light)?;
    let mut lit = 0_u64;
    for pixel in lights.as_slice() {
        lit += u64::from(pixel.a);
    }
    if lit < u64::from(lights.width() * lights.height()) * 255 / 400 {
        let around = contour(&picture, width as f32 / 90.0 + 1.0);
        for (pixel, line) in lights.make_mut_slice().iter_mut().zip(around.as_slice()) {
            pixel.a = pixel.a.max(line.a);
        }
    }
    Some(Unlit { picture, lights })
}

/// The parts of a drawing that are `seen`, their lights off, and where they light up (`Unlit`),
/// with `margin` around them, in the drawing's units.
fn apart(
    paint: &Paint,
    model: &drawings::Model,
    width: i32,
    margin: f32,
    seen: impl Fn(&drawings::Part) -> bool,
    lights_up: impl Fn(&drawings::Part) -> bool,
) -> Option<(SharedPixelBuffer<Rgba8Pixel>, SharedPixelBuffer<Rgba8Pixel>)> {
    let area = [
        -margin,
        -margin,
        model.width + 2.0 * margin,
        model.height + 2.0 * margin,
    ];
    let (mut dark, mut lights) = (Svg::new(width, area), Svg::new(width, area));
    let (white, black, none) = (
        Color::from_rgb_u8(255, 255, 255),
        Color::from_rgb_u8(0, 0, 0),
        Color::default(),
    );
    for part in model.parts().iter().filter(|part| seen(part)) {
        let material = i32::from(part.material);
        let own = Color::from_argb_encoded(0xFF00_0000 | part.colour);
        let light = lights_up(part);
        let own = if light { UNLIT } else { own };
        // The accent's place is a light too: painted as a colour of its own.
        let painted = if light && part.line == 0.0 {
            drawings::FILLED
        } else {
            material
        };
        let fill = paint.invoke_fill(painted, own, UNLIT);
        let stroke = paint.invoke_stroke(painted, own);
        let line = paint.invoke_line(painted, part.line);
        let shape = format!("<path d=\"{}\"", part.path);
        let drawn = dark.paint(&fill, part.bounds);
        dark.shape(&shape, &drawn, stroke, line);
        // What is drawn over a light hides it, unless one sees through.
        let mask = if light { white } else { black };
        let hides = |colour: Color| if colour.alpha() == 255 { mask } else { none };
        let fill = colour("fill", hides(fill.color()));
        lights.shape(&shape, &fill, hides(stroke), line);
    }
    let picture = from_svg(&dark.end())?;
    let mut lights = from_svg(&lights.end())?;
    for pixel in lights.make_mut_slice() {
        pixel.a = pixel.r;
    }
    Some((picture, lights))
}

/// A light that is off.
const UNLIT: Color = Color::from_rgb_u8(0x34, 0x37, 0x3A);

fn is_light(part: &drawings::Part) -> bool {
    match part.material {
        drawings::ACCENT | drawings::LED => true,
        material if i32::from(material) >= drawings::FILLED => {
            let [_, red, green, blue] = part.colour.to_be_bytes();
            let (least, most) = (red.min(green).min(blue), red.max(green).max(blue));
            most > 150 && f32::from(most - least) > 0.5 * f32::from(most)
        }
        _ => part.id.starts_with("zone-"),
    }
}

/// How bright a colour looks, from 0 to 1 (WCAG's relative luminance).
fn luminance(colour: Color) -> f32 {
    let part = |value: u8| {
        let value = f32::from(value) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(colour.red()) + 0.7152 * part(colour.green()) + 0.0722 * part(colour.blue())
}

/// What a key's name is written in under this light: blue or violet, as bright as they are on the
/// real key, can't be read on a dark cap, so white is mixed in until they can.
fn letter(light: Color) -> Color {
    let pale = |white: u8| {
        let mix = |part: u8| part + ((255 - u32::from(part)) * u32::from(white) / 100) as u8;
        Color::from_rgb_u8(mix(light.red()), mix(light.green()), mix(light.blue()))
    };
    (0..=100)
        .step_by(5)
        .map(pale)
        .find(|colour| luminance(*colour) >= LETTER_LUMINANCE)
        .unwrap_or(light)
}

/// A keyboard whose keys are known, `width` wide in the window's units, in their colours; their
/// letters are written over it.
fn keyboard(paint: &Paint, keys: &ModelRc<KeyCap>, layout: [f32; 2], width: f32, pixels: i32) -> Option<String> {
    let key = width / (layout[0] + 0.8);
    if pixels <= 0 || !key.is_finite() || key <= 0.0 {
        return None;
    }
    let height = key * (layout[1] + 0.8);
    let gap = (key * 0.05).max(1.0);
    let none = Color::default();
    let mut svg = Svg::new(pixels, [0.0, 0.0, width, height]);
    let board = [0.0, 0.0, width, height];
    let fill = svg.paint(&paint.invoke_fill(0, none, none), board);
    svg.rectangle(board, key * 0.3, &fill);
    let ink = svg.paint(&Brush::SolidColor(paint.invoke_stroke(1, none)), board);
    svg.rectangle(inside(board, key * 0.26), key * 0.14, &ink);
    let cap = paint.invoke_fill(17, none, none);
    // The keys may change one by one: this is drawn again then.
    keys.model_tracker().track_row_count_changes();
    for at in 0..keys.row_count() {
        let Some(one) = keys.row_data_tracked(at).filter(|one| one.placed) else {
            continue;
        };
        let place = [(one.x + 0.4) * key, (one.y + 0.4) * key, one.w * key, one.h * key];
        if one.lit {
            let light = svg.paint(&Brush::SolidColor(one.colour.with_alpha(0.42)), place);
            svg.rectangle(place, (key * 0.14).max(2.0), &light);
        }
        let top = inside(place, gap);
        let fill = svg.paint(&cap, top);
        svg.rectangle(top, (key * 0.12).max(2.0), &fill);
    }
    Some(svg.end())
}

fn inside([x, y, width, height]: [f32; 4], by: f32) -> [f32; 4] {
    [
        x + by,
        y + by,
        (width - 2.0 * by).max(0.0),
        (height - 2.0 * by).max(0.0),
    ]
}

/// Written for the renderer that Slint has for its own pictures.
struct Svg {
    text: String,
    gradients: usize,
}

impl Svg {
    fn new(pixels: i32, [x, y, width, height]: [f32; 4]) -> Self {
        let tall = (pixels as f32 * height / width).round().max(1.0);
        Self {
            text: format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{pixels}\" height=\"{tall}\" \
                 viewBox=\"{x} {y} {width} {height}\" preserveAspectRatio=\"none\">"
            ),
            gradients: 0,
        }
    }

    /// What fills a shape of these bounds, as attributes; the same gradients as the window's.
    fn paint(&mut self, brush: &Brush, [x, y, width, height]: [f32; 4]) -> String {
        let (tag, stops): (_, Vec<_>) = match brush {
            Brush::LinearGradient(gradient) => {
                let (across, up) = gradient.angle().to_radians().sin_cos();
                let half = ((width * across).abs() + (height * up).abs()) / 2.0;
                let (x, y) = (x + width / 2.0, y + height / 2.0);
                let line = format!(
                    "linearGradient x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"",
                    x - across * half,
                    y + up * half,
                    x + across * half,
                    y - up * half
                );
                (line, gradient.stops().collect())
            }
            Brush::RadialGradient(gradient) => {
                let circle = format!(
                    "radialGradient cx=\"{}\" cy=\"{}\" r=\"{}\"",
                    x + width / 2.0,
                    y + height / 2.0,
                    width.hypot(height) / 2.0
                );
                (circle, gradient.stops().collect())
            }
            plain => return colour("fill", plain.color()),
        };
        let id = self.gradients;
        self.gradients += 1;
        // Writing in a string does not fail.
        let _ = write!(self.text, "<{tag} id=\"g{id}\" gradientUnits=\"userSpaceOnUse\">");
        for stop in stops {
            let _ = write!(
                self.text,
                "<stop offset=\"{}\" {}/>",
                stop.position,
                colour("stop", stop.color)
            );
        }
        let name = tag.split(' ').next().unwrap_or_default();
        let _ = write!(self.text, "</{name}>");
        format!("fill=\"url(#g{id})\"")
    }

    fn shape(&mut self, shape: &str, fill: &str, stroke: Color, line: f32) {
        let _ = write!(self.text, "{shape} {fill}");
        if stroke.alpha() > 0 && line > 0.0 {
            let _ = write!(
                self.text,
                " {} stroke-width=\"{line}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"",
                colour("stroke", stroke)
            );
        }
        self.text.push_str("/>");
    }

    fn rectangle(&mut self, [x, y, width, height]: [f32; 4], radius: f32, fill: &str) {
        let shape = format!("<rect x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\" rx=\"{radius}\"");
        self.shape(&shape, fill, Color::default(), 0.0);
    }

    fn end(mut self) -> String {
        self.text.push_str("</svg>");
        self.text
    }
}

fn colour(what: &str, colour: Color) -> String {
    let (red, green, blue) = (colour.red(), colour.green(), colour.blue());
    let opacity = f32::from(colour.alpha()) / 255.0;
    let name = if what == "stop" { "stop-color" } else { what };
    format!("{name}=\"#{red:02X}{green:02X}{blue:02X}\" {what}-opacity=\"{opacity}\"")
}

/// The soft shadow of what a picture shows: with its margins, 0.16 of the drawing's width on each
/// side (`ModelDrawing.shaded`).
fn shade(picture: &SharedPixelBuffer<Rgba8Pixel>) -> SharedPixelBuffer<Rgba8Pixel> {
    let (width, height) = (picture.width() as usize, picture.height() as usize);
    let added = (width as f32 / (1.0 + 2.0 * MARGIN) * (0.16 - MARGIN)).round() as usize;
    let (across, down) = (width + 2 * added, height + 2 * added);
    let mut dark = vec![0.0_f32; across * down];
    for (at, pixel) in picture.as_slice().iter().enumerate() {
        dark[(at / width + added) * across + at % width + added] = f32::from(pixel.a) / 255.0;
    }
    // Three boxes make a bell.
    let reach = (added / 3).max(1);
    for _ in 0..3 {
        for (lines, length, step, next) in [(down, across, 1, across), (across, down, across, 1)] {
            for line in 0..lines {
                let from = line * next;
                let own: Vec<f32> = (0..length).map(|at| dark[from + at * step]).collect();
                let mut sum: f32 = own.iter().take(reach).sum();
                for at in 0..length {
                    sum += own.get(at + reach).copied().unwrap_or(0.0);
                    if at > reach {
                        sum -= own[at - reach - 1];
                    }
                    dark[from + at * step] = sum / (2 * reach + 1) as f32;
                }
            }
        }
    }
    let mut shadow = SharedPixelBuffer::new(across as u32, down as u32);
    for (pixel, dark) in shadow.make_mut_slice().iter_mut().zip(dark) {
        *pixel = Rgba8Pixel {
            a: (dark.clamp(0.0, 1.0) * 255.0 * 0.42) as u8,
            ..Rgba8Pixel::default()
        };
    }
    shadow
}

/// The line around what a picture shows, `thickness` pixels wide, white: the window colours it.
/// Not around the holes in it.
fn contour(picture: &SharedPixelBuffer<Rgba8Pixel>, thickness: f32) -> SharedPixelBuffer<Rgba8Pixel> {
    let (width, height) = (picture.width() as usize, picture.height() as usize);
    let solid: Vec<u8> = picture.as_slice().iter().map(|pixel| pixel.a).collect();
    let reach = thickness.ceil() as isize;
    let near: Vec<(isize, isize, f32)> = (-reach..=reach)
        .flat_map(|down| (-reach..=reach).map(move |across| (across, down)))
        .map(|(across, down)| {
            let far = (across as f32).hypot(down as f32);
            (across, down, (thickness + 0.5 - far).clamp(0.0, 1.0))
        })
        .filter(|(_, _, part)| *part > 0.0)
        .collect();
    let mut line = SharedPixelBuffer::new(picture.width(), picture.height());
    let pixels: &mut [Rgba8Pixel] = line.make_mut_slice();
    // From the corners inwards, until the device.
    let mut outside = vec![false; width * height];
    let mut next = vec![(0, 0)];
    while let Some((x, y)) = next.pop() {
        let at = y * width + x;
        if x >= width || y >= height || outside[at] {
            continue;
        }
        outside[at] = true;
        let own = solid[at];
        let around = near
            .iter()
            .filter_map(|(across, down, part)| {
                let x = x.checked_add_signed(*across).filter(|x| *x < width)?;
                let y = y.checked_add_signed(*down).filter(|y| *y < height)?;
                Some(f32::from(solid[y * width + x]) * part)
            })
            .fold(0.0, f32::max);
        let alpha = (around * (1.0 - f32::from(own) / 255.0)) as u8;
        pixels[at] = Rgba8Pixel::new(alpha, alpha, alpha, alpha);
        if own < 128 {
            next.extend([(x + 1, y), (x, y + 1)]);
            next.extend(x.checked_sub(1).map(|x| (x, y)));
            next.extend(y.checked_sub(1).map(|y| (x, y)));
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_contour_goes_around_and_not_in_the_holes() {
        let mut picture = SharedPixelBuffer::<Rgba8Pixel>::new(20, 20);
        for (at, pixel) in picture.make_mut_slice().iter_mut().enumerate() {
            let (x, y) = (at % 20, at / 20);
            let within = |from: usize, to: usize| (from..to).contains(&x) && (from..to).contains(&y);
            pixel.a = if within(5, 15) && !within(8, 12) { 255 } else { 0 };
        }
        let line = contour(&picture, 2.0);
        let at = |x: usize, y: usize| line.as_slice()[y * 20 + x].a;
        assert_eq!((at(4, 10), at(3, 10), at(1, 10)), (255, 127, 0));
        // On the device itself, then in its hole.
        assert_eq!((at(6, 10), at(8, 10), at(10, 10)), (0, 0, 0));
    }

    #[test]
    fn a_key_name_is_readable_under_any_light() {
        // The lightest part of a cap.
        let cap = luminance(Color::from_rgb_u8(0x41, 0x46, 0x4A));
        for light in [
            (0, 0, 255),
            (60, 0, 200),
            (255, 0, 0),
            (100, 0, 0),
            (0, 255, 0),
            (255, 255, 255),
        ] {
            let name = letter(Color::from_rgb_u8(light.0, light.1, light.2));
            assert!((luminance(name) + 0.05) / (cap + 0.05) >= 4.5, "{light:?}");
        }
        let green = Color::from_rgb_u8(0, 255, 0);
        assert_eq!(letter(green), green, "a light already readable is kept");
    }
}
