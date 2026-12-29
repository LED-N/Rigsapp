//! A deck lit for a moment: each key shows its number, and what is pressed is written down.
//! Nothing is kept by the deck: it goes back to its own picture when it is left.

use std::time::{Duration, Instant};

use rigsapp_core::screen::font::{ABOVE, glyph};
use rigsapp_hid::Transport;
use rigsapp_hid::decks::Found;
use rigsapp_hid::decks::picture::Picture;
use rigsapp_hid::decks::{Deck, Event, Family, Listener};

use crate::Error;

/// Between two looks at whether the user wants to stop.
const PATIENCE: Duration = Duration::from_millis(500);
/// More would be a dial that never stops: enough to understand it.
const MOST_EVENTS: usize = 200;

/// Whether this test lights it. A Loupedeck has no picture of its own to go back to.
pub fn can_try(found: &Found) -> bool {
    found.model.family != Family::Loupedeck
}

/// Shows the numbers, listens for `time` or until `stop`, and gives the deck back, whatever
/// happened. What was done on it, one line each.
pub fn try_deck(found: &Found, time: Duration, stop: &dyn Fn() -> bool) -> Result<Vec<String>, Error> {
    let (mut deck, mut listener) = found.open()?;
    let heard = numbers(&mut deck).and_then(|()| listen(&mut deck, &mut listener, time, stop));
    // Even when showing them failed half way.
    let left = deck.leave().or_else(|_| deck.leave());
    let heard = heard?;
    left?;
    Ok(heard)
}

fn numbers<T: Transport>(deck: &mut Deck<T>) -> Result<(), Error> {
    deck.wake()?;
    let model = deck.model();
    if let Some(shape) = model.key {
        for key in 0..model.keys {
            deck.set_key(key, &number(key + 1, (shape.width.into(), shape.height.into())))?;
        }
    }
    deck.show()?;
    Ok(())
}

/// White on black, upright: a picture turned or mirrored shows at once.
fn number(value: u8, (width, height): (usize, usize)) -> Picture {
    const LINES: usize = 7;
    let glyphs: Vec<_> = value.to_string().chars().map(glyph).collect();
    // One empty column after each digit, and a margin all around.
    let columns: usize = glyphs.iter().map(|glyph| glyph.width + 1).sum();
    let size = (width / (columns + 1)).min(height / (LINES + 2)).max(1);
    let mut picture = Picture::plain(width, height, [0; 3]);
    let top = height.saturating_sub(LINES * size) / 2;
    let mut left = width.saturating_sub((columns - 1) * size) / 2;
    for glyph in glyphs {
        for y in 0..LINES * size {
            for x in 0..glyph.width * size {
                let lit = glyph.rows[ABOVE + y / size] >> (glyph.width - 1 - x / size) & 1 == 1;
                let at = ((top + y) * width + left + x) * 3;
                if lit && let Some(pixel) = picture.rgb.get_mut(at..at + 3) {
                    pixel.fill(0xFF);
                }
            }
        }
        left += (glyph.width + 1) * size;
    }
    picture
}

fn listen<T: Transport>(
    deck: &mut Deck<T>,
    listener: &mut Listener<T>,
    time: Duration,
    stop: &dyn Fn() -> bool,
) -> Result<Vec<String>, Error> {
    let until = Instant::now() + time;
    let mut heard = Vec::new();
    let mut kept_alive = Instant::now();
    while !stop() && heard.len() < MOST_EVENTS {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        heard.extend(listener.listen(left.min(PATIENCE))?.into_iter().map(describe));
        if deck
            .keep_alive_every()
            .is_some_and(|every| kept_alive.elapsed() >= every)
        {
            deck.keep_alive()?;
            kept_alive = Instant::now();
        }
    }
    Ok(heard)
}

/// Keys and dials counted from 1, as the numbers shown.
fn describe(event: Event) -> String {
    match event {
        Event::Key { key, down } => format!("key {} {}", key + 1, if down { "down" } else { "up" }),
        Event::Dial { dial, down } => format!("dial {} {}", dial + 1, if down { "down" } else { "up" }),
        Event::Turn { dial, by } => format!("dial {} turned by {by} (clockwise is positive)", dial + 1),
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use rigsapp_hid::TransportError;
    use rigsapp_hid::decks::Model;

    use super::*;

    /// A deck that takes everything and says what it was told to.
    #[derive(Default)]
    struct Told(VecDeque<Vec<u8>>);

    impl Transport for Told {
        fn can_write(&self, _: u8) -> bool {
            true
        }

        fn write(&mut self, _: &[u8]) -> Result<(), TransportError> {
            Ok(())
        }

        fn send_feature(&mut self, _: &[u8]) -> Result<(), TransportError> {
            Ok(())
        }

        fn read(&mut self, _: Duration) -> Result<Option<Vec<u8>>, TransportError> {
            Ok(self.0.pop_front())
        }
    }

    #[test]
    fn every_deck_shows_its_numbers() {
        for model in rigsapp_hid::decks::MODELS {
            let mut deck = Deck::new(Told::default(), model, model.usb[0].1);
            numbers(&mut deck).unwrap_or_else(|error| panic!("{}: {error}", model.name));
        }
    }

    #[test]
    fn a_number_is_drawn_upright_in_the_middle() {
        let picture = number(1, (72, 72));
        let lit = |x: usize, y: usize| picture.pixel(x, y) == [0xFF; 3];
        // The foot of the 1 is wider than its top.
        let row = |y: usize| (0..72).filter(|&x| lit(x, y)).count();
        let lines: Vec<usize> = (0..72).filter(|&y| row(y) > 0).collect();
        assert!(row(lines[lines.len() - 1]) > row(lines[0]));
        assert!(lines[0] > 0 && lines[lines.len() - 1] < 71);
        // Two digits still fit in a small key.
        assert!(number(32, (48, 48)).rgb.contains(&0xFF));
    }

    #[test]
    fn what_is_pressed_is_written_down() {
        let model = Model::find("stream-deck-mk2")
            .or(Model::find("stream-deck-xl"))
            .unwrap();
        let mut pressed = vec![0u8; 4 + usize::from(model.keys)];
        (pressed[0], pressed[4 + 2]) = (1, 1);
        let mut deck = Deck::new(Told::default(), model, model.usb[0].1);
        let mut listener = Listener::new(Told(VecDeque::from([pressed])), model);
        let calls = std::cell::Cell::new(0);
        let stop = || {
            calls.set(calls.get() + 1);
            calls.get() > 1
        };
        let heard = listen(&mut deck, &mut listener, Duration::from_secs(5), &stop).unwrap();
        assert_eq!(heard, ["key 3 down"]);
    }
}
