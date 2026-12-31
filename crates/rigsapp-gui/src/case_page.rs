//! The lights inside the PC: what is plugged into the motherboard, the coolers, the hubs of
//! fans. Each part keeps a light of its own, chosen here, which the service shows
//! (`rigsapp-devices/src/cooling/lights.rs`).
//!
//! As on the lights page, a change shows at once, then goes to the service whole, and the page
//! undoes its changes by itself. The methods are the controller's (see `keyboard_page.rs`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

use rigsapp_core::light_show::Colour;
use rigsapp_core::light_sync::{
    BRIGHTNESS, Chosen, LightProblem, LitPart, Look, OwnLight, OwnLights, PartNeeds, Pattern, Sync,
    has_no_light_of_its_own,
};
use rigsapp_core::{log, storage};
use rigsapp_devices::cooling::Inside;
use rigsapp_ipc::protocol::LightsState;
use rigsapp_ipc::{ReplyBody, RequestBody};
use slint::{Color, ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};

use crate::hardware_page::update_list;
use crate::light_stage::Shown;
use crate::lights_page::{PACE, period_of, speed_of};
use crate::lit_scene::{Drawn, Layout, LitScene, drawing};
use crate::view::gear::model_name;
use crate::{AppWindow, CaseLights, CasePart, Controller, Fans, LightLook, LitPlace};

pub const PAGE: i32 = 14;

const ANSWERS: &str = "case-answers.json";
const MAX_ANSWERS: u64 = 16 * 1024;

/// The tile after those of the patterns.
const DARK: i32 = 4;
/// How much larger than several rows of devices a single row is drawn.
const LARGE: f32 = 2.3;
/// What goes in a case is drawn smaller than one.
const INSIDE: f32 = 0.7;

pub struct CaseView {
    parts: Vec<LitPart>,
    chosen: Chosen,
    /// What the user chose, until the service says it.
    ahead: Option<OwnLights>,
    /// Of `ahead`: sent, and answered.
    sent: bool,
    answered: bool,
    /// What the page opened with: these lights, and those that did not follow the shared one.
    opened: Option<(OwnLights, BTreeSet<String>)>,
    /// The only part set; `None`: all of them.
    only: Option<String>,
    /// The last light looked at: where the next one starts from.
    look: Look,
    error: String,
    /// Whether the lights of a motherboard changed, as the user saw it: it takes a colour
    /// without knowing whether anything is plugged into it.
    changed: BTreeMap<String, bool>,
    /// Where `changed` is kept; `None`: nowhere (the demo).
    answers: Option<PathBuf>,
    pace: Timer,
    scene: LitScene,
}

impl Default for CaseView {
    fn default() -> Self {
        Self {
            parts: Vec::new(),
            chosen: Chosen::default(),
            ahead: None,
            sent: false,
            answered: false,
            opened: None,
            only: None,
            look: Look {
                pattern: Pattern::Fixed,
                ..Look::default()
            },
            error: String::new(),
            changed: BTreeMap::new(),
            answers: None,
            pace: Timer::default(),
            scene: LitScene::default(),
        }
    }
}

impl CaseView {
    pub fn new(demo: bool) -> Self {
        let answers = (!demo).then(|| storage::folder().ok()).flatten();
        let answers = answers.map(|folder| folder.join(ANSWERS));
        Self {
            changed: (answers.as_ref())
                .map(|file| storage::load_mended(file, MAX_ANSWERS))
                .unwrap_or_default(),
            answers,
            ..Self::default()
        }
    }

    /// `None`: the user tries again.
    fn answer(&mut self, part: &str, changed: Option<bool>) {
        match changed {
            Some(changed) => self.changed.insert(part.to_owned(), changed),
            None => self.changed.remove(part),
        };
        if let Some(file) = &self.answers
            && let Err(error) = storage::save(file, &self.changed)
        {
            log::line(format_args!("PC lights: {ANSWERS} not written ({error})."));
        }
    }

    /// Its lights do not move, whatever it is sent.
    fn is_unmoved(&self, part: &LitPart) -> bool {
        self.changed.get(&part.id) == Some(&false)
    }

    /// What was chosen for it cannot show.
    fn problem<'a>(&self, part: &'a LitPart) -> Option<&'a LightProblem> {
        let expected = part.needs.is_none() && !self.is_unmoved(part) && self.shows(part).is_some();
        part.problem.as_ref().filter(|_| expected)
    }

    /// Only the user can tell whether anything moved.
    fn asks(&self, part: &LitPart) -> bool {
        part.kind == "motherboard"
            && part.needs.is_none()
            && part.problem.is_none()
            && self.own().contains_key(&part.id)
            && !self.changed.contains_key(&part.id)
    }

    fn own(&self) -> &OwnLights {
        self.ahead.as_ref().unwrap_or(&self.chosen.own)
    }

    /// What a part shows, the light of all the devices first.
    fn shows(&self, part: &LitPart) -> Option<OwnLight> {
        let shared = self.chosen.sync.look_of(&part.id).map(OwnLight::Look);
        shared.or_else(|| self.own().get(&part.id).copied())
    }

    fn is_chosen(&self, part: &LitPart) -> bool {
        self.only.as_ref().is_none_or(|only| *only == part.id)
    }

    /// The parts a change is for.
    fn set(&self) -> impl Iterator<Item = &LitPart> {
        (self.parts.iter()).filter(|part| part.needs.is_none() && !self.is_unmoved(part) && self.is_chosen(part))
    }

    fn receive(&mut self, state: &LightsState) {
        if self.answered || self.ahead.as_ref() == Some(&state.own) {
            self.ahead = None;
        }
        self.parts.clone_from(&state.parts);
        self.chosen.own.clone_from(&state.own);
        if let Some(only) = &self.only
            && self.parts.iter().all(|part| part.id != *only)
        {
            self.only = None;
        }
    }

    fn replied(&mut self, lights: &OwnLights, reply: &ReplyBody) {
        if self.ahead.as_ref() != Some(lights) {
            return;
        }
        self.error = match reply {
            ReplyBody::Done { .. } => {
                self.answered = true;
                if self.chosen.own == *lights {
                    self.ahead = None;
                }
                String::new()
            }
            ReplyBody::Error { message } => {
                self.ahead = None;
                message.clone()
            }
            other => {
                self.ahead = None;
                format!("unexpected reply: {other:?}")
            }
        };
    }

    /// `false`: they are so already.
    fn change(&mut self, own: OwnLights) -> bool {
        if own == *self.own() {
            return false;
        }
        self.ahead = Some(own);
        (self.sent, self.answered) = (false, false);
        true
    }

    /// Each part set, with the light `next` makes of the one it shows.
    fn with_each(&self, next: impl Fn(Option<OwnLight>) -> Option<OwnLight>) -> OwnLights {
        let mut own = self.own().clone();
        for part in self.set() {
            match next(self.shows(part)) {
                Some(light) => own.insert(part.id.clone(), light),
                None => own.remove(&part.id),
            };
        }
        own
    }

    /// The same, for a light the user changes: a part without any takes the one looked at.
    fn with_look(&self, change: impl Fn(&mut Look)) -> OwnLights {
        self.with_each(|light| {
            let mut look = match light {
                Some(OwnLight::Look(look)) => look,
                _ => self.look,
            };
            change(&mut look);
            Some(OwnLight::Look(look))
        })
    }

    fn take_unsent(&mut self) -> Option<OwnLights> {
        let lights = self.ahead.clone().filter(|_| !self.sent)?;
        self.sent = true;
        Some(lights)
    }

    fn can_undo(&self) -> bool {
        (self.opened.as_ref()).is_some_and(|(own, left_out)| {
            own != self.own()
                // Only what this page changes: a part that no longer follows.
                || self.parts.iter().any(|part| {
                    self.chosen.sync.on
                        && self.chosen.sync.left_out.contains(&part.id)
                        && !left_out.contains(&part.id)
                })
        })
    }

    /// The light the page shows below the parts, and which tile is chosen.
    fn card(&mut self) -> LightLook {
        let lights: Vec<_> = self.set().map(|part| self.shows(part)).collect();
        let looks: Vec<Look> = (lights.iter())
            .filter_map(|light| match light {
                Some(OwnLight::Look(look)) => Some(*look),
                _ => None,
            })
            .collect();
        if let Some(&look) = looks.first() {
            self.look = look;
        }
        let place = |pattern: Pattern| Pattern::ALL.iter().position(|&one| one == pattern).unwrap_or(0) as i32;
        let tile = |light: &Option<OwnLight>| match light {
            None => -1,
            Some(OwnLight::Dark) => DARK,
            Some(OwnLight::Look(Look { scene: Some(_), .. })) => -1,
            Some(OwnLight::Look(look)) => place(look.pattern),
        };
        let mut tiles = lights.iter().map(tile);
        let first = tiles.next().unwrap_or(-1);
        let Colour([red, green, blue]) = self.look.colour;
        LightLook {
            pattern: if tiles.all(|tile| tile == first) { first } else { -1 },
            colour: Color::from_rgb_u8(red, green, blue),
            speed: speed_of(self.look.period_ms),
            brightness: self.look.brightness.into(),
        }
    }

    fn rows(&self) -> Vec<CasePart> {
        let places = self.scene.places().map(Some).chain(std::iter::repeat(None));
        (self.parts.iter().zip(places))
            .map(|(part, place)| CasePart {
                id: part.id.as_str().into(),
                name: model_name(&part.name).into(),
                motherboard: part.kind == "motherboard",
                chosen: self.is_chosen(part),
                shows: match (part.needs, self.shows(part)) {
                    (Some(PartNeeds::Helper), _) => "helper",
                    (Some(PartNeeds::Fans), _) => "fans",
                    (Some(PartNeeds::NoWay), _) => "stuck",
                    (None, _) if self.is_unmoved(part) => "unmoved",
                    (None, _) if self.chosen.sync.look_of(&part.id).is_some() => "shared",
                    (None, None) => "own",
                    (None, Some(OwnLight::Dark)) => "dark",
                    (None, Some(OwnLight::Look(_))) => "look",
                }
                .into(),
                keeps_last: part.keeps_last,
                problem: match self.problem(part) {
                    None => "",
                    Some(LightProblem::Refused) => "refused",
                    Some(LightProblem::Held(_)) => "held",
                }
                .into(),
                held_by: match self.problem(part) {
                    Some(LightProblem::Held(app)) => app.into(),
                    _ => SharedString::default(),
                },
                asks: self.asks(part),
                sockets_only: part.kind == "motherboard" && has_no_light_of_its_own(&part.name),
                place: place.unwrap_or_else(LitPlace::default),
            })
            .collect()
    }

    fn shown(&self) -> Vec<Shown> {
        (self.parts.iter())
            .map(|part| {
                let look = match self.shows(part) {
                    Some(OwnLight::Look(look))
                        if part.needs.is_none() && part.problem.is_none() && !self.is_unmoved(part) =>
                    {
                        Some(look)
                    }
                    _ => None,
                };
                let lit = look.is_some();
                let look = look.unwrap_or_default();
                Shown {
                    lit,
                    pattern: part.nearest(look.pattern),
                    colour: look.colour,
                    period_ms: look.period_ms,
                    brightness: f32::from(look.brightness) / 100.0,
                    span: (0.0, 1.0),
                    // The nearest to it: the page cannot tell which parts paint it.
                    scene: None,
                    typed: false,
                    still: false,
                    alone: false,
                }
            })
            .collect()
    }
}

impl Controller {
    pub(crate) fn open_case_page(&mut self) {
        self.case.error.clear();
        self.case.only = None;
        self.case.opened = Some((self.case.own().clone(), self.case.chosen.sync.left_out.clone()));
        if self.case.parts.iter().any(|part| part.needs == Some(PartNeeds::Helper)) {
            // What the offer says of the helper, and of a game that may refuse its driver.
            self.look_for_anti_cheat();
            self.studio(RequestBody::Cooling);
        }
        self.look_inside();
        self.show_case();
    }

    /// Once per opening of this page or of the fans': what is there that no part tells of.
    pub(crate) fn look_inside(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if window.get_demo() {
            window.global::<CaseLights>().set_looked(true);
            return;
        }
        let started = std::thread::Builder::new()
            .name("inside the PC".to_owned())
            .spawn(move || {
                let inside = rigsapp_devices::cooling::inside();
                let _ = slint::invoke_from_event_loop(move || {
                    crate::with_controller(|controller| controller.saw_inside(&inside));
                });
            });
        if let Err(error) = started {
            log::line(format_args!("PC lights: no thread to look inside the PC ({error})."));
        }
    }

    pub(crate) fn saw_inside(&self, inside: &Inside) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let list = |names: &[&str]| ModelRc::new(VecModel::from_iter(names.iter().map(|&name| name.into())));
        let page = window.global::<CaseLights>();
        page.set_motherboard(inside.motherboard.as_str().into());
        page.set_unlit(list(&inside.unlit));
        page.set_looked(true);
        window.global::<Fans>().set_still(list(&inside.still));
    }

    pub(crate) fn case_changed(&mut self, state: &LightsState) {
        self.case.receive(state);
        self.show_case();
    }

    /// The light of all the devices, as the lights page has it now.
    pub(crate) fn case_follows(&mut self, sync: Sync) {
        if self.case.chosen.sync != sync {
            self.case.chosen.sync = sync;
            self.show_case();
        }
    }

    pub(crate) fn case_answered(&mut self, lights: &OwnLights, reply: &ReplyBody) {
        self.case.replied(lights, reply);
        self.show_case();
    }

    fn change_case(&mut self, next: impl FnOnce(&CaseView) -> OwnLights) {
        // A part with a light of its own no longer follows the others.
        let leave: Vec<String> = (self.case.set())
            .filter(|part| self.case.chosen.sync.look_of(&part.id).is_some())
            .map(|part| part.id.clone())
            .collect();
        let own = next(&self.case);
        if self.case.change(own) && !self.case.pace.running() {
            self.send_case();
        }
        if !leave.is_empty() {
            self.change_lights(|sync| sync.left_out.extend(leave));
        }
        self.show_case();
    }

    /// Did the lights of this part change? If not, it is left alone: the page says why.
    fn answer_case(&mut self, part: &str, changed: Option<bool>) {
        let Some(name) = (self.case.parts.iter()).find(|one| one.id == part).map(|one| &one.name) else {
            return;
        };
        log::line(format_args!(
            "PC lights: {name}: {}.",
            match changed {
                Some(true) => "the user saw them change",
                Some(false) => "the user saw nothing change",
                None => "tried again",
            }
        ));
        self.case.answer(part, changed);
        if changed == Some(false) {
            let mut own = self.case.own().clone();
            own.remove(part);
            if self.case.change(own) {
                self.send_case();
            }
            if self.case.chosen.sync.look_of(part).is_some() {
                self.change_lights(|sync| {
                    sync.left_out.insert(part.to_owned());
                });
            }
        }
        self.show_case();
    }

    fn undo_case(&mut self) {
        let Some((own, left_out)) = self.case.opened.clone() else {
            return;
        };
        let follow: Vec<String> = (self.case.parts.iter())
            .filter(|part| !left_out.contains(&part.id))
            .map(|part| part.id.clone())
            .collect();
        if self.case.change(own) {
            // Before the others: a part that is given a light leaves them.
            self.send_case();
        }
        self.change_lights(|sync| {
            for part in &follow {
                sync.left_out.remove(part);
            }
        });
        self.show_case();
    }

    fn send_case(&mut self) {
        let Some(lights) = self.case.take_unsent() else {
            return;
        };
        self.studio(RequestBody::SetOwnLights { lights });
        self.case.pace.start(TimerMode::SingleShot, PACE, || {
            crate::with_controller(Self::send_case);
        });
    }

    fn show_case(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let page = window.global::<CaseLights>();
        let view = &mut self.case;
        page.set_offered(!view.parts.is_empty());
        if window.get_page() == PAGE {
            let drawn = (view.parts.iter())
                .map(|part| Drawn {
                    id: part.id.clone(),
                    model: drawing(&part.id, Some(&part.kind), &part.name),
                    share: if part.kind == "motherboard" { 1.0 } else { INSIDE },
                })
                .collect();
            if let Some(height) = view.scene.lay_out(&window, drawn, Layout::Desk(LARGE)) {
                page.set_scene_height(height);
            }
        }
        page.set_look(view.card());
        page.set_rainbow(view.set().any(|part| part.shows.contains(&Pattern::Wave)));
        page.set_settable(view.set().next().is_some());
        page.set_changed_here(view.set().any(|part| view.own().contains_key(&part.id)));
        let helper = |part: &LitPart| part.needs == Some(PartNeeds::Helper) && view.is_chosen(part);
        page.set_all_stuck(
            (view.parts.iter()).all(|part| part.needs == Some(PartNeeds::NoWay) || view.is_unmoved(part)),
        );
        page.set_needs_helper(view.parts.iter().any(helper));
        page.set_can_undo(view.can_undo());
        page.set_error(view.error.as_str().into());
        update_list(page.get_parts(), view.rows(), |list| page.set_parts(list));
        self.play_case();
    }

    /// Paints the parts, and goes on while one of them moves and can be seen.
    pub(crate) fn play_case(&mut self) {
        let seen = &self.levels_view;
        if seen.page != PAGE {
            self.case.scene.leave();
        } else if !seen.focused || seen.minimized {
            let (time, since) = self.case.scene.pause(self.case.look.period_ms);
            self.paint_case(time, since);
        } else if self.case.scene.start(Self::next_case) {
            self.next_case();
        }
    }

    fn next_case(&mut self) {
        let (time, since) = self.case.scene.tick();
        if !self.paint_case(time, since) {
            self.case.scene.stop();
        }
    }

    /// `false`: nothing moves any more.
    fn paint_case(&mut self, time: Duration, since: Duration) -> bool {
        let shown = self.case.shown();
        let (Some(window), Some(picture)) = (self.window.upgrade(), self.case.scene.paint(&shown, time, since)) else {
            return false;
        };
        window.global::<CaseLights>().set_scene(picture);
        true
    }
}

/// The page asks for everything through the `CaseLights` global.
pub fn connect(window: &AppWindow) {
    fn change(change: impl Fn(&mut Look)) {
        crate::with_controller(|controller| controller.change_case(|view| view.with_look(change)));
    }

    let page = window.global::<CaseLights>();
    page.on_choose(|part| {
        crate::with_controller(|controller| {
            let view = &mut controller.case;
            let again = view.only.as_deref() == Some(part.as_str());
            view.only = (!again).then(|| part.into());
            controller.show_case();
        });
    });
    page.on_set_pattern(|index| {
        if index == DARK {
            crate::with_controller(|controller| {
                controller.change_case(|view| view.with_each(|_| Some(OwnLight::Dark)));
            });
        } else if let Some(&pattern) = usize::try_from(index).ok().and_then(|index| Pattern::ALL.get(index)) {
            change(|look| {
                look.pattern = pattern;
                look.scene = None;
            });
        }
    });
    page.on_set_colour(|colour| {
        change(|look| {
            look.colour = Colour([colour.red(), colour.green(), colour.blue()]);
            look.scene = None;
        });
    });
    page.on_type_colour(|text| {
        if let Ok(colour) = text.trim().parse() {
            change(|look| {
                look.colour = colour;
                look.scene = None;
            });
        }
    });
    page.on_set_speed(|speed| change(|look| look.period_ms = period_of(speed)));
    page.on_set_brightness(|percent| {
        let (least, most) = (f32::from(*BRIGHTNESS.start()), f32::from(*BRIGHTNESS.end()));
        change(|look| look.brightness = percent.round().clamp(least, most) as u8);
    });
    page.on_give_back(|| {
        crate::with_controller(|controller| controller.change_case(|view| view.with_each(|_| None)));
    });
    page.on_answer(|part, changed| {
        crate::with_controller(|controller| controller.answer_case(&part, Some(changed)));
    });
    page.on_try_again(|part| {
        crate::with_controller(|controller| controller.answer_case(&part, None));
    });
    page.on_arrange(|width| {
        // Slint may ask while the controller updates the window.
        Timer::single_shot(Duration::ZERO, move || {
            crate::with_controller(|controller| {
                controller.case.scene.width = width;
                controller.show_case();
            });
        });
    });
    page.on_undo(|| crate::with_controller(Controller::undo_case));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(id: &str, shows: &[Pattern], needs: Option<PartNeeds>) -> LitPart {
        LitPart {
            id: id.to_owned(),
            name: id.to_owned(),
            kind: "cooler".to_owned(),
            shows: shows.to_vec(),
            needs,
            problem: None,
            keeps_last: false,
        }
    }

    fn view() -> CaseView {
        let mut view = CaseView::default();
        view.receive(&LightsState {
            parts: vec![
                part("board", &Pattern::ALL[..3], None),
                part("kraken", &Pattern::ALL, None),
                part("link", &Pattern::ALL, Some(PartNeeds::Fans)),
            ],
            ..LightsState::default()
        });
        view.opened = Some((view.own().clone(), BTreeSet::new()));
        view
    }

    #[test]
    fn a_change_is_for_the_parts_chosen_that_can_be_set() {
        let mut view = view();
        assert_eq!(view.card().pattern, -1, "each shows its own light");
        let own = view.with_look(|look| look.pattern = Pattern::Wave);
        assert_eq!(own.keys().collect::<Vec<_>>(), ["board", "kraken"]);
        assert!(view.change(own.clone()) && !view.change(own) && view.can_undo());
        assert_eq!(view.card().pattern, 3);
        let shown = view.shown();
        assert_eq!(
            (shown[0].pattern, shown[1].pattern, shown[2].lit),
            (Pattern::Cycle, Pattern::Wave, false),
            "each as near as it can"
        );

        view.only = Some("board".to_owned());
        view.change(view.with_each(|_| Some(OwnLight::Dark)));
        assert_eq!(view.card().pattern, DARK);
        view.only = None;
        assert_eq!(view.card().pattern, -1, "they differ");
        // Each keeps the rest of its light; one that was dark takes the light looked at.
        view.change(view.with_look(|look| look.brightness = 40));
        assert_eq!(view.card().pattern, 3);
        view.change(view.with_each(|_| None));
        assert!(!view.can_undo());
    }

    #[test]
    fn the_light_of_all_the_devices_shows_first() {
        let mut view = view();
        view.change(view.with_each(|_| Some(OwnLight::Dark)));
        view.chosen.sync = Sync {
            on: true,
            ..Sync::default()
        };
        assert_eq!(view.rows()[0].shows, "shared");
        assert!(view.shown()[0].lit);
        view.chosen.sync.left_out.insert("board".to_owned());
        assert_eq!(
            (view.rows()[0].shows.as_str(), view.rows()[1].shows.as_str()),
            ("dark", "shared")
        );
        assert!(view.can_undo());
    }

    #[test]
    fn the_page_says_when_a_light_changes_nothing() {
        let mut view = view();
        view.parts[0].kind = "motherboard".to_owned();
        view.parts[0].name = "Gigabyte A620M GAMING X".to_owned();
        assert!(!view.rows()[0].asks && view.rows()[0].sockets_only && !view.rows()[1].sockets_only);
        view.change(view.with_look(|_| {}));
        assert!(view.rows()[0].asks && !view.rows()[1].asks, "a cooler says it itself");

        view.parts[0].problem = Some(LightProblem::Held("RGB Fusion".to_owned()));
        let row = view.rows().remove(0);
        assert_eq!(
            (row.problem.as_str(), row.held_by.as_str(), row.asks),
            ("held", "RGB Fusion", false)
        );
        view.parts[0].problem = Some(LightProblem::Refused);
        assert_eq!(view.rows()[0].problem, "refused");
        assert!(!view.shown()[0].lit, "drawn as it is");
        view.parts[0].problem = None;

        view.answer("board", Some(false));
        assert_eq!((view.rows()[0].shows.as_str(), view.rows()[0].asks), ("unmoved", false));
        assert!(!view.shown()[0].lit && view.set().all(|part| part.id == "kraken"));
        view.answer("board", None);
        assert!(view.rows()[0].asks && view.shown()[0].lit);
        view.answer("board", Some(true));
        assert!(!view.rows()[0].asks && view.shown()[0].lit);
    }

    #[test]
    fn a_change_shows_until_the_service_says_it() {
        let mut view = view();
        view.change(view.with_look(|_| {}));
        let sent = view.take_unsent().unwrap();
        assert!(view.take_unsent().is_none());
        view.replied(&sent, &ReplyBody::Done { warnings: Vec::new() });
        assert_eq!(*view.own(), sent);
        view.only = Some("kraken".to_owned());
        view.receive(&LightsState {
            own: sent.clone(),
            parts: vec![part("board", &Pattern::ALL, None)],
            ..LightsState::default()
        });
        assert!(view.ahead.is_none() && view.only.is_none(), "that part was unplugged");
        view.change(OwnLights::new());
        let message = "no".to_owned();
        view.replied(&OwnLights::new(), &ReplyBody::Error { message });
        assert_eq!((view.own(), view.error.as_str()), (&sent, "no"));
    }
}
