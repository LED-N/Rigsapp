//! One change to what is on a deck.

use serde::{Deserialize, Serialize};

use super::{Dial, Face, Info, Key, Layout, Page, Profile, Rest, Shape, Step};
use crate::light_show::Colour;

/// Profiles go by their place (0: the everyday one), pages by their number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum Edit {
    /// Rigsapp drives this deck from now on: with a few keys `ready`, or nothing on it.
    Start {
        ready: bool,
    },
    /// Rigsapp leaves this deck alone again. What was on it is forgotten.
    Leave,
    Brightness {
        percent: u8,
    },
    /// `None`: never.
    RestAfter {
        minutes: Option<u16>,
    },
    RestShows {
        rest: Rest,
    },
    Glow {
        colour: Option<Colour>,
    },
    Info {
        info: Info,
    },
    /// `None`: nothing on this key any more.
    Key {
        profile: usize,
        page: u16,
        key: u8,
        set: Option<Box<Key>>,
    },
    /// Each takes the place of the other.
    SwapKeys {
        profile: usize,
        page: u16,
        from: u8,
        to: u8,
    },
    Dial {
        profile: usize,
        page: u16,
        dial: u8,
        set: Option<Box<Dial>>,
    },
    AddPage {
        profile: usize,
        name: String,
    },
    /// A page behind a key.
    AddFolder {
        profile: usize,
        page: u16,
        key: u8,
        name: String,
    },
    RenamePage {
        profile: usize,
        page: u16,
        name: String,
    },
    /// With the folders on it.
    RemovePage {
        profile: usize,
        page: u16,
    },
    /// Earlier (`by` below 0) or later among its sisters.
    MovePage {
        profile: usize,
        page: u16,
        by: i8,
    },
    /// Empty, or a copy of another.
    AddProfile {
        name: String,
        copy_of: Option<usize>,
    },
    RenameProfile {
        profile: usize,
        name: String,
    },
    RemoveProfile {
        profile: usize,
    },
    Programs {
        profile: usize,
        programs: Vec<String>,
    },
    /// The deck shows this page now; nothing is kept.
    Show {
        profile: usize,
        page: u16,
    },
    /// The deck goes dark, or lights up again, now; nothing is kept.
    Sleep {
        on: bool,
    },
    #[serde(other)]
    Unknown,
}

impl Edit {
    /// `layout` changed this way, checked. `None` for a deck that is left alone.
    pub fn apply(&self, layout: Option<&Layout>, shape: Shape) -> Result<Option<Layout>, String> {
        match self {
            Self::Start { ready: true } => return Ok(Some(Layout::ready(shape))),
            Self::Start { ready: false } => return Ok(Some(Layout::empty())),
            Self::Leave => return Ok(None),
            Self::Unknown => return Err("this service does not know this change".to_owned()),
            _ => {}
        }
        let mut layout = layout.ok_or("Rigsapp does not drive this deck yet")?.clone();
        self.change(&mut layout, shape)?;
        layout.check()?;
        Ok(Some(layout))
    }

    fn change(&self, layout: &mut Layout, shape: Shape) -> Result<(), String> {
        match self {
            Self::Brightness { percent } => layout.brightness = *percent,
            Self::RestAfter { minutes } => layout.rest_after = *minutes,
            Self::RestShows { rest } => layout.rest = *rest,
            Self::Glow { colour } => layout.glow = *colour,
            Self::Info { info } => layout.info = info.clone(),
            Self::Key {
                profile,
                page,
                key,
                set,
            } => {
                has(*key, shape.inputs())?;
                let page = page_in(layout, *profile, *page)?;
                match set {
                    Some(set) => {
                        if !shape.releases && !set.hold.is_empty() {
                            return Err("this deck does not tell a long press".to_owned());
                        }
                        page.keys.insert(*key, (**set).clone());
                    }
                    None => drop(page.keys.remove(key)),
                }
                drop_orphans(layout, *profile);
            }
            Self::SwapKeys {
                profile,
                page,
                from,
                to,
            } => {
                has(*from, shape.inputs())?;
                has(*to, shape.inputs())?;
                let page = page_in(layout, *profile, *page)?;
                let (first, second) = (page.keys.remove(from), page.keys.remove(to));
                page.keys.extend(first.map(|key| (*to, key)));
                page.keys.extend(second.map(|key| (*from, key)));
            }
            Self::Dial {
                profile,
                page,
                dial,
                set,
            } => {
                has(*dial, shape.dials)?;
                let page = page_in(layout, *profile, *page)?;
                match set {
                    Some(set) if !shape.releases && !(set.held_left.is_empty() && set.held_right.is_empty()) => {
                        return Err("this deck does not tell a dial held down".to_owned());
                    }
                    Some(set) => drop(page.dials.insert(*dial, (**set).clone())),
                    None => drop(page.dials.remove(dial)),
                }
                drop_orphans(layout, *profile);
            }
            Self::AddPage { profile, name } => {
                let profile = profile_in(layout, *profile)?;
                let id = free_id(profile);
                profile.pages.push(Page {
                    id,
                    name: name.clone(),
                    ..Page::default()
                });
            }
            Self::AddFolder {
                profile,
                page,
                key,
                name,
            } => {
                has(*key, shape.keys.max(shape.buttons))?;
                let profile = profile_in(layout, *profile)?;
                let id = free_id(profile);
                let from = profile.pages.iter_mut().find(|known| known.id == *page);
                let folder = Key {
                    face: Face {
                        text: name.clone(),
                        ..Face::icon("folder")
                    },
                    press: vec![Step::OpenPage { page: id }],
                    ..Key::default()
                };
                from.ok_or("no such page")?.keys.insert(*key, folder);
                let back = Key {
                    face: Face::icon("back"),
                    press: vec![Step::Back],
                    ..Key::default()
                };
                profile.pages.push(Page {
                    id,
                    name: name.clone(),
                    parent: Some(*page),
                    keys: [(0, back)].into(),
                    ..Page::default()
                });
            }
            Self::RenamePage { profile, page, name } => page_in(layout, *profile, *page)?.name.clone_from(name),
            Self::RemovePage { profile, page } => {
                let index = *profile;
                let profile = profile_in(layout, index)?;
                profile.pages.retain(|known| known.id != *page);
                let opens = |step: &Step| *step == Step::OpenPage { page: *page };
                for known in &mut profile.pages {
                    known.keys.retain(|_, key| !key.press.iter().any(opens));
                }
                drop_orphans(layout, index);
            }
            Self::MovePage { profile, page, by } => {
                let profile = profile_in(layout, *profile)?;
                let beside = profile.beside(*page, isize::from(*by)).ok_or("no such page")?;
                let place = |id| profile.pages.iter().position(|known| known.id == id);
                if let (Some(from), Some(to)) = (place(*page), place(beside)) {
                    let moved = profile.pages.remove(from);
                    profile.pages.insert(to, moved);
                }
            }
            Self::AddProfile { name, copy_of } => {
                let pages = match copy_of {
                    Some(copied) => profile_in(layout, *copied)?.pages.clone(),
                    None => vec![Page::default()],
                };
                layout.profiles.push(Profile {
                    name: name.clone(),
                    programs: Vec::new(),
                    pages,
                });
            }
            Self::RenameProfile { profile: 0, .. } | Self::RemoveProfile { profile: 0 } => {
                return Err("the everyday profile stays".to_owned());
            }
            Self::RenameProfile { profile, name } => {
                let known = profile_in(layout, *profile)?;
                let old = std::mem::replace(&mut known.name, name.clone());
                for_all_steps(layout, |step| {
                    if let Step::Profile { name: named } = step
                        && *named == old
                    {
                        named.clone_from(name);
                    }
                });
            }
            Self::RemoveProfile { profile } => {
                profile_in(layout, *profile)?;
                layout.profiles.remove(*profile);
            }
            Self::Programs { profile: 0, .. } => return Err("the everyday profile is for all programs".to_owned()),
            Self::Programs { profile, programs } => {
                profile_in(layout, *profile)?.programs = programs.iter().map(|p| p.trim().to_owned()).collect();
            }
            Self::Show { profile, page } => drop(page_in(layout, *profile, *page)?),
            Self::Start { .. } | Self::Leave | Self::Sleep { .. } | Self::Unknown => {}
        }
        Ok(())
    }
}

fn has(one: u8, count: u8) -> Result<(), String> {
    (one < count)
        .then_some(())
        .ok_or_else(|| "this deck does not have it".to_owned())
}

fn profile_in(layout: &mut Layout, index: usize) -> Result<&mut Profile, String> {
    layout
        .profiles
        .get_mut(index)
        .ok_or_else(|| "no such profile".to_owned())
}

fn page_in(layout: &mut Layout, profile: usize, id: u16) -> Result<&mut Page, String> {
    let pages = &mut profile_in(layout, profile)?.pages;
    pages
        .iter_mut()
        .find(|page| page.id == id)
        .ok_or_else(|| "no such page".to_owned())
}

fn free_id(profile: &Profile) -> u16 {
    (0..=u16::MAX)
        .find(|&id| profile.page(id).is_none())
        .unwrap_or_default()
}

/// The folders no key opens any more go, with those on them.
fn drop_orphans(layout: &mut Layout, profile: usize) {
    let Some(profile) = layout.profiles.get_mut(profile) else {
        return;
    };
    loop {
        let orphan = profile.pages.iter().find(|page| {
            let opened = |parent: &Page| {
                let steps = parent.keys.values().flat_map(Key::steps);
                steps
                    .chain(parent.dials.values().flat_map(Dial::steps))
                    .any(|step| *step == Step::OpenPage { page: page.id })
            };
            page.parent
                .is_some_and(|parent| !profile.page(parent).is_some_and(opened))
        });
        let Some(id) = orphan.map(|page| page.id) else { return };
        profile.pages.retain(|page| page.id != id);
    }
}

fn for_all_steps(layout: &mut Layout, mut change: impl FnMut(&mut Step)) {
    for page in layout.profiles.iter_mut().flat_map(|profile| &mut profile.pages) {
        for key in page.keys.values_mut() {
            let steps = key.press.iter_mut().chain(&mut key.hold).chain(&mut key.double);
            steps.for_each(&mut change);
            key.again
                .iter_mut()
                .flat_map(|again| &mut again.press)
                .for_each(&mut change);
        }
        for dial in page.dials.values_mut() {
            let steps = dial.left.iter_mut().chain(&mut dial.right);
            steps.chain(&mut dial.press).chain(&mut dial.tap).for_each(&mut change);
            let held = dial.held_left.iter_mut().chain(&mut dial.held_right);
            held.for_each(&mut change);
        }
    }
}
