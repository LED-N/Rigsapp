//! The motherboard's lights: by USB (`rigsapp_hid::board_lights`), or through Rigsapp's helper
//! (`rigsapp_fans`, MSI motherboards of 2016 to 2019).

use std::time::{Duration, Instant};

use rigsapp_core::light_sync::{LightProblem, PartNeeds};
use rigsapp_core::log;
use rigsapp_fans::{BoardLight, Helper, Reply, Request, VERSION, has_known_light, smbus_light};
use rigsapp_hid::board_lights::{self, Board, Found};
use rigsapp_hid::coolers::{Afterwards, Pace, single};
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::logitech_hidpp20::{Light, LightKind, Lights};

use super::control::{Pc, VENDOR_REST};
use super::lights::{Lamp, Lantern, Lit, MOTHERBOARD, Moment, Shown};

/// Its name in the program.
pub(super) const HELPER_LIGHT: &str = "board-lights";
const MSI: &str = "MSI";
/// While the maker's program holds the lights: they come back soon after it is quit.
const HELD_REST: Duration = Duration::from_secs(5);

/// What the helper says of the motherboard's lights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum HelperLight {
    /// It is not there, too old, or without its driver.
    #[default]
    Missing,
    There,
    /// This motherboard has none after all.
    Not,
}

/// A motherboard on USB.
struct Usb {
    found: Found,
    board: Option<Board<HidTransport>>,
    lit: Lit,
    /// Of the last light chosen for it.
    problem: Option<LightProblem>,
    /// What the chip said of itself, in the log once.
    said: Option<String>,
    /// The kind of light it took last, in the log when it changes: not for each colour tried.
    told: Option<LightKind>,
    /// It took a light once: the collection opened is the right one.
    answers: bool,
}

/// Which program of the maker runs, looked for now and then.
#[derive(Default)]
struct Maker {
    app: Option<&'static str>,
    checked: Option<Instant>,
}

impl Maker {
    /// Two programs that light one motherboard undo each other's work: it is theirs.
    fn runs(&mut self, maker: &str, now: Instant) -> Option<LightProblem> {
        let rest = if self.app.is_some() { HELD_REST } else { VENDOR_REST };
        if self.checked.is_none_or(|checked| now - checked >= rest) {
            self.app = rigsapp_core::conflicts::running_board_light_app(maker).ok().flatten();
            self.checked = Some(now);
        }
        self.app.map(|app| LightProblem::Held(app.to_owned()))
    }
}

#[derive(Default)]
pub(super) struct Boards {
    usb: Vec<Usb>,
    /// The motherboard's name, as Windows has it.
    name: Option<String>,
    helper: HelperLight,
    helper_lit: Lit,
    helper_problem: Option<LightProblem>,
    maker: Maker,
    /// The last one told, by the device's name in the program.
    problem: Option<(String, String)>,
}

/// "MSI Z370 GAMING PRO CARBON", from "Z370 GAMING PRO CARBON (MS-7B45)".
pub(super) fn shown_name(maker: &str, board: &str) -> String {
    let board = board.split(" (").next().unwrap_or_default().trim();
    match board {
        "" => format!("{maker} motherboard"),
        _ if board.to_uppercase().starts_with(&maker.to_uppercase()) => board.to_owned(),
        _ => format!("{maker} {board}"),
    }
}

/// One colour at a time, for the whole motherboard.
fn helper_lights() -> Lights {
    let kinds = [LightKind::Colours, LightKind::Breathing, LightKind::Cycle];
    Lights::drawn(&kinds, vec![1])
}

impl Boards {
    /// After a request that says how everything is.
    pub fn told(&mut self, reply: &Reply) {
        self.helper = if reply.version != VERSION || reply.problem.as_deref() == Some("no-driver") {
            HelperLight::Missing
        } else if reply.light.is_some() {
            HelperLight::There
        } else {
            HelperLight::Not
        };
    }

    pub fn woke_up(&mut self) {
        for usb in &mut self.usb {
            if let Some(board) = &mut usb.board {
                board.forget_start();
            }
            usb.lit.forget();
        }
        self.helper_lit.forget();
    }

    /// The makers of those on USB.
    pub fn makers(&self) -> Vec<&'static str> {
        self.usb.iter().map(|usb| usb.found.family.maker()).collect()
    }

    fn name(&self) -> &str {
        self.name.as_deref().unwrap_or_default()
    }

    fn helper_lamp(&self) -> Option<Lamp> {
        let needs = match self.helper {
            HelperLight::There => None,
            HelperLight::Missing if has_known_light(self.name()) => Some(PartNeeds::Helper),
            // It has lights for sure, and their chip does not answer.
            HelperLight::Not if smbus_light::is_known(self.name()) => Some(PartNeeds::NoWay),
            HelperLight::Missing | HelperLight::Not => return None,
        };
        Some(Lamp {
            key: HELPER_LIGHT.to_owned(),
            name: shown_name(MSI, self.name()),
            kind: MOTHERBOARD,
            lights: helper_lights(),
            afterwards: Afterwards::ItsOwn,
            needs,
            problem: self.helper_problem.clone(),
        })
    }

    pub fn lamps(&self) -> impl Iterator<Item = Lamp> {
        let usb = self.usb.iter().map(|usb| Lamp {
            key: usb.found.key.clone(),
            name: shown_name(usb.found.family.maker(), self.name()),
            kind: MOTHERBOARD,
            lights: usb.found.family.lights(),
            afterwards: usb.found.family.afterwards(),
            needs: None,
            problem: usb.problem.clone(),
        });
        self.helper_lamp().into_iter().chain(usb)
    }

    /// Told once, not at each try.
    fn failed(&mut self, key: &str, problem: String, shown: &mut Shown) {
        let problem = (key.to_owned(), problem);
        if self.problem.as_ref() != Some(&problem) {
            shown.problems.push((self.name().to_owned(), problem.1.clone()));
            self.problem = Some(problem);
        }
    }
}

impl Usb {
    fn light(&mut self, at: &Moment<'_>, maker: &mut Maker) -> Result<Option<Instant>, String> {
        let family = self.found.family;
        let wanted = at.wanted(&self.found.key, &family.lights());
        if wanted.is_none() && !self.lit.shows() {
            // Nothing is kept open for nothing.
            self.board = None;
            self.problem = None;
            return Ok(None);
        }
        if let Some(retry) = self.lit.resting(at.now) {
            return Ok(Some(retry));
        }
        if let Some(held) = maker.runs(family.maker(), at.now) {
            self.lit.forget();
            self.board = None;
            self.problem = Some(held);
            return Ok(wanted.map(|_| at.now + HELD_REST));
        }
        let board = match &mut self.board {
            Some(board) => board,
            none => none.insert(self.found.open().map_err(|error| error.to_string())?),
        };
        let kind = wanted.as_ref().map(|light| (light.kind(), single(light, at.ms)));
        let shown = self.lit.show(board, wanted, at);
        if let Some(said) = board.take_said()
            && self.said.as_ref() != Some(&said)
        {
            log::line(format_args!("Motherboard lights ({}): {said}.", family.maker()));
            self.said = Some(said);
        }
        if shown.is_ok() {
            self.answers = true;
            self.problem = None;
            let before = std::mem::replace(&mut self.told, kind.map(|(kind, _)| kind));
            if let Some((kind, colour)) = kind
                && before != Some(kind)
            {
                log::line(format_args!(
                    "Motherboard lights ({}): took {kind:?}, {colour} now.",
                    family.maker()
                ));
            }
        }
        shown
    }
}

/// The motherboard's lights as the helper shows them.
struct ByHelper<'a>(&'a mut Pc);

impl ByHelper<'_> {
    fn show(&mut self, colour: Option<[u8; 3]>) -> Result<(), String> {
        let reply = self.0.ask(&Request::Light { colour });
        let reply = reply.ok_or("Rigsapp's helper does not run")??;
        reply.problem.map_or(Ok(()), Err)
    }
}

impl Lantern for ByHelper<'_> {
    fn pace(&self) -> Option<Pace> {
        Some(Pace::Drawn {
            moving: Duration::from_millis(100),
            // It gives the lights back after a silence.
            still: Some(Duration::from_secs(3)),
        })
    }

    fn light(&mut self, light: &Light, ms: u64) -> Result<(), String> {
        self.show(Some(single(light, ms).to_bytes()))
    }

    fn end_light(&mut self, _: &Light, _: u64) -> Result<(), String> {
        self.show(None)
    }
}

impl Pc {
    /// Which lights the motherboard has. Opens none.
    pub(super) fn scan_boards(&mut self) {
        let boards = &mut self.boards;
        boards.name.get_or_insert_with(rigsapp_fans::board_name);
        let found = board_lights::find().unwrap_or_default();
        boards
            .usb
            .retain(|usb| found.iter().any(|one| one.key == usb.found.key));
        for found in found {
            if boards.usb.iter().all(|usb| usb.found.key != found.key) {
                boards.usb.push(Usb {
                    found,
                    board: None,
                    lit: Lit::default(),
                    problem: None,
                    said: None,
                    told: None,
                    answers: false,
                });
            }
        }
        if has_known_light(self.boards.name()) {
            self.ask_about_light();
        }
    }

    fn ask_about_light(&mut self) {
        match self.ask(&Request::Read) {
            Some(Ok(reply)) => self.boards.told(&reply),
            // It was taken away, or is starting.
            Some(Err(_)) | None => self.boards.helper = HelperLight::Missing,
        }
    }

    pub(super) fn light_boards(&mut self, at: &Moment<'_>, shown: &mut Shown) {
        let mut usbs = std::mem::take(&mut self.boards.usb);
        for usb in &mut usbs {
            let next = usb.light(at, &mut self.boards.maker).unwrap_or_else(|problem| {
                self.boards.failed(&usb.found.key, problem, shown);
                // Opened again next time.
                if usb.board.take().is_some() && !usb.answers {
                    usb.found.try_the_next();
                }
                usb.problem = Some(LightProblem::Refused);
                Some(usb.lit.rest(at.now))
            });
            shown.next = [shown.next, next].into_iter().flatten().min();
        }
        self.boards.usb = usbs;
        let mut lit = std::mem::take(&mut self.boards.helper_lit);
        let next = self.light_by_helper(at, &mut lit).unwrap_or_else(|problem| {
            self.boards.failed(HELPER_LIGHT, problem, shown);
            self.boards.helper_problem = Some(LightProblem::Refused);
            Some(lit.rest(at.now))
        });
        self.boards.helper_lit = lit;
        shown.next = [shown.next, next].into_iter().flatten().min();
    }

    fn light_by_helper(&mut self, at: &Moment<'_>, lit: &mut Lit) -> Result<Option<Instant>, String> {
        if (self.boards.helper_lamp()).is_none_or(|lamp| lamp.needs == Some(PartNeeds::NoWay)) {
            return Ok(None);
        }
        let wanted = at.wanted(HELPER_LIGHT, &helper_lights());
        if wanted.is_none() && !lit.shows() {
            self.boards.helper_problem = None;
            return Ok(None);
        }
        if let Some(retry) = lit.resting(at.now) {
            return Ok(Some(retry));
        }
        if self.boards.helper == HelperLight::Missing {
            // It may start after Rigsapp.
            self.ask_about_light();
            if self.boards.helper != HelperLight::There {
                return Ok(Some(lit.rest(at.now)));
            }
        }
        if let Some(held) = self.boards.maker.runs(MSI, at.now) {
            self.boards.helper_problem = Some(held);
            // Its own light first, for that program to find it as it was.
            lit.show(&mut ByHelper(self), None, at)?;
            return Ok(wanted.map(|_| at.now + HELD_REST));
        }
        let next = lit.show(&mut ByHelper(self), wanted, at)?;
        self.boards.helper_problem = None;
        Ok(next)
    }
}

/// What the lights' registers hold, asked for without changing anything: for a first try on a
/// motherboard. One line each.
pub fn look_at_helper_light() -> Result<Vec<String>, String> {
    let (mut lines, mut helper) = helper_for_a_try()?;
    let light = ask_of_light(&mut helper, &Request::LookAtLight)?;
    lines.push(format!(
        "Set by Rigsapp now: {}",
        if light.driven { "yes" } else { "no" }
    ));
    let registers = light.registers.iter();
    lines.extend(registers.map(|(register, value)| format!("0x{register:02X} = 0x{value:02X}")));
    Ok(lines)
}

/// Has the helper give the lights their pins on the chip, until they are given back: see
/// [`Request::UseLightPins`]. Then what [`look_at_helper_light`] says.
pub fn try_helper_light_pins() -> Result<Vec<String>, String> {
    let (_, mut helper) = helper_for_a_try()?;
    ask_of_light(&mut helper, &Request::UseLightPins)?;
    look_at_helper_light()
}

/// What to say first, and the helper, of this Rigsapp's version.
fn helper_for_a_try() -> Result<(Vec<String>, Helper), String> {
    let name = rigsapp_fans::board_name();
    let known = if has_known_light(&name) {
        "its lights are known"
    } else {
        "not one whose lights are known"
    };
    let mut lines = vec![format!("Motherboard: {name} ({known})")];
    let mut helper = Helper::connect().map_err(|error| format!("Rigsapp's helper does not run: {error}"))?;
    let reply = helper.ask(&Request::Read).map_err(|error| error.to_string())?;
    lines.push(format!("Helper: version {}, this Rigsapp has {VERSION}", reply.version));
    if reply.version != VERSION {
        return Err(format!("{}\nThe helper must be updated first", lines.join("\n")));
    }
    Ok((lines, helper))
}

fn ask_of_light(helper: &mut Helper, request: &Request) -> Result<BoardLight, String> {
    let reply = helper.ask(request).map_err(|error| error.to_string())?;
    match reply.problem {
        Some(problem) => Err(problem),
        None => reply
            .light
            .ok_or_else(|| "this motherboard has no light Rigsapp knows".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_core::light_sync::{Look, Pattern};

    use super::*;

    fn told(version: u32, problem: Option<&str>, light: bool) -> Boards {
        let mut boards = Boards {
            name: Some("B350 TOMAHAWK (MS-7A34)".to_owned()),
            ..Boards::default()
        };
        boards.told(&Reply {
            version,
            problem: problem.map(str::to_owned),
            light: light.then(Default::default),
            ..Reply::default()
        });
        boards
    }

    #[test]
    fn a_motherboard_of_the_helper_says_what_it_needs() {
        let needs = |boards: &Boards| boards.helper_lamp().map(|lamp| lamp.needs);
        assert_eq!(needs(&told(VERSION, None, true)), Some(None));
        assert_eq!(
            needs(&told(1, None, false)),
            Some(Some(PartNeeds::Helper)),
            "an older helper"
        );
        assert_eq!(
            needs(&told(VERSION, Some("no-driver"), false)),
            Some(Some(PartNeeds::Helper))
        );
        assert_eq!(needs(&told(VERSION, None, false)), None, "it has none");
        assert_eq!(needs(&Boards::default()), None, "another motherboard");
        let lamp = told(VERSION, None, true).helper_lamp().unwrap();
        assert_eq!(lamp.name, "MSI B350 TOMAHAWK");
        let part = lamp.part();
        assert_eq!(part.shows, [Pattern::Fixed, Pattern::Breathing, Pattern::Cycle]);
        assert_eq!(part.nearest(Pattern::Wave), Pattern::Cycle);
    }

    #[test]
    fn a_motherboard_with_a_chip_for_its_lights_says_when_it_does_not_answer() {
        let lamp = |version, light| {
            let mut boards = told(version, None, light);
            boards.name = Some("Z370 GAMING PRO CARBON (MS-7B45)".to_owned());
            boards.helper_lamp().unwrap()
        };
        assert_eq!(lamp(VERSION, true).name, "MSI Z370 GAMING PRO CARBON");
        assert_eq!(lamp(VERSION, true).needs, None);
        assert_eq!(lamp(1, false).needs, Some(PartNeeds::Helper));
        let silent = lamp(VERSION, false);
        assert_eq!(silent.needs, Some(PartNeeds::NoWay));
        assert_eq!(silent.follower(&Look::default()), None, "it follows no other device");
    }

    #[test]
    fn names_are_whole_and_never_twice_the_maker() {
        assert_eq!(
            shown_name("ASUS", "ROG STRIX B550-F GAMING"),
            "ASUS ROG STRIX B550-F GAMING"
        );
        assert_eq!(shown_name("ASRock", "ASRock X570 Taichi"), "ASRock X570 Taichi");
        assert_eq!(shown_name("Gigabyte", ""), "Gigabyte motherboard");
    }
}
