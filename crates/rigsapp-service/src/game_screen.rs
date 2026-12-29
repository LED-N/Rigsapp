//! The matches that a game tells nobody, read on the screen ([`rigsapp_core::matches::seen`]): a small part of
//! the game's window, a few times a second, only while that window is in front. Nothing is opened, read or
//! added in the game, and no picture is kept.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use rigsapp_core::matches::seen::{Area, Match, Picture, Reader};
use rigsapp_core::matches::{self, Game};

use crate::matches::say_whether_shown;

#[cfg(windows)]
mod win32;

/// Between two looks at a match.
pub const PACE: Duration = Duration::from_millis(250);
/// The same while the game shows none.
pub const SLOW: Duration = Duration::from_secs(1);
/// How many looks in a row may find nothing (a menu, the inventory) before the match counts as over.
const NOTHING: u32 = 20;

/// The window of a game, as long as it is in front.
pub trait Screen {
    /// `None`: it is not in front any more.
    fn size(&self) -> Option<(u32, u32)>;
    fn look(&mut self, area: Area) -> Result<&[[u8; 4]], String>;
}

/// The window in front, if it is one of this game.
#[cfg(windows)]
pub fn open(game: Game) -> Option<Box<dyn Screen>> {
    Some(Box::new(win32::Front::open(game)?))
}

#[cfg(not(windows))]
pub fn open(_: Game) -> Option<Box<dyn Screen>> {
    None
}

/// Follows whichever of these games is in front (`fronts` says when that changes). `tell` returns `false`
/// when nobody wants to know.
pub fn follow(
    fronts: &Receiver<Option<Game>>,
    open: &dyn Fn(Game) -> Option<Box<dyn Screen>>,
    tell: &mut dyn FnMut(Option<matches::Match>) -> bool,
    paces: (Duration, Duration),
) {
    let start = Instant::now();
    let mut front = fronts.recv();
    while let Ok(game) = front {
        let seen = game.and_then(|game| Some((Reader::new(game)?, open(game)?)));
        let Some((reader, screen)) = seen else {
            front = fronts.recv();
            continue;
        };
        match watch(reader, screen, fronts, tell, start, paces) {
            Some(next) => front = next.map_or_else(|| fronts.recv(), Ok),
            None => return,
        }
    }
}

/// One window, until another comes to the front: `Some`, with what `fronts` said of it if that is known.
/// `None`: nobody wants to know any more.
fn watch(
    mut reader: Reader,
    mut screen: Box<dyn Screen>,
    fronts: &Receiver<Option<Game>>,
    tell: &mut dyn FnMut(Option<matches::Match>) -> bool,
    start: Instant,
    (pace, slow): (Duration, Duration),
) -> Option<Option<Option<Game>>> {
    let mut last: Option<Match> = None;
    let mut nothing = 0;
    let mut refused = false;
    let next = loop {
        let Some((width, height)) = screen.size() else {
            break None;
        };
        let seen = reader.area(width, height).and_then(|area| match screen.look(area) {
            Ok(points) => {
                let picture = Picture {
                    width: area.width,
                    points,
                };
                reader.read(&picture, width, height)
            }
            Err(error) => {
                if !std::mem::replace(&mut refused, true) {
                    crate::log::line(format_args!(
                        "{}: the screen cannot be read: {error}.",
                        reader.game().name()
                    ));
                }
                None
            }
        });
        match seen {
            Some(seen) => {
                nothing = 0;
                if last.as_ref().is_none_or(|last| last.seen != seen) {
                    if last.is_none() {
                        say_whether_shown(reader.game(), true);
                    }
                    let now = u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX);
                    let game = Match::follow(reader.game(), last.as_ref(), seen, now);
                    last = Some(game.clone());
                    if !tell(Some(matches::Match::Seen(Box::new(game)))) {
                        return None;
                    }
                }
            }
            None => {
                nothing += 1;
                if nothing >= NOTHING && last.take().is_some() {
                    say_whether_shown(reader.game(), false);
                    if !tell(None) {
                        return None;
                    }
                }
            }
        }
        match fronts.recv_timeout(if last.is_some() { pace } else { slow }) {
            // The same window came back before anything else was looked at.
            Ok(Some(game)) if game == reader.game() && screen.size().is_some() => {}
            Ok(front) => break Some(front),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    };
    if last.is_some() && !tell(None) {
        return None;
    }
    Some(next)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::mpsc;

    use super::*;

    /// A window that shows nothing, and goes to the back after a few looks.
    struct Blank {
        looks: Rc<Cell<u32>>,
        points: Vec<[u8; 4]>,
    }

    impl Screen for Blank {
        fn size(&self) -> Option<(u32, u32)> {
            (self.looks.get() < 3).then_some((640, 480))
        }

        fn look(&mut self, area: Area) -> Result<&[[u8; 4]], String> {
            self.looks.set(self.looks.get() + 1);
            self.points.resize((area.width * area.height) as usize, [0; 4]);
            Ok(&self.points)
        }
    }

    #[test]
    fn a_window_is_looked_at_only_in_front() {
        let (tell, fronts) = mpsc::channel();
        tell.send(None).unwrap();
        tell.send(Some(Game::Minecraft)).unwrap();
        // This one tells its matches: its window is never opened.
        tell.send(Some(Game::League)).unwrap();
        drop(tell);
        let looks = Rc::new(Cell::new(0));
        let opened = Cell::new(0);
        let quick = (Duration::from_millis(1), Duration::from_millis(1));
        follow(
            &fronts,
            &|_| {
                opened.set(opened.get() + 1);
                Some(Box::new(Blank {
                    looks: looks.clone(),
                    points: Vec::new(),
                }))
            },
            &mut |_| panic!("nothing was shown"),
            quick,
        );
        assert_eq!((opened.get(), looks.get()), (1, 1));
        let (tell, fronts) = mpsc::channel();
        tell.send(Some(Game::Minecraft)).unwrap();
        looks.set(0);
        let screen = || {
            Some(Box::new(Blank {
                looks: looks.clone(),
                points: Vec::new(),
            }) as Box<dyn Screen>)
        };
        let tell = Cell::new(Some(tell));
        let last = Rc::new(Cell::new(0));
        // Behind another window after three looks: it is left alone, and the thread sleeps again.
        std::thread::scope(|_| {
            let front = fronts.recv().unwrap().unwrap();
            let reader = Reader::new(front).unwrap();
            let left = watch(reader, screen().unwrap(), &fronts, &mut |_| true, Instant::now(), quick);
            assert_eq!(left, Some(None));
            last.set(looks.get());
        });
        assert_eq!(last.get(), 3);
        drop(tell.take());
    }
}
