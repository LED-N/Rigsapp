//! Turns `drawings/<brand>/<id>.svg` into the table `src/drawings.rs` includes. The files are
//! ours and follow `drawings/README.md`: anything else in them stops the build.

use std::{collections::BTreeSet, fmt::Write, fs, io::Write as _, path::Path};

use flate2::{Compression, write::DeflateEncoder};

#[path = "src/outline.rs"]
mod outline;

/// What a part can be made of: its place here is what `Paint` in `ui/model.slint` paints by.
const MATERIALS: [&str; 28] = [
    "shell", "body", "palm", "part", "slot", "wheel", "ribs", "accent", "dark", "steel", "seam", "crease", "shine",
    "led", "round", "lens", "glint", "keys", "pale", "mesh", "gloss", "shade", "hit", "cable", "rubber", "white",
    "glow", "sheen",
];
/// Then those painted in a colour of their own.
const FILLED: usize = MATERIALS.len();
const LINE: usize = FILLED + 1;

pub fn build() {
    println!("cargo::rerun-if-changed=drawings");
    println!("cargo::rerun-if-changed=build_drawings.rs");
    let mut files = Vec::new();
    for brand in fs::read_dir("drawings").expect("drawings/") {
        let brand = brand.unwrap().path();
        if brand.is_dir() {
            files.extend(fs::read_dir(brand).unwrap().map(|file| file.unwrap().path()));
        }
    }
    files.sort_by_key(|file| file.file_stem().map(ToOwned::to_owned));
    let mut ids = BTreeSet::new();
    let mut table = String::new();
    for file in files
        .iter()
        .filter(|file| file.extension().is_some_and(|end| end == "svg"))
    {
        let id = file.file_stem().unwrap().to_str().unwrap();
        assert!(ids.insert(id.to_owned()), "{id} is drawn twice");
        model(&mut table, id, file);
    }
    let table = format!("static MODELS: [Model; {}] = [\n{table}];\n", ids.len());
    let out = std::env::var("OUT_DIR").unwrap();
    fs::write(Path::new(&out).join("drawings.rs"), table).unwrap();
}

pub fn packed(bytes: &[u8]) -> Vec<u8> {
    let mut packed = DeflateEncoder::new(Vec::new(), Compression::best());
    packed.write_all(bytes).unwrap();
    packed.finish().unwrap()
}

fn model(table: &mut String, id: &str, file: &Path) {
    let text = fs::read_to_string(file).unwrap();
    let wrong = |what: &str| -> ! { panic!("{}: {what}", file.display()) };
    let svg = tags(&text, "svg").next().unwrap_or_else(|| wrong("no <svg>"));
    let size: Vec<f32> = attribute(svg, "viewBox")
        .unwrap_or_else(|| wrong("no viewBox"))
        .split(' ')
        .filter_map(|number| number.parse().ok())
        .collect();
    let [0.0, 0.0, width, height] = size[..] else {
        wrong("viewBox is not \"0 0 W H\"")
    };
    let kind = attribute(svg, "data-kind").unwrap_or_else(|| wrong("no data-kind"));
    let aliases = attribute(svg, "data-names").unwrap_or_default().replace("&amp;", "&");
    let names: Vec<&str> = aliases.split('|').filter(|name| !name.is_empty()).collect();
    if names.iter().any(|name| name.to_lowercase() != *name) {
        wrong("data-names are not in lower case");
    }
    // The user chooses among the microphones: many do not say which one they are.
    let title = match kind {
        "microphone" => text
            .split_once("<title>")
            .and_then(|(_, rest)| rest.split_once("</title>"))
            .map_or_else(|| wrong("no <title>"), |(title, _)| title),
        _ => "",
    };
    let mut parts = String::new();
    for tag in tags(&text, "path") {
        let path = attribute(tag, "d").unwrap_or_else(|| wrong("a path without d"));
        if let Some(other) = path.chars().find(|c| c.is_alphabetic() && !"MLHVCZ".contains(*c)) {
            wrong(&format!("the path command {other}"));
        }
        let points = outline::points(path);
        if points.is_empty() || points.iter().any(|(x, y)| !x.is_finite() || !y.is_finite()) {
            wrong("an empty path");
        }
        let (material, colour) = match (
            attribute(tag, "class"),
            attribute(tag, "fill"),
            attribute(tag, "stroke"),
        ) {
            (Some(class), None, None) => (
                MATERIALS
                    .iter()
                    .position(|known| *known == class)
                    .unwrap_or_else(|| wrong(&format!("the material {class}"))),
                0,
            ),
            (None, Some(fill), None) => (FILLED, hex(fill).unwrap_or_else(|| wrong(fill))),
            (None, None, Some(stroke)) => (LINE, hex(stroke).unwrap_or_else(|| wrong(stroke))),
            _ => wrong("a path needs one of class, fill and stroke"),
        };
        let line: f32 = attribute(tag, "stroke-width").map_or(1.2, |width| width.parse().unwrap());
        // Its own box, a little larger so that a straight line has one: gradients fill it.
        let bound = |of: fn(&(f32, f32)) -> f32, pick: fn(f32, f32) -> f32| points.iter().map(of).reduce(pick).unwrap();
        let (left, right) = (
            bound(|p| p.0, f32::min).floor() - 1.0,
            bound(|p| p.0, f32::max).ceil() + 1.0,
        );
        let (top, bottom) = (
            bound(|p| p.1, f32::min).floor() - 1.0,
            bound(|p| p.1, f32::max).ceil() + 1.0,
        );
        writeln!(
            parts,
            "{}\t{material}\t{colour}\t{line}\t{left}\t{top}\t{}\t{}\t{}",
            attribute(tag, "id").unwrap_or_default(),
            right - left,
            bottom - top,
            steps(path),
        )
        .unwrap();
    }
    writeln!(
        table,
        "Model {{ id: {id:?}, kind: {kind:?}, names: &{names:?}, title: {title:?}, width: {width:?}, height: {height:?}, \
         packed: b\"{}\", parts: OnceLock::new() }},",
        packed(parts.as_bytes()).escape_ascii()
    )
    .unwrap();
}

/// A path as steps from one point to the next, in tenths: these pack six times smaller than the
/// path itself. `unpacked` in `src/drawings.rs` reads them.
fn steps(path: &str) -> String {
    let mut steps = String::new();
    let (mut x, mut y) = (0, 0);
    let mut rest = path;
    while let Some(command) = rest.chars().next() {
        rest = &rest[1..];
        let end = rest.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(rest.len());
        let numbers = rest[..end]
            .split([' ', ','])
            .filter(|number| !number.is_empty())
            .map(|number| (number.parse::<f32>().unwrap() * 10.0).round() as i32);
        steps.push(command);
        for (place, number) in numbers.enumerate() {
            let across = command == 'H' || (command != 'V' && place % 2 == 0);
            let from = if across { &mut x } else { &mut y };
            let space = if place == 0 { "" } else { " " };
            write!(steps, "{space}{}", number - *from).unwrap();
            *from = number;
        }
        rest = &rest[end..];
    }
    steps
}

fn hex(colour: &str) -> Option<u32> {
    let digits = colour.strip_prefix('#').filter(|digits| digits.len() == 6)?;
    u32::from_str_radix(digits, 16).ok()
}

/// What each `<name …>` of a file holds.
fn tags<'a>(text: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> {
    text.split('<')
        .filter_map(move |tag| tag.strip_prefix(name)?.strip_prefix(' ')?.split('>').next())
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let start = tag.match_indices(name).find(|(at, _)| {
        (*at == 0 || tag[..*at].ends_with(char::is_whitespace)) && tag[at + name.len()..].starts_with("=\"")
    })?;
    tag[start.0 + name.len() + 2..].split('"').next()
}
