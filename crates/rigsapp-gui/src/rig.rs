//! What the lights page and the parts of the PC are drawn on: the PC, open, its lights apart from it,
//! the lamps of the room, the devices beside it, and the cables their light runs along. A scene is
//! [`WIDTH`] by [`HEIGHT`], whatever the page gives it. No I/O.

use std::f32::consts::TAU;
use std::fmt::Write;

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::light_stage::{Cable, Device};
use crate::sprites::Unlit;
use crate::{Paint, drawings, sprites};

pub const WIDTH: f32 = 740.0;
pub const HEIGHT: f32 = 404.0;
/// Of the open PC: its width and height, and what it is drawn at on the scene.
pub const CASE: (f32, f32) = (400.0, 480.0);
const SHRUNK: f32 = 0.84;
/// Where the cable of each device leaves from.
const JOINT: (f32, f32) = (376.0, 204.0);
/// The blades of a fan, and the pictures it takes to put one in the place of the next.
const BLADES: u32 = 7;
const TURNS: u32 = 12;
/// Radians a second.
const SPIN: f32 = 5.0;

/// Where something is, and the room its name has, centred.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub name_width: f32,
}

type Picture = SharedPixelBuffer<Rgba8Pixel>;

/// The PC without its lights, in [`CASE`].
const TOWER: &str = r##"<defs><linearGradient id="g0" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="400" y2="470"><stop offset="0" stop-color="#3A3D45"/><stop offset="0.5" stop-color="#1D1F25"/><stop offset="1" stop-color="#131418"/></linearGradient><linearGradient id="g1" gradientUnits="userSpaceOnUse" x1="100" y1="36" x2="270" y2="354"><stop offset="0" stop-color="#23262E"/><stop offset="1" stop-color="#181A20"/></linearGradient><linearGradient id="g2" gradientUnits="userSpaceOnUse" x1="70" y1="214" x2="70" y2="260"><stop offset="0" stop-color="#4A4F5C"/><stop offset="1" stop-color="#2A2D36"/></linearGradient><linearGradient id="g3" gradientUnits="userSpaceOnUse" x1="0" y1="368" x2="0" y2="460"><stop offset="0" stop-color="#26282F"/><stop offset="1" stop-color="#17181D"/></linearGradient><linearGradient id="g4" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="300" y2="470"><stop offset="0" stop-color="#FFFFFF" stop-opacity="0.071"/><stop offset="0.5" stop-color="#FFFFFF" stop-opacity="0.012"/><stop offset="1" stop-color="#FFFFFF" stop-opacity="0"/></linearGradient></defs><rect x="0" y="0" width="400" height="470" rx="16" fill="url(#g0)" stroke="#565A64" stroke-width="2"/><rect x="10" y="10" width="380" height="450" rx="10" fill="#0C0D11" stroke="#000000" stroke-opacity="0.5" stroke-width="2"/><rect x="30" y="468" width="44" height="10" rx="4" fill="#15161A"/><rect x="330" y="468" width="44" height="10" rx="4" fill="#15161A"/><rect x="100" y="36" width="170" height="318" rx="6" fill="url(#g1)" stroke="#343843" stroke-width="2"/><rect x="112" y="48" width="34" height="14" rx="2" fill="#2D313B"/><rect x="149" y="119" width="22" height="8" rx="2" fill="#2D313B"/><rect x="186" y="190" width="22" height="14" rx="2" fill="#2D313B"/><rect x="223" y="261" width="34" height="8" rx="2" fill="#2D313B"/><rect x="128" y="52" width="22" height="14" rx="2" fill="#2D313B"/><rect x="165" y="123" width="22" height="8" rx="2" fill="#2D313B"/><rect x="202" y="194" width="34" height="14" rx="2" fill="#2D313B"/><rect x="239" y="265" width="22" height="8" rx="2" fill="#2D313B"/><rect x="144" y="56" width="22" height="14" rx="2" fill="#2D313B"/><rect x="106" y="40" width="54" height="40" rx="4" fill="#2E323D"/><rect x="104" y="86" width="26" height="80" rx="4" fill="#2E323D"/><rect x="116" y="180" width="98" height="16" rx="3" fill="#323743"/><rect x="116" y="284" width="98" height="18" rx="3" fill="#323743"/><rect x="264" y="48" width="4" height="30" rx="2" fill="#22252D"/><rect x="264" y="85" width="4" height="30" rx="2" fill="#22252D"/><rect x="264" y="122" width="4" height="30" rx="2" fill="#22252D"/><rect x="264" y="159" width="4" height="30" rx="2" fill="#22252D"/><rect x="264" y="196" width="4" height="30" rx="2" fill="#22252D"/><rect x="264" y="233" width="4" height="30" rx="2" fill="#22252D"/><rect x="264" y="270" width="4" height="30" rx="2" fill="#22252D"/><rect x="264" y="307" width="4" height="30" rx="2" fill="#22252D"/><rect x="280" y="28" width="88" height="88" rx="8" fill="#17191F" stroke="#333741" stroke-width="2"/><circle cx="324" cy="72" r="40" fill="#0E0F13"/><circle cx="324" cy="72" r="37" fill="none" stroke="#2A2D36" stroke-width="5"/><rect x="280" y="126" width="88" height="88" rx="8" fill="#17191F" stroke="#333741" stroke-width="2"/><circle cx="324" cy="170" r="40" fill="#0E0F13"/><circle cx="324" cy="170" r="37" fill="none" stroke="#2A2D36" stroke-width="5"/><rect x="280" y="224" width="88" height="88" rx="8" fill="#17191F" stroke="#333741" stroke-width="2"/><circle cx="324" cy="268" r="40" fill="#0E0F13"/><circle cx="324" cy="268" r="37" fill="none" stroke="#2A2D36" stroke-width="5"/><rect x="20" y="58" width="76" height="76" rx="8" fill="#17191F" stroke="#333741" stroke-width="2"/><circle cx="58" cy="96" r="34" fill="#0E0F13"/><circle cx="58" cy="96" r="31" fill="none" stroke="#2A2D36" stroke-width="5"/><path d="M165 104C160 40 210 30 278 24" fill="none" stroke="#08090B" stroke-width="11" stroke-linecap="round"/><path d="M165 104C160 40 210 30 278 24" fill="none" stroke="#2B2F38" stroke-width="3" stroke-linecap="round"/><path d="M185 104C184 40 230 30 278 37" fill="none" stroke="#08090B" stroke-width="11" stroke-linecap="round"/><path d="M185 104C184 40 230 30 278 37" fill="none" stroke="#2B2F38" stroke-width="3" stroke-linecap="round"/><circle cx="176" cy="118" r="32" fill="#14161B"/><circle cx="176" cy="118" r="27" fill="none" stroke="#333842" stroke-width="5"/><circle cx="176" cy="118" r="20" fill="#1C1F25"/><rect x="220" y="78" width="7" height="90" rx="2" fill="#3A3F4B"/><rect x="220" y="72" width="7" height="54" rx="2" fill="#333842"/><rect x="230" y="78" width="7" height="90" rx="2" fill="#3A3F4B"/><rect x="230" y="72" width="7" height="54" rx="2" fill="#333842"/><rect x="240" y="78" width="7" height="90" rx="2" fill="#3A3F4B"/><rect x="240" y="72" width="7" height="54" rx="2" fill="#333842"/><rect x="250" y="78" width="7" height="90" rx="2" fill="#3A3F4B"/><rect x="250" y="72" width="7" height="54" rx="2" fill="#333842"/><rect x="70" y="214" width="196" height="46" rx="6" fill="url(#g2)" stroke="#5B606D" stroke-width="2"/><rect x="80" y="222" width="140" height="8" rx="3" fill="#1B1D23"/><rect x="80" y="236" width="90" height="4" rx="2" fill="#6A707E"/><rect x="74" y="252" width="190" height="6" rx="3" fill="#333842"/><rect x="262" y="222" width="8" height="30" rx="2" fill="#8A8F9C"/><rect x="10" y="368" width="380" height="92" rx="8" fill="url(#g3)" stroke="#363A44" stroke-width="2"/><rect x="296" y="404" width="70" height="4" rx="2" fill="#3D414C"/><rect x="296" y="414" width="46" height="4" rx="2" fill="#3D414C"/><rect x="24" y="357" width="352" height="6" rx="3" fill="#22252D"/><path d="M10 10H210L60 460H10z" fill="url(#g4)"/>"##;

/// What lights up in the PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The strips, and the fan at the back.
    Board,
    /// The same, with the fans at the front.
    Whole,
    Front,
    Back,
    Strips,
    Processor,
    Memory,
    Graphics,
}

impl Part {
    /// Left, top, width and height of what stands for it, in [`CASE`].
    pub fn place(self) -> [f32; 4] {
        match self {
            Self::Board | Self::Whole | Self::Strips => [100.0, 36.0, 170.0, 318.0],
            Self::Front => [278.0, 22.0, 92.0, 300.0],
            Self::Back => [16.0, 54.0, 84.0, 84.0],
            Self::Processor => [142.0, 84.0, 68.0, 68.0],
            Self::Memory => [216.0, 70.0, 44.0, 104.0],
            Self::Graphics => [70.0, 214.0, 196.0, 52.0],
        }
    }

    /// Everything it lights, in [`CASE`].
    fn area(self) -> [f32; 4] {
        match self {
            Self::Board | Self::Strips => [16.0, 40.0, 362.0, 330.0],
            Self::Whole => [16.0, 20.0, 362.0, 350.0],
            other => other.place(),
        }
    }

    /// Its lights, white; its fans turned by `turn` of a blade.
    fn lights(self, turn: f32) -> String {
        let mut out = String::new();
        let mut add = |piece: &str| out.push_str(piece);
        if matches!(self, Self::Board | Self::Whole | Self::Strips) {
            for at in 0..8 {
                add(&format!(
                    r#"<rect x="264" y="{}" width="4" height="30" rx="2"/>"#,
                    48 + at * 37
                ));
            }
            add(r#"<rect x="24" y="357" width="352" height="6" rx="3"/>"#);
        }
        if matches!(self, Self::Board | Self::Whole | Self::Back) {
            add(&fan(58.0, 96.0, 34.0, turn));
        }
        if matches!(self, Self::Front | Self::Whole) {
            for y in [72.0, 170.0, 268.0] {
                add(&fan(324.0, y, 40.0, turn));
            }
        }
        match self {
            Self::Processor => add(
                r#"<circle cx="176" cy="118" r="27" fill="none" stroke="white" stroke-width="5"/><circle cx="176" cy="118" r="20" fill-opacity=".22"/>"#,
            ),
            Self::Memory => {
                for at in 0..4 {
                    add(&format!(
                        r#"<rect x="{}" y="72" width="7" height="54" rx="2"/>"#,
                        220 + at * 10
                    ));
                }
            }
            Self::Graphics => add(r#"<rect x="74" y="252" width="190" height="6" rx="3"/>"#),
            _ => {}
        }
        out
    }

    fn has_fans(self) -> bool {
        matches!(self, Self::Board | Self::Whole | Self::Front | Self::Back)
    }
}

/// The ring of a fan, and its blades, which shine less.
fn fan(x: f32, y: f32, radius: f32, turn: f32) -> String {
    let mut out = format!(
        r#"<circle cx="{x}" cy="{y}" r="{}" fill="none" stroke="white" stroke-width="5"/><g fill-opacity=".36">"#,
        radius - 3.0
    );
    let at = |part: f32| part * radius;
    for blade in 0..BLADES {
        let _ = write!(
            out,
            r#"<path transform="translate({x} {y}) rotate({})" d="M5-6Q{} {} {} {}Q{} {} 6 7z"/>"#,
            (blade as f32 + turn) * 360.0 / BLADES as f32,
            at(0.52),
            at(-0.5),
            at(0.8),
            at(-0.2),
            at(0.72),
            at(0.1)
        );
    }
    out + "</g>"
}

/// A lamp that hangs, or the strip, lit or not: its picture, then its lights.
fn lamp(x: f32, strip: bool) -> [String; 2] {
    if strip {
        return [
            r##"<rect x="606" y="82" width="134" height="22" rx="8" fill="#22252E"/><rect x="612" y="88" width="122" height="10" rx="4" fill="#33363F"/>"##.to_owned(),
            r#"<rect x="612" y="88" width="122" height="10" rx="4"/>"#.to_owned(),
        ];
    }
    let bulb = "M-13 30C-13 18-29 12-29-6A29 29 0 0 1 29-6C29 12 13 18 13 30z";
    let put = format!(r#"<g transform="translate({x} 92) scale(.92) rotate(180)">"#);
    [
        format!(
            r##"<path d="M{x} 8V44" stroke="#3A3F4D" stroke-width="3"/>{put}<path fill="#3B3F4B" d="{bulb}"/><rect x="-13" y="31" width="26" height="18" rx="3" fill="#A3A8B4"/><path fill="#5D626F" d="M-13 36h26v2h-26zM-13 42h26v2h-26z"/></g>"##
        ),
        format!(
            r#"<radialGradient id="glow"><stop stop-color="white" stop-opacity=".36"/><stop offset="1" stop-color="white" stop-opacity="0"/></radialGradient>{put}<circle r="62" fill="url(#glow)"/><path fill-opacity=".75" d="{bulb}"/><ellipse cx="-11" cy="-15" rx="6" ry="10" transform="rotate(34 -11 -15)" fill-opacity=".3"/></g>"#
        ),
    ]
}

fn painted(body: &str, [left, top, wide, tall]: [f32; 4], (width, height): (u32, u32)) -> Option<Picture> {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="{left} {top} {wide} {tall}" preserveAspectRatio="none" fill="white">{body}</svg>"#
    );
    Image::load_from_svg_data(svg.as_bytes()).ok()?.to_rgba8_premultiplied()
}

/// What a scene shows, beside the PC.
#[derive(Clone)]
pub enum Piece {
    Case(Part),
    /// How many lamps hang, and whether there is a strip.
    Lamps(usize, bool),
    Model(&'static drawings::Model),
    /// It follows, and nothing shows it.
    Nothing,
}

impl Piece {
    /// To tell whether the scene is another one.
    pub fn name(&self) -> String {
        match self {
            Self::Case(part) => format!("{part:?}"),
            Self::Lamps(hung, strip) => format!("lamps {hung} {strip}"),
            Self::Model(model) => model.id.to_owned(),
            Self::Nothing => String::new(),
        }
    }

    /// Whether it lies on the desk, and its largest size beside the PC.
    fn room(&self) -> Option<(bool, f32, f32)> {
        match self {
            Self::Lamps(hung, strip) => Some((false, *hung as f32 * 100.0 + if *strip { 138.0 } else { 0.0 }, 138.0)),
            Self::Model(model) => {
                let shape = model.width / model.height;
                let (lies, width, height): (_, f32, f32) = match (model.kind, shape > 1.3) {
                    ("keyboard", _) => (true, 332.0, 192.0),
                    ("mouse", _) => (true, 110.0, 148.0),
                    (_, true) => (false, 170.0, 110.0),
                    _ => (false, 124.0, 142.0),
                };
                let width = width.min(height * shape);
                Some((lies, width, width / shape))
            }
            _ => None,
        }
    }
}

/// Where each piece stands on the scene; `None`: it is not on it.
pub fn arrange(pieces: &[Piece]) -> Vec<Option<[f32; 4]>> {
    let case = pieces.iter().any(|piece| matches!(piece, Piece::Case(_)));
    let (left, right) = if case {
        (396.0, WIDTH - 2.0)
    } else {
        (24.0, WIDTH - 24.0)
    };
    let mut places: Vec<Option<[f32; 4]>> = (pieces.iter())
        .map(|piece| match piece {
            Piece::Case(part) => {
                let [x, y, width, height] = part.place();
                Some([x * SHRUNK, y * SHRUNK, width * SHRUNK, height * SHRUNK])
            }
            _ => None,
        })
        .collect();
    let row = |lies: bool| -> Vec<usize> {
        let mut row: Vec<usize> = (0..pieces.len())
            .filter(|&at| pieces[at].room().is_some_and(|room| room.0 == lies))
            .collect();
        // The lamps hang before the others, the keyboard lies before the mouse.
        row.sort_by_key(|&at| match &pieces[at] {
            Piece::Lamps(..) => 0,
            Piece::Model(model) if model.kind == "keyboard" => 1,
            _ => 2,
        });
        row
    };
    let (above, below) = (row(false), row(true));
    let alone = above.is_empty() || below.is_empty();
    for (row, middle) in [(above, 80.0), (below, 306.0)] {
        let middle = if alone { 196.0 } else { middle };
        let size = |at: usize| {
            pieces[at]
                .room()
                .map_or((0.0, 0.0), |(_, width, height)| (width, height))
        };
        let gap = 18.0;
        let taken: f32 = row.iter().map(|&at| size(at).0).sum();
        let gaps = gap * row.len().saturating_sub(1) as f32;
        let most = if case {
            1.0
        } else if alone {
            1.7
        } else {
            1.15
        };
        let scale = ((right - left - gaps) / taken.max(1.0)).clamp(0.1, most);
        let mut x = left + (right - left - gaps - taken * scale) / 2.0;
        for at in row {
            let (width, height) = size(at);
            let (width, height) = (width * scale, height * scale);
            places[at] = Some([x, middle - height / 2.0, width, height]);
            x += width + gap;
        }
    }
    places
}

/// The cables from the PC to what stands beside it, each with the piece whose light runs along it.
fn cables(pieces: &[Piece], places: &[Option<[f32; 4]>]) -> Vec<(usize, Vec<(f32, f32)>)> {
    let Some(case) = pieces.iter().position(|piece| matches!(piece, Piece::Case(_))) else {
        return Vec::new();
    };
    let (x, y) = JOINT;
    let mut cables = vec![(case, vec![(CASE.0 * SHRUNK, y), (x, y)])];
    for (at, place) in places.iter().enumerate() {
        let (Some([left, top, width, height]), false) = (place, matches!(pieces[at], Piece::Case(_))) else {
            continue;
        };
        let middle = top + height / 2.0;
        let path = if *left < x + 90.0 {
            vec![(x, y), (x, middle), (left - 6.0, middle)]
        } else {
            let across = left + width / 2.0;
            let end = if middle < y { top + height + 6.0 } else { top - 6.0 };
            vec![(x, y), (across, y), (across, end)]
        };
        cables.push((at, path));
    }
    cables
}

/// A scene, ready to be lit.
pub struct Rig {
    pub size: (usize, usize),
    /// What never lights up, and where.
    pub ground: Option<(usize, usize, Picture)>,
    /// In the order of the pieces.
    pub devices: Vec<Device>,
    pub cables: Vec<Cable>,
    pub places: Vec<Place>,
}

/// In pixels: each part's place, whole, so that its lights fall on it.
fn whole([x, y, width, height]: [f32; 4], scale: f32) -> (usize, usize, u32, u32) {
    let (left, top) = ((x * scale).round(), (y * scale).round());
    (
        left as usize,
        top as usize,
        ((x + width) * scale).round().max(left + 1.0) as u32 - left as u32,
        ((y + height) * scale).round().max(top + 1.0) as u32 - top as u32,
    )
}

/// The PC and its lights, `scale` pixels for one of its units.
fn tower(part: Part, scale: f32) -> Option<Device> {
    let area = part.area();
    let (left, top, width, height) = whole(area, scale);
    // What it covers once on whole pixels.
    let covered = [
        left as f32 / scale,
        top as f32 / scale,
        width as f32 / scale,
        height as f32 / scale,
    ];
    let count = if part.has_fans() { TURNS } else { 1 };
    let mut turns = (0..count)
        .map(|turn| painted(&part.lights(turn as f32 / TURNS as f32), covered, (width, height)))
        .collect::<Option<Vec<_>>>()?;
    let lights = turns.remove(0);
    Some(Device {
        left,
        top,
        drawing: Unlit {
            picture: Picture::new(width, height),
            lights,
        },
        turns,
    })
}

/// How long between two of the pictures of a fan.
pub fn turn(seconds: f32, count: usize) -> usize {
    let blades = seconds * SPIN / TAU * BLADES as f32;
    (blades.rem_euclid(1.0) * count as f32) as usize % count.max(1)
}

fn ground(scale: f32) -> Option<(usize, usize, Picture)> {
    let (left, top, width, height) = whole([0.0, 0.0, CASE.0, CASE.1], scale);
    Some((left, top, painted(TOWER, [0.0, 0.0, CASE.0, CASE.1], (width, height))?))
}

/// The scene of these pieces, `scale` pixels for one of its units.
pub fn build(paint: &Paint, pieces: &[Piece], scale: f32, cabled: bool) -> Option<Rig> {
    let size = ((WIDTH * scale).round() as usize, (HEIGHT * scale).ceil() as usize + 2);
    let places = arrange(pieces);
    let mut devices = Vec::new();
    for (piece, place) in pieces.iter().zip(&places) {
        let nothing = || Device {
            left: 0,
            top: 0,
            drawing: Unlit {
                picture: Picture::new(1, 1),
                lights: Picture::new(1, 1),
            },
            turns: Vec::new(),
        };
        devices.push(match (piece, place) {
            (Piece::Case(part), _) => tower(*part, scale * SHRUNK)?,
            (Piece::Model(model), Some(place)) => {
                let (left, top, width, _) = whole(*place, scale);
                Device {
                    left,
                    top,
                    drawing: sprites::unlit(paint, model.id, width as i32)?,
                    turns: Vec::new(),
                }
            }
            (Piece::Lamps(hung, strip), Some(place)) => {
                let (left, top, width, height) = whole(*place, scale);
                // They are drawn 100 apart from 402, the strip at 602.
                let own = [
                    402.0,
                    14.0,
                    (*hung as f32) * 100.0 + if *strip { 138.0 } else { 0.0 },
                    138.0,
                ];
                let (mut picture, mut lights) = (String::new(), String::new());
                for at in 0..*hung {
                    let [drawn, lit] = lamp(452.0 + at as f32 * 100.0, false);
                    picture += &drawn;
                    lights += &lit;
                }
                if *strip {
                    let [drawn, lit] = lamp(0.0, true);
                    let moved = -((2 - (*hung).min(2)) as f32) * 100.0;
                    let _ = write!(picture, r#"<g transform="translate({moved})">{drawn}</g>"#);
                    let _ = write!(lights, r#"<g transform="translate({moved})">{lit}</g>"#);
                }
                Device {
                    left,
                    top,
                    drawing: Unlit {
                        picture: painted(&picture, own, (width, height))?,
                        lights: painted(&lights, own, (width, height))?,
                    },
                    turns: Vec::new(),
                }
            }
            _ => nothing(),
        });
    }
    // Nothing goes past the picture, whatever was rounded.
    let kept = |device: &Device| {
        device.left + device.drawing.picture.width() as usize <= size.0
            && device.top + device.drawing.picture.height() as usize <= size.1
    };
    if !devices.iter().all(kept) {
        return None;
    }
    let case = pieces.iter().any(|piece| matches!(piece, Piece::Case(_)));
    Some(Rig {
        size,
        ground: if case { Some(ground(scale * SHRUNK)?) } else { None },
        devices,
        cables: if cabled { cables(pieces, &places) } else { Vec::new() }
            .into_iter()
            .map(|(device, path)| Cable {
                device,
                path: path.into_iter().map(|(x, y)| (x * scale, y * scale)).collect(),
                thick: 5.0 * scale,
            })
            .collect(),
        places: places
            .into_iter()
            .map(|place| {
                let [x, y, width, height] = place.unwrap_or_default();
                Place {
                    x,
                    y,
                    width,
                    height,
                    name_width: width,
                }
            })
            .collect(),
    })
}

/// Of a lamp's card, on the same scene: what is from one to the next, and its picture there.
pub const CARD: (f32, f32) = (188.0, 312.0);
const CARDS: usize = 4;
const PORTRAIT: [f32; 4] = [17.0, 10.0, 142.0, 150.0];

/// How the lamp of a card is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Portrait {
    Hangs,
    Stands,
    /// A strip, behind a screen.
    Strip,
    /// Its own drawing.
    Model(&'static str),
}

/// A lamp, in a square of 300: its picture, then its lights.
fn portrait(hangs: bool, strip: bool) -> [String; 2] {
    if strip {
        return [
            r##"<rect x="70" y="70" width="160" height="104" rx="8" fill="#22252E"/><rect x="80" y="80" width="140" height="84" rx="4" fill="#0E0F13"/><rect x="62" y="186" width="176" height="9" rx="4" fill="#3B3F4B"/><rect x="140" y="196" width="20" height="24" rx="2" fill="#22252E"/>"##.to_owned(),
            r#"<rect x="62" y="186" width="176" height="9" rx="4"/>"#.to_owned(),
        ];
    }
    // As on the scene, without its wire, and larger.
    let [picture, lights] = lamp(0.0, false).map(|drawn| {
        let up = if hangs { "" } else { "rotate(180)" };
        format!(r#"<g transform="translate(150 150) {up} scale(2.065) translate(0 -92)">{drawn}</g>"#)
    });
    [
        picture.replace(r##"<path d="M0 8V44" stroke="#3A3F4D" stroke-width="3"/>"##, ""),
        lights,
    ]
}

/// The lamps of the room, four to a row.
pub fn cards(paint: &Paint, lamps: &[Portrait], scale: f32) -> Option<Rig> {
    let rows = lamps.len().div_ceil(CARDS).max(1) as f32;
    let size = (
        (WIDTH * scale).round() as usize,
        (rows * CARD.1 * scale).round() as usize,
    );
    let mut devices = Vec::new();
    let mut places = Vec::new();
    for (at, lamp) in lamps.iter().enumerate() {
        let (x, y) = ((at % CARDS) as f32 * CARD.0, (at / CARDS) as f32 * CARD.1);
        let [left, top, wide, tall] = PORTRAIT;
        let (left, top, width, height) = whole([x + left, y + top, wide, tall], scale);
        let (left, top, drawing) = match lamp {
            Portrait::Model(id) => {
                let model = drawings::of(id)?;
                let share = (110.0 / model.width).min(110.0 / model.height) * scale;
                let (wide, tall) = (model.width * share, model.height * share);
                (
                    left + (width as f32 - wide).max(0.0) as usize / 2,
                    top + (height as f32 - tall).max(0.0) as usize / 2,
                    sprites::unlit(paint, id, wide as i32)?,
                )
            }
            _ => {
                let [picture, lights] = portrait(*lamp == Portrait::Hangs, *lamp == Portrait::Strip);
                let own = [0.0, 0.0, 300.0, 300.0];
                let drawing = Unlit {
                    picture: painted(&picture, own, (width, height))?,
                    lights: painted(&lights, own, (width, height))?,
                };
                (left, top, drawing)
            }
        };
        devices.push(Device {
            left,
            top,
            drawing,
            turns: Vec::new(),
        });
        places.push(Place {
            x,
            y,
            width: CARD.0 - 12.0,
            height: CARD.1 - 12.0,
            name_width: CARD.0 - 40.0,
        });
    }
    Some(Rig {
        size,
        ground: None,
        devices,
        cables: Vec::new(),
        places,
    })
}

/// The PC alone, for its parts.
pub fn open_case(parts: &[Part], scale: f32) -> Option<Rig> {
    let mut devices = Vec::new();
    for part in parts {
        devices.push(tower(*part, scale)?);
    }
    let size = (
        (CASE.0 * scale).round() as usize + 1,
        (CASE.1 * scale).round() as usize + 1,
    );
    Some(Rig {
        size,
        ground: Some(ground(scale)?),
        devices,
        cables: Vec::new(),
        places: (parts.iter().map(|part| part.place()))
            .map(|[x, y, width, height]| Place {
                x,
                y,
                width,
                height,
                name_width: width,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str) -> Piece {
        Piece::Model(drawings::of(id).unwrap())
    }

    #[test]
    fn nothing_stands_on_something_else() {
        let scenes = [
            vec![Piece::Case(Part::Whole), model("any-keyboard"), Piece::Lamps(2, true)],
            vec![
                Piece::Case(Part::Front),
                Piece::Case(Part::Board),
                model("any-keyboard"),
                model("any-mouse"),
                model("any-headset"),
                Piece::Lamps(1, false),
                Piece::Nothing,
            ],
            vec![model("any-mouse")],
        ];
        for pieces in scenes {
            let places = arrange(&pieces);
            let case = pieces.iter().any(|piece| matches!(piece, Piece::Case(_)));
            let beside: Vec<[f32; 4]> = (pieces.iter().zip(&places))
                .filter(|(piece, _)| !matches!(piece, Piece::Case(_)))
                .filter_map(|(_, place)| *place)
                .collect();
            for (at, [x, y, width, height]) in beside.iter().enumerate() {
                assert!(*x >= if case { CASE.0 * SHRUNK } else { 0.0 } && x + width <= WIDTH);
                assert!(*y >= 0.0 && y + height <= HEIGHT, "{y} {height}");
                for [x2, y2, width2, height2] in &beside[at + 1..] {
                    assert!(x + width <= *x2 || x2 + width2 <= *x || y + height <= *y2 || y2 + height2 <= *y);
                }
            }
        }
    }

    #[test]
    fn a_fan_goes_round_and_its_lights_stay_in_the_case() {
        let front = tower(Part::Front, 0.7).unwrap();
        assert_eq!(front.turns.len(), TURNS as usize - 1);
        assert_ne!(front.turns[3].as_bytes(), front.drawing.lights.as_bytes());
        let seen: Vec<usize> = (0..40).map(|at| turn(at as f32 * 0.066, TURNS as usize)).collect();
        assert!(seen.iter().all(|&turn| turn < TURNS as usize) && seen.windows(2).any(|two| two[0] != two[1]));
        for part in [Part::Whole, Part::Processor, Part::Memory, Part::Graphics, Part::Strips] {
            let device = tower(part, 1.1).unwrap();
            assert!(device.drawing.lights.as_slice().iter().any(|pixel| pixel.a > 200));
            assert!((device.left + device.drawing.lights.width() as usize) as f32 <= CASE.0 * 1.1 + 1.0);
        }
    }
}
