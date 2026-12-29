//! What Rigsapp shows on a keyboard's small screen (128 × 40 points, on or off): a list of
//! pages, one after the other, each drawn from what the PC knows at that moment ([`Facts`]).
//!
//! No input or output here: the service gathers the facts and sends the picture, the window
//! draws the same picture as a preview.

pub mod canvas;
pub mod font;
mod games;
mod league;

use serde::{Deserialize, Serialize};

pub use canvas::{Canvas, HEIGHT, LEN, WIDTH};
use canvas::{LINE, shortened, width, wrapped};

use crate::matches::{Game, Match};

/// The most pages one screen turns through.
pub const MAX_PAGES: usize = 8;
/// The longest text of a page.
pub const MAX_TEXT: usize = 120;
/// The most pictures the animations of one screen have, all together: a setup travels whole on
/// the local channel.
pub const MAX_FRAMES: usize = 24;
/// How long each picture of an animation stays, in milliseconds.
pub const FRAME_MS: std::ops::RangeInclusive<u16> = 50..=10_000;
/// How long a page stays, in seconds, when there are several.
pub const STAY: std::ops::RangeInclusive<u16> = 2..=60;
pub const DEFAULT_STAY: u16 = 6;

/// One page. Written the same way in the settings file and on the local channel, by its `show`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "show", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Page {
    Clock {
        #[serde(default)]
        seconds: bool,
        #[serde(default)]
        date: bool,
    },
    /// The user's words, as large as they fit.
    Text {
        text: String,
    },
    Picture {
        picture: Picture,
    },
    /// Pictures one after the other, again and again.
    Animation {
        frames: Vec<Frame>,
    },
    /// Processor, graphics card and memory.
    System,
    /// What plays: title and artist.
    Music,
    /// The wireless devices' batteries.
    Batteries,
    /// What the game says of the match (life, armour, ammunition…).
    Game,
}

/// A picture of the user's, ready for the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture(pub Box<Canvas>);

impl Serialize for Picture {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let hex: String = self.0.bytes().iter().map(|byte| format!("{byte:02x}")).collect();
        serializer.serialize_str(&hex)
    }
}

impl<'de> Deserialize<'de> for Picture {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let digits: Option<Vec<u8>> = text
            .chars()
            .map(|digit| digit.to_digit(16).map(|value| value as u8))
            .collect();
        let bytes: Option<Vec<u8>> = digits.map(|digits| {
            digits
                .chunks(2)
                .map(|pair| pair[0] << 4 | pair.last().unwrap_or(&0))
                .collect()
        });
        bytes
            .filter(|_| text.len() == 2 * LEN)
            .and_then(|bytes| <[u8; LEN]>::try_from(bytes).ok())
            .map(|bytes| Self(Box::new(Canvas::from_bytes(bytes))))
            .ok_or_else(|| serde::de::Error::custom(format!("a picture is {} hexadecimal digits", 2 * LEN)))
    }
}

/// One picture of an animation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub picture: Picture,
    /// How long it stays, in milliseconds.
    pub ms: u16,
}

/// What the screen shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Screen {
    /// Empty: the keyboard shows its own screen.
    #[serde(default)]
    pub pages: Vec<Page>,
    /// How long each page stays, in seconds.
    #[serde(default = "default_stay")]
    pub stay: u16,
}

fn default_stay() -> u16 {
    DEFAULT_STAY
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            pages: Vec::new(),
            stay: DEFAULT_STAY,
        }
    }
}

impl Screen {
    pub fn check(&self) -> Result<(), String> {
        if self.pages.len() > MAX_PAGES {
            return Err(format!("the screen turns through {MAX_PAGES} pages at most"));
        }
        if !STAY.contains(&self.stay) {
            return Err(format!("a page stays {} to {} seconds", STAY.start(), STAY.end()));
        }
        for page in &self.pages {
            if let Page::Text { text } = page
                && text.chars().count() > MAX_TEXT
            {
                return Err(format!("the text of a page has {MAX_TEXT} characters at most"));
            }
        }
        let frames = || {
            self.pages.iter().flat_map(|page| match page {
                Page::Animation { frames } => frames.as_slice(),
                _ => &[],
            })
        };
        if frames().count() > MAX_FRAMES {
            return Err(format!("the animations of a screen have {MAX_FRAMES} pictures at most"));
        }
        if frames().any(|frame| !FRAME_MS.contains(&frame.ms)) {
            let (least, most) = (FRAME_MS.start(), FRAME_MS.end());
            return Err(format!("a picture of an animation stays {least} to {most} ms"));
        }
        Ok(())
    }
}

/// The local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Now {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// 0 is Sunday, as Windows counts.
    pub weekday: u8,
    pub day: u8,
    pub month: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub playing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryFact {
    pub name: String,
    /// `None`: not known (asleep since the start).
    pub percent: Option<u8>,
    pub charging: bool,
}

/// What the PC knows, for the pages that need it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Facts {
    pub now: Now,
    /// How long the page has been shown, in milliseconds: where its animation is.
    pub shown_ms: u64,
    /// The user's words are French: the days and the few words of the pages too.
    pub french: bool,
    /// In percent, like the others.
    pub processor: Option<u8>,
    pub graphics: Option<u8>,
    /// In degrees.
    pub graphics_heat: Option<i16>,
    pub memory: Option<u8>,
    pub track: Option<Track>,
    pub batteries: Vec<BatteryFact>,
    pub game: Option<Match>,
}

impl Page {
    /// How long until this page may change, in seconds; `None`: only when something is said
    /// (music, a battery, a game).
    pub fn refresh(&self, now: Now) -> Option<u16> {
        match self {
            Self::Clock { seconds: true, .. } => Some(1),
            Self::Clock { .. } => Some(u16::from(60 - now.second.min(59))),
            Self::System => Some(2),
            _ => None,
        }
    }

    /// The picture of an animation shown `shown_ms` after it came up, and how long until the
    /// next one, in milliseconds; `None`: nothing moves.
    pub fn frame(&self, shown_ms: u64) -> Option<(&Frame, u64)> {
        let Self::Animation { frames } = self else { return None };
        let whole: u64 = frames.iter().map(|frame| u64::from(frame.ms)).sum();
        let mut left = shown_ms.checked_rem(whole)?;
        for frame in frames {
            let stays = u64::from(frame.ms);
            if left < stays {
                return Some((frame, stays - left));
            }
            left -= stays;
        }
        None
    }

    /// It changes many times a second.
    pub fn moves(&self) -> bool {
        matches!(self, Self::Animation { frames } if frames.len() > 1)
    }

    /// Nothing to show now: the screen goes to the next page.
    pub fn is_empty(&self, facts: &Facts) -> bool {
        match self {
            Self::Music => facts.track.as_ref().is_none_or(|track| !track.playing),
            Self::Batteries => facts.batteries.is_empty(),
            Self::Game => facts.game.is_none(),
            Self::Text { text } => text.trim().is_empty(),
            Self::Animation { frames } => frames.is_empty(),
            _ => false,
        }
    }

    pub fn draw(&self, facts: &Facts) -> Canvas {
        let mut canvas = Canvas::default();
        match self {
            Self::Clock { seconds, date } => clock(&mut canvas, facts, *seconds, *date),
            Self::Text { text } => words(&mut canvas, text),
            Self::Picture { picture } => return Canvas::clone(&picture.0),
            Self::Animation { .. } => {
                let frame = self.frame(facts.shown_ms);
                return frame.map_or(canvas, |(frame, _)| Canvas::clone(&frame.picture.0));
            }
            Self::System => system(&mut canvas, facts),
            Self::Music => music(&mut canvas, facts),
            Self::Batteries => batteries(&mut canvas, facts),
            Self::Game => game(&mut canvas, facts),
        }
        canvas
    }
}

const ROOM: i32 = WIDTH as i32 - 4;

fn clock(canvas: &mut Canvas, facts: &Facts, seconds: bool, date: bool) {
    let now = facts.now;
    let time = if seconds {
        format!("{:02}:{:02}:{:02}", now.hour, now.minute, now.second)
    } else {
        format!("{:02}:{:02}", now.hour, now.minute)
    };
    // "12:34" fits at 4 times the letters, with seconds at 2; with the date under it, 3.
    let size = match (seconds, date) {
        (false, false) => 4,
        (false, true) => 3,
        (true, _) => 2,
    };
    let height = 7 * size as i32 + if date { 12 } else { 0 };
    let top = (HEIGHT as i32 - height) / 2;
    canvas.centred(top, &time, size);
    if date {
        canvas.centred(top + 7 * size as i32 + 5, &date_text(now, facts.french), 1);
    }
}

/// The day, as the user says it: "Sunday 27 Dec".
pub fn date_text(now: Now, french: bool) -> String {
    const DAYS: [(&str, &str); 7] = [
        ("Sunday", "dimanche"),
        ("Monday", "lundi"),
        ("Tuesday", "mardi"),
        ("Wednesday", "mercredi"),
        ("Thursday", "jeudi"),
        ("Friday", "vendredi"),
        ("Saturday", "samedi"),
    ];
    const MONTHS: [(&str, &str); 12] = [
        ("Jan", "janvier"),
        ("Feb", "février"),
        ("Mar", "mars"),
        ("Apr", "avril"),
        ("May", "mai"),
        ("Jun", "juin"),
        ("Jul", "juillet"),
        ("Aug", "août"),
        ("Sep", "septembre"),
        ("Oct", "octobre"),
        ("Nov", "novembre"),
        ("Dec", "décembre"),
    ];
    let day = DAYS[usize::from(now.weekday % 7)];
    let month = MONTHS[usize::from(now.month.clamp(1, 12)) - 1];
    if french {
        format!("{} {} {}", day.1, now.day, month.1)
    } else {
        format!("{} {} {}", day.0, now.day, month.0)
    }
}

/// As large as the words allow, on up to 3 lines.
fn words(canvas: &mut Canvas, text: &str) {
    let text = text.trim();
    let mut chosen = (1, wrapped(text, 1, ROOM, 3));
    for (size, most) in [(4, 1), (3, 1), (2, 2)] {
        let lines = wrapped(text, size, ROOM, most);
        if !lines.is_empty() && lines.iter().all(|line| !line.ends_with('…') || text.ends_with('…')) {
            chosen = (size, lines);
            break;
        }
    }
    let (size, lines) = chosen;
    let step = if size == 1 { LINE + 2 } else { 9 * size as i32 };
    let height = step * lines.len() as i32 - (step - 7 * size as i32);
    let top = (HEIGHT as i32 - height) / 2;
    for (index, line) in lines.iter().enumerate() {
        canvas.centred(top + step * index as i32, line, size);
    }
}

fn system(canvas: &mut Canvas, facts: &Facts) {
    let rows = [
        ("CPU", facts.processor, None),
        ("GPU", facts.graphics, facts.graphics_heat),
        ("RAM", facts.memory, None),
    ];
    for (index, (name, percent, heat)) in rows.into_iter().enumerate() {
        let y = 3 + 13 * index as i32;
        canvas.text(2, y, name, 1);
        let value = percent.map_or_else(|| "-".to_owned(), |percent| format!("{percent}%"));
        let right = heat.map(|heat| format!("{heat}°"));
        // The graphics card's temperature takes the end of its gauge.
        let end = 98 - right.as_ref().map_or(0, |text| width(text, 1) + 4);
        canvas.gauge(24, y - 1, end - 24, 9, f32::from(percent.unwrap_or(0)) / 100.0);
        if let Some(right) = right {
            canvas.text(end + 3, y, &right, 1);
        }
        canvas.text(WIDTH as i32 - 2 - width(&value, 1), y, &value, 1);
    }
}

fn music(canvas: &mut Canvas, facts: &Facts) {
    let Some(track) = &facts.track else {
        return centred_note(canvas, if facts.french { "Pas de musique" } else { "No music" });
    };
    // A note, then the title on two lines at most and the artist.
    canvas.fill(4, 28, 4, 3);
    canvas.fill(7, 18, 1, 12);
    canvas.fill(7, 17, 6, 2);
    canvas.fill(12, 18, 1, 8);
    canvas.fill(9, 25, 4, 3);
    let room = WIDTH as i32 - 20;
    let title = wrapped(&track.title, 1, room, 2);
    let lines = title.len() as i32 + i32::from(!track.artist.is_empty());
    let mut y = (HEIGHT as i32 - (12 * lines - 5)) / 2;
    for line in &title {
        canvas.text(18, y, line, 1);
        y += 12;
    }
    if !track.artist.is_empty() {
        canvas.text(18, y, &shortened(&track.artist, 1, room), 1);
    }
}

fn batteries(canvas: &mut Canvas, facts: &Facts) {
    if facts.batteries.is_empty() {
        return centred_note(canvas, if facts.french { "Aucune batterie" } else { "No battery" });
    }
    let shown = facts.batteries.len().min(3);
    let top = (HEIGHT as i32 - (13 * shown as i32 - 5)) / 2;
    for (index, battery) in facts.batteries.iter().take(3).enumerate() {
        let y = top + 13 * index as i32;
        canvas.text(2, y, &shortened(&battery.name, 1, 70), 1);
        canvas.gauge(76, y - 1, 22, 9, f32::from(battery.percent.unwrap_or(0)) / 100.0);
        canvas.fill(98, y + 1, 1, 5);
        let mut value = battery
            .percent
            .map_or_else(|| "?".to_owned(), |percent| percent.to_string());
        if battery.charging {
            value.insert(0, '+');
        }
        canvas.text(WIDTH as i32 - 2 - width(&value, 1), y, &value, 1);
    }
}

fn game(canvas: &mut Canvas, facts: &Facts) {
    let Some(game) = &facts.game else {
        return centred_note(
            canvas,
            if facts.french {
                "Partie en attente"
            } else {
                "Waiting for a match"
            },
        );
    };
    match game {
        Match::League(game) => league::draw(canvas, game, facts.french),
        Match::CounterStrike(game) => games::counter_strike(canvas, game, facts.french),
        Match::Dota(game) => games::dota(canvas, game, facts.french),
        Match::RocketLeague(game) => games::rocket_league(canvas, game, facts.french),
        Match::Seen(game) => games::seen(canvas, game, facts.french),
    }
}

fn centred_note(canvas: &mut Canvas, text: &str) {
    canvas.centred((HEIGHT as i32 - 7) / 2, text, 1);
}

/// Made-up facts: a preview of a page before the service says anything, and the tests.
pub fn sample(french: bool) -> Facts {
    Facts {
        now: Now {
            hour: 21,
            minute: 42,
            second: 8,
            weekday: 2,
            day: 22,
            month: 12,
        },
        french,
        shown_ms: 0,
        processor: Some(23),
        graphics: Some(61),
        graphics_heat: Some(64),
        memory: Some(48),
        track: Some(Track {
            title: "Nuit blanche à l'été".to_owned(),
            artist: "Éclipse".to_owned(),
            playing: true,
        }),
        batteries: vec![
            BatteryFact {
                name: "G502 X LIGHTSPEED".to_owned(),
                percent: Some(87),
                charging: false,
            },
            BatteryFact {
                name: "Cloud Alpha".to_owned(),
                percent: Some(64),
                charging: true,
            },
        ],
        game: Some(Match::sample(Game::CounterStrike, std::time::Duration::from_secs(4))),
    }
}

/// How many points are lit; with `RIGSAPP_SNAPSHOTS=1`, the picture in `target/preview/screen-<name>.pbm`.
#[cfg(test)]
fn snapshot(name: &str, canvas: &Canvas) -> u32 {
    if std::env::var_os("RIGSAPP_SNAPSHOTS").is_some() {
        let mut picture = format!("P1\n{WIDTH} {HEIGHT}\n");
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                picture.push_str(if canvas.get(x, y) { "0 " } else { "1 " });
            }
            picture.push('\n');
        }
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/preview");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("screen-{name}.pbm")), picture).unwrap();
    }
    canvas.bytes().iter().map(|byte| byte.count_ones()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages() -> Vec<Page> {
        vec![
            Page::Clock {
                seconds: false,
                date: false,
            },
            Page::Clock {
                seconds: false,
                date: true,
            },
            Page::Clock {
                seconds: true,
                date: true,
            },
            Page::Text {
                text: "GG WP".to_owned(),
            },
            Page::Text {
                text: "Ne pas déranger, en réunion".to_owned(),
            },
            Page::System,
            Page::Music,
            Page::Batteries,
            Page::Game,
        ]
    }

    /// Nothing is drawn against the edges by mistake, and no page is blank. With
    /// `RIGSAPP_SNAPSHOTS=1`, the pages go to `target/preview/screen.pbm`, one under the other.
    #[test]
    fn every_page_draws_something() {
        let facts = sample(true);
        let mut picture = format!("P1\n{WIDTH} {}\n", (HEIGHT + 2) * pages().len());
        for page in pages() {
            let canvas = page.draw(&facts);
            let lit: u32 = canvas.bytes().iter().map(|byte| byte.count_ones()).sum();
            assert!(lit > 100, "{page:?}: {lit}");
            assert!(!page.is_empty(&facts));
            for y in 0..HEIGHT + 2 {
                for x in 0..WIDTH {
                    picture.push(if y >= HEIGHT || canvas.get(x, y) { '1' } else { '0' });
                    picture.push(' ');
                }
                picture.push('\n');
            }
            // Told nothing: still something to read, or an empty page that is skipped.
            let _ = page.draw(&Facts::default());
        }
        if std::env::var_os("RIGSAPP_SNAPSHOTS").is_some() {
            let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/preview");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("screen.pbm"), picture).unwrap();
        }
    }

    #[test]
    fn says_when_a_page_changes_by_itself() {
        let now = sample(true).now;
        assert_eq!(
            Page::Clock {
                seconds: true,
                date: true
            }
            .refresh(now),
            Some(1)
        );
        assert_eq!(
            Page::Clock {
                seconds: false,
                date: true
            }
            .refresh(now),
            Some(52)
        );
        assert_eq!(Page::Music.refresh(now), None);
        assert!(Page::Music.is_empty(&Facts::default()));
    }

    #[test]
    fn an_animation_goes_round() {
        let frame = |x: i32, ms: u16| {
            let mut canvas = Canvas::default();
            canvas.set(x, 0, true);
            let picture = Picture(Box::new(canvas));
            Frame { picture, ms }
        };
        let page = Page::Animation {
            frames: vec![frame(0, 100), frame(1, 200)],
        };
        let at = |shown_ms: u64| {
            let (_, wait) = page.frame(shown_ms).unwrap();
            let facts = Facts {
                shown_ms,
                ..Facts::default()
            };
            (page.draw(&facts).get(1, 0), wait)
        };
        assert_eq!(
            [at(0), at(99), at(100), at(299)],
            [(false, 100), (false, 1), (true, 200), (true, 1)]
        );
        assert_eq!(at(300 * 7 + 150), (true, 150));
        assert!(Page::Animation { frames: Vec::new() }.is_empty(&Facts::default()));
        assert!(Page::Animation { frames: Vec::new() }.frame(5).is_none());

        let screen = |count: usize, ms: u16| Screen {
            pages: vec![Page::Animation {
                frames: vec![frame(0, ms); count],
            }],
            stay: 5,
        };
        assert!(screen(MAX_FRAMES, 50).check().is_ok());
        assert!(screen(MAX_FRAMES + 1, 50).check().is_err() && screen(1, 10).check().is_err());
        let json = serde_json::to_string(&screen(2, 80)).unwrap();
        assert_eq!(serde_json::from_str::<Screen>(&json).unwrap(), screen(2, 80));
    }

    #[test]
    fn a_screen_keeps_through_json_and_toml() {
        let mut art = Canvas::default();
        art.fill(3, 3, 20, 20);
        let mut pages = pages();
        pages.truncate(MAX_PAGES - 1);
        pages.push(Page::Picture {
            picture: Picture(Box::new(art)),
        });
        let screen = Screen { pages, stay: 10 };
        screen.check().unwrap();
        let json = serde_json::to_string(&screen).unwrap();
        assert_eq!(serde_json::from_str::<Screen>(&json).unwrap(), screen);
        let read: Screen = toml::from_str("[[pages]]\nshow = \"clock\"\ndate = true\n").unwrap();
        assert_eq!(
            read.pages,
            [Page::Clock {
                seconds: false,
                date: true
            }]
        );
        assert_eq!(read.stay, DEFAULT_STAY);
        assert!(toml::from_str::<Screen>("[[pages]]\nshow = \"picture\"\npicture = \"00\"\n").is_err());
        assert!(
            Screen {
                stay: 1,
                ..Screen::default()
            }
            .check()
            .is_err()
        );
    }
}
