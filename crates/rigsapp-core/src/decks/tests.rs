use super::*;
use crate::screen::sample;

const PLUS: Shape = Shape {
    keys: 8,
    buttons: 0,
    columns: 4,
    dials: 4,
    releases: true,
};

fn change(layout: &Layout, edit: Edit) -> Layout {
    edit.apply(Some(layout), PLUS).unwrap().unwrap()
}

fn pressing(step: Step) -> Option<Box<Key>> {
    Some(Box::new(Key {
        press: vec![step],
        ..Key::default()
    }))
}

#[test]
fn a_ready_layout_fits_every_deck_and_the_file() {
    for shape in [
        PLUS,
        Shape { keys: 6, ..PLUS },
        Shape {
            keys: 0,
            buttons: 3,
            columns: 0,
            dials: 0,
            releases: true,
        },
    ] {
        let layout = Layout::ready(shape);
        layout.check().unwrap();
        let page = &layout.profiles[0].pages[0];
        assert!(page.keys.keys().all(|&key| key < shape.inputs()));
        let path = std::env::temp_dir().join(format!("rigsapp-decks-{}-{}.json", std::process::id(), shape.keys));
        let layouts: Layouts = [("one".to_owned(), layout)].into();
        storage::save(&path, &layouts).unwrap();
        assert_eq!(load(&path).unwrap(), layouts);
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn a_folder_goes_with_the_key_that_opens_it() {
    let folder = |page, key| Edit::AddFolder {
        profile: 0,
        page,
        key,
        name: "Musique".to_owned(),
    };
    let layout = change(&Layout::empty(), folder(0, 3));
    let layout = change(&layout, folder(1, 5));
    let ids: Vec<_> = layout.profiles[0]
        .pages
        .iter()
        .map(|page| (page.id, page.parent))
        .collect();
    assert_eq!(ids, [(0, None), (1, Some(0)), (2, Some(1))]);
    // Without its way back, a folder would be a trap.
    let remove = |page, key| Edit::Key {
        profile: 0,
        page,
        key,
        set: None,
    };
    assert!(remove(1, 0).apply(Some(&layout), PLUS).is_err());
    // Moved, its key still opens it.
    let layout = change(
        &layout,
        Edit::SwapKeys {
            profile: 0,
            page: 0,
            from: 3,
            to: 4,
        },
    );
    assert_eq!(layout.profiles[0].pages.len(), 3);
    assert_eq!(change(&layout, remove(0, 4)).profiles[0].pages.len(), 1);
}

#[test]
fn pages_follow_one_another_in_their_folder() {
    let page = |name: &str| Edit::AddPage {
        profile: 0,
        name: name.to_owned(),
    };
    let layout = change(&change(&Layout::empty(), page("b")), page("c"));
    let profile = &layout.profiles[0];
    assert_eq!(
        [profile.beside(0, 1), profile.beside(2, 1), profile.beside(0, -1)],
        [Some(1), Some(0), Some(2)]
    );
    let moved = change(
        &layout,
        Edit::MovePage {
            profile: 0,
            page: 2,
            by: -1,
        },
    );
    assert_eq!(
        moved.profiles[0].pages.iter().map(|page| page.id).collect::<Vec<_>>(),
        [0, 2, 1]
    );
    assert!(
        change(&layout, Edit::RemovePage { profile: 0, page: 0 }).profiles[0]
            .page(0)
            .is_none()
    );
    let one = Layout::empty();
    assert!(
        Edit::RemovePage { profile: 0, page: 0 }
            .apply(Some(&one), PLUS)
            .is_err()
    );
}

#[test]
fn a_program_has_one_profile_and_a_renamed_profile_is_followed() {
    let add = |name: &str| Edit::AddProfile {
        name: name.to_owned(),
        copy_of: None,
    };
    let programs = |profile, program: &str| Edit::Programs {
        profile,
        programs: vec![program.to_owned()],
    };
    let layout = change(&change(&Layout::empty(), add("Jeu")), add("Montage"));
    let layout = change(&layout, programs(1, "Game.exe"));
    assert_eq!(
        [layout.profile_of("game.EXE"), layout.profile_of("other.exe")],
        [Some(1), None]
    );
    assert!(programs(2, "game.exe").apply(Some(&layout), PLUS).is_err());
    assert!(programs(0, "x.exe").apply(Some(&layout), PLUS).is_err());
    let step = Step::Profile { name: "Jeu".to_owned() };
    let layout = change(
        &layout,
        Edit::Key {
            profile: 0,
            page: 0,
            key: 0,
            set: pressing(step),
        },
    );
    let layout = change(
        &layout,
        Edit::RenameProfile {
            profile: 1,
            name: "Partie".to_owned(),
        },
    );
    let press = &layout.profiles[0].pages[0].keys[&0].press;
    assert_eq!(
        press[..],
        [Step::Profile {
            name: "Partie".to_owned()
        }]
    );
}

#[test]
fn a_deck_only_takes_what_it_has() {
    let on = |key, set| Edit::Key {
        profile: 0,
        page: 0,
        key,
        set,
    };
    let layout = Layout::empty();
    assert!(on(8, pressing(Step::Sleep)).apply(Some(&layout), PLUS).is_err());
    assert!(
        on(0, pressing(Step::Wait { ms: 0 }))
            .apply(Some(&layout), PLUS)
            .is_err()
    );
    let held = Some(Box::new(Key {
        hold: vec![Step::Sleep],
        ..Key::default()
    }));
    assert!(on(0, held.clone()).apply(Some(&layout), PLUS).is_ok());
    assert!(
        on(0, held)
            .apply(
                Some(&layout),
                Shape {
                    releases: false,
                    ..PLUS
                }
            )
            .is_err()
    );
    assert!(Edit::Brightness { percent: 50 }.apply(None, PLUS).is_err());
    assert_eq!(Edit::Leave.apply(Some(&layout), PLUS), Ok(None));
}

/// Writes blocks as wide as the letters.
struct Blocks;

impl face::Writer for Blocks {
    fn write(&mut self, text: &str, height: usize, width: usize, _: usize) -> face::Shape {
        let width = (text.chars().count() * height / 2).min(width);
        face::Shape {
            width,
            height,
            covered: vec![255; width * height],
        }
    }
}

#[test]
fn every_icon_is_drawn_inside_its_square() {
    for name in icons::names() {
        let covered = icons::draw(name, 48);
        let share = covered.iter().map(|&share| u32::from(share)).sum::<u32>() / (48 * 48);
        assert!((8..160).contains(&share), "{name}: {share}");
        let edge = |at: usize| !(48..47 * 48).contains(&at) || at % 48 == 0 || at % 48 == 47;
        assert!(
            covered.iter().enumerate().all(|(at, &share)| !edge(at) || share == 0),
            "{name} is cut"
        );
    }
    assert!(icons::draw("nothing", 48).is_empty());
}

#[test]
fn a_face_holds_its_picture_and_its_words() {
    let red = face::Raster::plain(30, 10, Colour([200, 0, 0]));
    let face = Face {
        text: "abc".to_owned(),
        ..Face::default()
    };
    let at = |raster: &face::Raster, x: usize, y: usize| raster.rgb[(y * 72 + x) * 3];
    let drawn = face::draw(&face, "abc", (72, 72), Some(&red), &mut Blocks);
    assert_eq!([at(&drawn, 3, 3), at(&drawn, 36, 60)], [200, 0xF2]);
    // Nothing behind it: in the middle.
    let drawn = face::draw(&face, "abc", (72, 72), None, &mut Blocks);
    assert_eq!([at(&drawn, 36, 36), at(&drawn, 36, 60)], [0xF2, 0x1C]);
    // No deck is too small or too wide for it.
    for size in [(60, 60), (200, 100), (60, 90), (80, 120), (248, 58), (458, 196)] {
        for place in [Place::Top, Place::Middle, Place::Bottom] {
            let face = Face {
                place,
                size: Size::Large,
                ..Face::icon("play")
            };
            face::draw(&face, "abcdefgh", size, None, &mut Blocks);
        }
    }
}

#[test]
fn the_pc_s_facts_are_written_in_the_user_s_words() {
    let words = |french| Live::ALL.map(|live| live.words(&sample(french)));
    assert!(words(true).iter().all(|words| !words.is_empty()));
    assert!(words(true)[2].contains('\u{202F}') || words(true)[2].ends_with(" %"));
    assert!(words(false)[2].ends_with('%'));
    assert_eq!(Live::Processor.words(&Facts::default()), "–");
}

use crate::screen::Facts;

#[test]
fn a_film_is_kept_and_turns() {
    let frame = |value| (face::Raster::plain(4, 2, Colour([value; 3])), 100 + u16::from(value));
    let film = pictures::Film {
        frames: vec![frame(1), frame(2)],
    };
    assert_eq!(
        [film.at(0), film.at(100), film.at(101), film.at(203)],
        [(0, Some(101)), (0, Some(1)), (1, Some(102)), (0, Some(101))]
    );
    let folder = std::env::temp_dir().join(format!("rigsapp-deck-pictures-{}", std::process::id()));
    let name = pictures::save(&folder, &film).unwrap();
    assert_eq!(pictures::save(&folder, &film).unwrap(), name);
    assert_eq!(pictures::load(&folder, &name).unwrap(), film);
    assert!(pictures::load(&folder, "../../secret0000").is_err());
    std::fs::remove_dir_all(folder).unwrap();
}
