use super::*;

const BLACK: [u8; 3] = [0; 3];
const EMPTY: [u8; 3] = [0x28; 3];

/// A window with a game's drawings on a grid of `scale` points.
struct Window {
    width: u32,
    height: u32,
    scale: u32,
    points: Vec<[u8; 4]>,
}

impl Window {
    /// Of a picture that is nothing in particular.
    fn new(width: u32, height: u32, scale: u32) -> Self {
        let points = (0..width * height)
            .map(|at| {
                let noise = (at.wrapping_mul(2_654_435_761) >> 24) as u8;
                [noise / 2, noise, noise / 3 + 60, 0]
            })
            .collect();
        Self {
            width,
            height,
            scale,
            points,
        }
    }

    fn dot(&mut self, x: i32, y: i32, [red, green, blue]: [u8; 3]) {
        for row in 0..self.scale {
            for column in 0..self.scale {
                let (x, y) = (x as u32 * self.scale + column, y as u32 * self.scale + row);
                if x < self.width && y < self.height {
                    self.points[(y * self.width + x) as usize] = [blue, green, red, 0];
                }
            }
        }
    }

    /// `#`: the outline, `.`: grey when empty, `<` and `>`: the halves.
    fn draw(&mut self, x: i32, y: i32, shape: &[&str; 9], outline: [u8; 3], fill: [Option<[u8; 3]>; 2]) {
        for (row, line) in shape.iter().enumerate() {
            for (column, dot) in line.chars().enumerate() {
                let colour = match dot {
                    '#' => outline,
                    '.' => EMPTY,
                    '<' => fill[0].unwrap_or(EMPTY),
                    '>' => fill[1].unwrap_or(EMPTY),
                    _ => continue,
                };
                self.dot(x + column as i32, y + row as i32, colour);
            }
        }
    }

    /// The player's hearts, food and experience, in halves and in points of the bar.
    fn player(&mut self, above: i32, hearts: i32, food: i32, experience: i32, outline: [u8; 3], jumps: &[i32]) {
        const HEART: [&str; 9] = [
            "  ## ##  ",
            " #<<#>># ",
            "#<<<<>>>#",
            "#<<<<>>>#",
            "#<<<<>>>#",
            " #<<<>># ",
            "  #<<>#  ",
            "   #<#   ",
            "    #    ",
        ];
        const FOOD: [&str; 9] = [
            "  ##     ",
            " #.>#    ",
            "#<.>>#   ",
            "#<<>>>#  ",
            " #<>>>#  ",
            "  #>>>#  ",
            "   ###>##",
            "      #>#",
            "      ## ",
        ];
        let wide = self.width.div_ceil(self.scale) as i32;
        let (left, top) = (wide / 2 - 91, self.height.div_ceil(self.scale) as i32 - above);
        let red = Some([0xFF, 0x13, 0x13]);
        let brown = Some([0x9D, 0x6D, 0x43]);
        for index in 0..10 {
            let y = top + jumps[index as usize % jumps.len()];
            let half = |least: i32, colour| if hearts > index * 2 + least { colour } else { None };
            self.draw(left + index * 8, y, &HEART, outline, [half(0, red), half(1, red)]);
            // The other way round: half a piece of food keeps its right side.
            let half = |least: i32, colour| if food > index * 2 + least { colour } else { None };
            self.draw(
                left + 182 - 9 - index * 8,
                y,
                &FOOD,
                BLACK,
                [half(1, brown), half(0, brown)],
            );
        }
        for x in 0..182 {
            let full = [0x86, 0xC4, 0x57];
            let colour = if x < experience { full } else { [0x19, 0x24, 0x1E] };
            for row in 0..5 {
                self.dot(left + x, top + 10 + row, colour);
            }
        }
    }

    fn cut(&self, area: Area) -> Vec<[u8; 4]> {
        let rows = area.y..area.y + area.height;
        rows.flat_map(|y| {
            let from = (y * self.width + area.x) as usize;
            self.points[from..from + area.width as usize].iter().copied()
        })
        .collect()
    }

    fn read(&self, reader: &mut Reader) -> Option<Seen> {
        let area = reader.area(self.width, self.height)?;
        let points = self.cut(area);
        let picture = Picture {
            width: area.width,
            points: &points,
        };
        reader.read(&picture, self.width, self.height)
    }
}

fn reader() -> Reader {
    Reader::new(Game::Minecraft).unwrap()
}

#[test]
fn hearts_are_found_in_every_window_and_at_every_scale() {
    for (width, height, scale) in [
        (1920, 1080, 4),
        (1920, 1080, 2),
        (2560, 1440, 3),
        (1366, 705, 2),
        (854, 480, 1),
    ] {
        let mut window = Window::new(width, height, scale);
        window.player(39, 13, 17, 90, BLACK, &[0]);
        let mut reader = reader();
        let wanted = Seen {
            health: 65,
            shield: None,
            food: Some(85),
            experience: Some(49),
        };
        assert_eq!(window.read(&mut reader), Some(wanted), "{width} x {height}, {scale}");
        // Once found, much less is looked at, and says the same.
        let area = reader.area(width, height).unwrap();
        assert!(area.height <= 19 * scale && area.width <= 186 * scale);
        assert_eq!(window.read(&mut reader), Some(wanted));
    }
}

#[test]
fn hearts_that_shake_or_flash_are_read_too() {
    let mut reader = reader();
    for (hearts, health) in [(20, 100), (3, 15), (1, 5), (0, 0)] {
        for outline in [BLACK, [0xFF; 3]] {
            let mut window = Window::new(1920, 1080, 3);
            window.player(39, hearts, 0, 0, outline, &[0, 1, -1, -2]);
            let seen = window.read(&mut reader).unwrap();
            assert_eq!(
                (seen.health, seen.food, seen.experience.is_some()),
                (health, Some(0), true)
            );
        }
    }
}

#[test]
fn hearts_put_higher_by_a_mod_are_found() {
    let mut window = Window::new(1920, 1080, 2);
    window.player(61, 8, 20, 182, BLACK, &[0]);
    let seen = window.read(&mut reader()).unwrap();
    assert_eq!((seen.health, seen.food, seen.experience), (40, Some(100), Some(100)));
}

#[test]
fn nothing_is_read_where_there_is_nothing() {
    let mut reader = reader();
    let nothing = Window::new(1920, 1080, 2);
    assert_eq!(nothing.read(&mut reader), None);
    let mut dark = Window::new(1280, 720, 2);
    dark.points.fill([0; 4]);
    assert_eq!(dark.read(&mut reader), None);
    dark.points.fill([0x28; 4]);
    assert_eq!(dark.read(&mut reader), None);
    assert_eq!(reader.area(200, 100), None);
    // A menu over the game, then the game again.
    let mut window = Window::new(1920, 1080, 2);
    window.player(39, 20, 20, 0, BLACK, &[0]);
    assert!(window.read(&mut reader).is_some());
    assert_eq!(nothing.read(&mut reader), None);
    assert!(window.read(&mut reader).is_some());
}

#[test]
fn being_hit_flashes() {
    let seen = |health| Seen {
        health,
        shield: None,
        food: None,
        experience: None,
    };
    let first = Match::follow(Game::Minecraft, None, seen(100), 1_000);
    assert_eq!(first.hurt_at, None);
    let hit = Match::follow(Game::Minecraft, Some(&first), seen(80), 2_000);
    assert_eq!(hit.hurt_at, Some(2_000));
    let better = Match::follow(Game::Minecraft, Some(&hit), seen(90), 3_000);
    assert_eq!(better.hurt_at, Some(2_000));
}

/// The corner of a shooter, as in a window of 1280 by 720, made larger.
struct Corner {
    window: Window,
    larger: f32,
}

const WHITE: [u8; 3] = [0xF0, 0xF0, 0xF2];
/// What shows through the dark glass of a bar's missing part.
const GLASS: [u8; 3] = [0x30, 0x2C, 0x34];
const PURPLE: [u8; 3] = [0xB0, 0x20, 0xE0];
const PLATE: [u8; 3] = [0x48, 0xB0, 0xE8];

impl Corner {
    fn new(larger: f32) -> Self {
        let size = |points: f32| (points * larger) as u32;
        Self {
            window: Window::new(size(1280.0), size(720.0), 1),
            larger,
        }
    }

    fn grass(mut self) -> Self {
        self.window.points.fill([0x38, 0xB4, 0x48, 0]);
        self
    }

    /// From the left and from the top; `colour` says that of each place.
    fn fill(&mut self, [x, y, width, height]: [f32; 4], colour: impl Fn(f32) -> [u8; 3]) {
        let at = |place: f32| (place * self.larger).round() as i32;
        let (from, to) = (at(x), at(x + width));
        for y in at(y)..at(y + height) {
            for x in from..to {
                self.window.dot(x, y, colour((x - from) as f32 / self.larger));
            }
        }
    }

    fn fortnite(mut self, left: f32, health: f32, shield: f32) -> Self {
        let green = |x: f32| -> [u8; 3] { [0x20 + (x / 3.0) as u8, 0xD4, 0x36] };
        let blue = |_: f32| -> [u8; 3] { [0x20, 0xB4, 0xF8] };
        // The "+" next to the bar.
        self.fill([left - 12.0, 664.0, 9.0, 24.0], |_| WHITE);
        self.fill([left - 3.0, 648.0, 3.0, 40.0], |_| GLASS);
        for (y, height, share, colour) in [
            (648.0, 13.0, shield, &blue as &dyn Fn(f32) -> [u8; 3]),
            (664.0, 24.0, health, &green),
        ] {
            self.fill([left, y, 212.0, height], |_| GLASS);
            self.fill([left, y, 2.12 * share, height], colour);
        }
        self
    }

    fn apex(mut self, health: f32, shield: f32, colour: [u8; 3], whole: f32) -> Self {
        self.fill([110.0, 665.0, 180.0, 24.0], |_| GLASS);
        self.fill([118.0, 677.0, 1.6 * health, 7.0], |_| WHITE);
        self.fill([118.0, 668.0, whole * shield / 100.0, 6.0], |_| colour);
        self
    }

    fn overwatch(mut self, left: f32, lit: f32, pieces: u32, special: [u8; 3]) -> Self {
        let piece = 163.0 / pieces as f32;
        for x in 0..(1.63 * lit) as u32 {
            let place = x as f32 % piece;
            let colour = if x > 100 { special } else { WHITE };
            let rises = x as f32 * 10.5 / 163.0;
            let colour = if place >= piece - 1.5 { GLASS } else { colour };
            self.fill([left + x as f32, 623.0 - rises, 1.0, 18.0], |_| colour);
        }
        self
    }

    fn warzone(mut self, left: f32, health: f32, plates: f32) -> Self {
        self.fill([left - 10.0, 672.0, 200.0, 22.0], |_| GLASS);
        self.fill([left, 684.0, 1.09 * health, 3.0], |_| WHITE);
        for plate in 0..3 {
            let there = (plates - 100.0 / 3.0 * plate as f32).clamp(0.0, 100.0 / 3.0);
            self.fill([left + 36.8 * plate as f32, 677.0, 1.06 * there, 4.0], |_| PLATE);
        }
        self
    }

    fn read(&self, reader: &mut Reader) -> Option<(u8, Option<u8>)> {
        self.window.read(reader).map(|seen| (seen.health, seen.shield))
    }
}

/// As good as it gets when a bar is a hundred points long.
#[track_caller]
fn about(seen: Option<(u8, Option<u8>)>, health: u8, shield: Option<u8>) {
    let (seen_health, seen_shield) = seen.expect("nothing was read");
    let near = |one: u8, other: u8| one.abs_diff(other) <= 3;
    assert!(near(seen_health, health), "{seen_health} instead of {health}");
    match (seen_shield, shield) {
        (Some(seen), Some(shield)) => assert!(near(seen, shield), "shield {seen} instead of {shield}"),
        (seen, wanted) => assert_eq!(seen, wanted),
    }
}

const LARGER: [f32; 3] = [1.0, 1.5, 2.0];

#[test]
fn fortnite_is_found_anywhere_then_followed() {
    for larger in LARGER {
        for left in [42.0, 104.0] {
            let mut reader = Reader::new(Game::Fortnite).unwrap();
            for (health, shield) in [(100, 50), (76, 100), (31, 0), (5, 0), (100, 100)] {
                let corner = Corner::new(larger).fortnite(left, health.into(), shield.into());
                about(corner.read(&mut reader), health, Some(shield));
            }
            // Behind the bar, the same green.
            let corner = Corner::new(larger).grass().fortnite(left, 62.0, 25.0);
            about(corner.read(&mut reader), 62, Some(25));
            // Down: red. Then nothing at all.
            let mut down = Corner::new(larger).fortnite(left, 0.0, 0.0);
            down.fill([left, 664.0, 60.0, 24.0], |_| [0xC0, 0x02, 0x2A]);
            about(down.read(&mut reader), 0, Some(0));
            assert_eq!(Corner::new(larger).read(&mut reader), None);
        }
    }
}

#[test]
fn fortnite_already_hurt_when_it_is_first_seen() {
    let mut reader = Reader::new(Game::Fortnite).unwrap();
    about(
        Corner::new(1.5).fortnite(42.0, 45.0, 25.0).read(&mut reader),
        45,
        Some(25),
    );
}

#[test]
fn apex_tells_its_shields_by_their_colour() {
    for larger in LARGER {
        let mut reader = Reader::new(Game::Apex).unwrap();
        for (colour, whole) in [
            ([0xD8, 0xDC, 0xE0], 62.0),
            ([0x3A, 0xA8, 0xF0], 93.0),
            (PURPLE, 124.0),
            ([0xE0, 0x18, 0x20], 159.0),
        ] {
            for (health, shield) in [(100, 100), (54, 40), (12, 0)] {
                let corner = Corner::new(larger).apex(health.into(), shield.into(), colour, whole);
                about(corner.read(&mut reader), health, Some(shield));
            }
        }
        assert_eq!(Corner::new(larger).read(&mut reader), None);
    }
}

#[test]
fn overwatch_counts_armour_and_shields_too() {
    for larger in LARGER {
        for (left, pieces, special) in [
            (112.0, 8, WHITE),
            (130.0, 14, [0xFF, 0xC0, 0x20]),
            (130.0, 22, [0x38, 0xB8, 0xF0]),
        ] {
            let mut reader = Reader::new(Game::Overwatch).unwrap();
            for lit in [100, 70, 40, 6] {
                let corner = Corner::new(larger).overwatch(left, lit.into(), pieces, special);
                about(corner.read(&mut reader), lit, None);
            }
            assert_eq!(Corner::new(larger).read(&mut reader), None);
        }
    }
}

#[test]
fn warzone_is_learnt_when_whole() {
    for larger in LARGER {
        for left in [44.0, 107.0] {
            let mut reader = Reader::new(Game::Warzone).unwrap();
            // A white line with nothing above it is anything.
            assert_eq!(Corner::new(larger).warzone(left, 100.0, 0.0).read(&mut reader), None);
            for (health, plates) in [(100, 100), (100, 66), (60, 0), (8, 0)] {
                let corner = Corner::new(larger).warzone(left, health.into(), plates.into());
                about(corner.read(&mut reader), health, Some(plates));
            }
            assert_eq!(Corner::new(larger).read(&mut reader), None);
        }
    }
}

#[test]
fn a_plain_picture_is_no_match() {
    for game in Game::ALL {
        let Some(mut reader) = Reader::new(game) else {
            assert!(!game.is_seen());
            continue;
        };
        assert!(game.is_seen());
        let mut window = Window::new(1920, 1080, 1);
        for colour in [
            [0; 4],
            [0xFF; 4],
            [0x30, 0xD0, 0x30, 0],
            [0x20, 0x10, 0xC0, 0],
            [0xF0, 0xB0, 0x20, 0],
        ] {
            window.points.fill(colour);
            assert_eq!(window.read(&mut reader), None, "{} {colour:?}", game.name());
            // A wall that ends where the game draws.
            let half = window.points.len() * 94 / 100 / 1920 * 1920;
            window.points[half..].fill([0; 4]);
            assert_eq!(window.read(&mut reader), None, "{} {colour:?}, cut", game.name());
        }
        assert_eq!(reader.area(320, 200), None);
    }
}
