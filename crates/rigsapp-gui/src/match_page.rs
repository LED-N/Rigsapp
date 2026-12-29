//! The user's matches on the keys, in the Lighting section of the keyboard page: what the controller
//! does for `ui/matches.slint`. The drawing plays an invented match while it is open
//! ([`crate::view::light::Preview`]).

use std::time::Instant;

use rigsapp_core::light_show::Colour;
use rigsapp_core::matches::{Game, Look, Looks, Match, Part, Role};
use rigsapp_ipc::KeyboardEdit;
use slint::{Color, ComponentHandle, ModelRc, VecModel};

use crate::view::light::{MATCH_STILL, shown};
use crate::{
    AppWindow, Controller, MatchCard, MatchEditor, MatchGame, MatchPart, NoticeKind, sync_rows, with_controller,
};

/// As in the files, for the words of the page.
fn name(part: Part) -> &'static str {
    match part {
        Part::Health => "health",
        Part::Mana => "mana",
        Part::Armour => "armour",
        Part::Shield => "shield",
        Part::Food => "food",
        Part::Experience => "experience",
        Part::Ammunition => "ammunition",
        Part::Grenades => "grenades",
        Part::Bomb => "bomb",
        Part::Spells => "spells",
        Part::Abilities => "abilities",
        Part::Items => "items",
        Part::Daylight => "daylight",
        Part::Summoners => "summoners",
        Part::Allies => "allies",
        Part::Enemies => "enemies",
        Part::Dragon => "dragon",
        Part::Baron => "baron",
        Part::Boost => "boost",
        Part::Blue => "blue",
        Part::Orange => "orange",
        Part::Clock => "clock",
        Part::Events => "events",
    }
}

fn hues(look: &Look, game: Game) -> ModelRc<Color> {
    let hues = game.parts().iter().map(|part| shown(look.colour(*part)));
    ModelRc::new(VecModel::from(hues.collect::<Vec<_>>()))
}

impl Controller {
    fn looks(&self) -> Option<&Looks> {
        self.keyboard.details()?.matches.as_ref()
    }

    /// The game whose choices are shown.
    pub(crate) fn game_chosen(&self) -> Game {
        let missing = self
            .keyboard
            .details()
            .map_or(&[][..], |details| &details.missing_games);
        let found = || Game::ALL.into_iter().find(|game| !missing.contains(game));
        self.light.view.game.or_else(found).unwrap_or(Game::League)
    }

    /// An invented match for the small screen: of the game whose setup is shown, or of one shown on the
    /// keys.
    pub(crate) fn sample_on_screen(&self) -> Option<Match> {
        let looks = self.looks()?;
        let own = self.setup.program().and_then(Game::of_program);
        let game = own.or_else(|| looks.on().next())?;
        Some(Match::sample(game, MATCH_STILL))
    }

    fn part_at(&self, index: usize) -> Part {
        let parts = self.game_chosen().parts();
        parts[index.min(parts.len() - 1)]
    }

    fn change_look(&mut self, change: impl FnOnce(&mut Look)) {
        let game = self.game_chosen();
        let Some(mut look) = self.looks().map(|looks| looks.of(game)) else {
            return;
        };
        change(&mut look);
        self.edit_keyboard(KeyboardEdit::Match { game, look });
    }

    fn choose_game(&mut self, index: i32) {
        let chosen = usize::try_from(index).ok().and_then(|index| Game::ALL.get(index));
        if let Some(&game) = chosen {
            self.light.view.game = Some(game);
            self.light.match_part = 0;
            // Its invented match starts where most of it shows.
            let now = Instant::now();
            self.light.began = now.checked_sub(MATCH_STILL).unwrap_or(now);
            self.show_keyboard();
        }
    }

    fn choose_match_part(&mut self, index: i32) {
        self.light.match_part = usize::try_from(index).unwrap_or(0);
        self.show_keyboard();
    }

    /// A key clicked on the drawing: what it shows is chosen.
    pub(crate) fn match_takes_click(&mut self, key: &str) {
        let game = self.game_chosen();
        let part = Role::of(game, key).map_or(Part::Events, |role| role.part);
        if let Some(index) = game.parts().iter().position(|known| *known == part) {
            self.light.match_part = index;
            self.show_keyboard();
        }
    }

    fn set_part_colour(&mut self, colour: Option<Colour>) {
        let part = self.part_at(self.light.match_part);
        self.change_look(|look| look.set_colour(part, colour));
    }

    pub(crate) fn show_matches(&self, window: &AppWindow) {
        let editor = window.global::<MatchEditor>();
        let (Some(looks), Some(details)) = (self.looks(), self.keyboard.details()) else {
            editor.set_shown(MatchCard::default());
            return;
        };
        let game = self.game_chosen();
        let look = looks.of(game);
        let part = self.part_at(self.light.match_part);
        let missing = |game: Game| details.missing_games.contains(&game);
        let games = Game::ALL.map(|game| {
            let look = looks.of(game);
            MatchGame {
                name: game.name().into(),
                on: look.on,
                missing: missing(game),
                hues: hues(&look, game),
            }
        });
        sync_rows(&self.light.match_games, games.to_vec());
        let parts = game.parts().iter().map(|&part| MatchPart {
            part: name(part).into(),
            hue: shown(look.colour(part)),
            shown: look.shows(part),
        });
        sync_rows(&self.light.match_parts, parts.collect());
        editor.set_shown(MatchCard {
            there: true,
            game: Game::ALL.iter().position(|known| *known == game).unwrap_or(0) as i32,
            id: game.id().into(),
            name: game.name().into(),
            missing: missing(game),
            seen: game.is_seen(),
            restart: game.must_be_connected(),
            playing: looks.on().count() as i32,
            on: look.on,
            keep_others: look.keep_others,
            part: self.light.match_part as i32,
            has_colour: part.has_colour(),
            changed: look.colours.contains_key(&part),
            screen: details.can.screen,
            on_screen: self.setup.shows_games(),
        });
    }

    /// The Screen tab, with a page for the match.
    fn open_match_screen(&mut self) {
        self.show_setup_tab(3);
        self.change_setup(|setup, _| setup.show_games());
    }
}

pub fn bind(window: &AppWindow, games: ModelRc<MatchGame>, parts: ModelRc<MatchPart>) {
    window.global::<MatchEditor>().set_games(games);
    window.global::<MatchEditor>().set_parts(parts);
}

pub fn connect(window: &AppWindow) {
    let editor = window.global::<MatchEditor>();
    editor.on_choose_game(|index| with_controller(|c| c.choose_game(index)));
    editor.on_turn(|on| with_controller(|c| c.change_look(|look| look.on = on)));
    editor.on_choose(|index| with_controller(|c| c.choose_match_part(index)));
    editor.on_show(|index, on| {
        with_controller(|c| {
            let part = c.part_at(usize::try_from(index).unwrap_or(0));
            c.change_look(|look| look.show(part, on));
        });
    });
    editor.on_set_colour(|colour: Color| {
        let colour = Colour([colour.red(), colour.green(), colour.blue()]);
        with_controller(|c| c.set_part_colour(Some(colour)));
    });
    editor.on_set_colour_text(|text| {
        with_controller(|c| match text.trim().parse::<Colour>() {
            Ok(colour) => c.set_part_colour(Some(colour)),
            Err(error) => {
                if let Some(window) = c.window.upgrade() {
                    c.show_notice(&window, NoticeKind::KeyboardFailed, "", vec![error]);
                }
            }
        });
    });
    editor.on_usual_colour(|| with_controller(|c| c.set_part_colour(None)));
    editor.on_keep_others(|on| with_controller(|c| c.change_look(|look| look.keep_others = on)));
    editor.on_open_screen(|| with_controller(Controller::open_match_screen));
}
