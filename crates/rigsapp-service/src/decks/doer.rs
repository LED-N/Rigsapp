//! Does what the keys of a deck ask of the PC, each press on a thread of its own that ends with
//! it: a pause in the middle of a press keeps nothing else waiting.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use rigsapp_core::actions::Action;
use rigsapp_core::decks::Step;
use rigsapp_core::macros::Step as Stroke;

use crate::actions::{Grip, Hands};
use crate::app::Wake;
use crate::log;
use crate::strokes;

use super::Job;
use super::runner::Order;

/// Presses under way at once: a dial turned fast sends many.
const MOST: usize = 24;

pub struct Doer {
    hands: Arc<dyn Hands>,
    /// For what is about the deck itself.
    jobs: Sender<Job>,
    /// What only the window's thread does: the microphone, the voice, the profiles, the macros. With
    /// whether the key that asks is still held.
    asked: Sender<(Action, Grip)>,
    wake: Wake,
    running: Arc<()>,
    /// The sounds that play, and what stops each.
    sounds: Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>>,
}

impl Doer {
    pub fn new(hands: Arc<dyn Hands>, jobs: Sender<Job>, asked: Sender<(Action, Grip)>, wake: Wake) -> Self {
        Self {
            hands,
            jobs,
            asked,
            wake,
            running: Arc::new(()),
            sounds: Arc::default(),
        }
    }

    pub fn follow(&self, deck: &str, order: Order) {
        match order {
            Order::Do(steps) => self.start(deck, steps, Grip::default()),
            Order::DoHeld(steps, grip) => self.start(deck, steps, grip),
            // At once, in the order the key moves.
            Order::Hold { usage, modifiers, down } => self.note(shortcut(&*self.hands, usage, modifiers, down)),
            Order::Ring => self.hands.ring(),
        }
    }

    fn note(&self, done: Result<(), String>) {
        if let Err(error) = done {
            log::line(format_args!("Decks: a key did nothing: {error}"));
        }
    }

    fn start(&self, deck: &str, steps: Vec<Step>, grip: Grip) {
        // What a deck does to itself needs no thread.
        if let [step] = &steps[..]
            && is_own(step)
        {
            let _ = self.jobs.send(Job::Own {
                deck: deck.to_owned(),
                step: step.clone(),
            });
            return;
        }
        if Arc::strong_count(&self.running) > MOST {
            return;
        }
        let hands = Arc::clone(&self.hands);
        let (jobs, asked, wake) = (self.jobs.clone(), self.asked.clone(), self.wake.clone());
        let (sounds, deck) = (Arc::clone(&self.sounds), deck.to_owned());
        let running = Arc::clone(&self.running);
        let started = thread::Builder::new().name("deck key".to_owned()).spawn(move || {
            for step in steps {
                if is_own(&step) {
                    let _ = jobs.send(Job::Own {
                        deck: deck.clone(),
                        step,
                    });
                    continue;
                }
                if let Err(error) = one(
                    step,
                    &*hands,
                    &|action| {
                        if asked.send((action, grip.clone())).is_ok() {
                            wake();
                        }
                    },
                    &sounds,
                ) {
                    log::line(format_args!("Decks: a key stopped: {error}"));
                    break;
                }
            }
            drop(running);
        });
        if let Err(error) = started {
            log::line(format_args!("Decks: no thread for a key ({error})."));
        }
    }

    /// The sounds stop.
    pub fn stop(&self) {
        let sounds = self.sounds.lock().unwrap_or_else(PoisonError::into_inner);
        sounds.values().for_each(|stop| stop.store(true, Ordering::Relaxed));
    }
}

fn is_own(step: &Step) -> bool {
    matches!(
        step,
        Step::OpenPage { .. }
            | Step::NextPage
            | Step::PreviousPage
            | Step::Back
            | Step::Profile { .. }
            | Step::Brightness { .. }
            | Step::Sleep
    )
}

fn one(
    step: Step,
    hands: &dyn Hands,
    ask: &dyn Fn(Action),
    sounds: &Mutex<BTreeMap<String, Arc<AtomicBool>>>,
) -> Result<(), String> {
    match step {
        Step::Pc {
            action: Action::Open { target, arguments },
        } => hands
            .open(&target, &arguments)
            .map_err(|error| format!("{target} did not open: {error}")),
        Step::Pc {
            action: Action::Text { text },
        } => hands.send(&strokes::text(&text)),
        Step::Pc { action } => {
            ask(action);
            Ok(())
        }
        Step::Shortcut { usage, modifiers } => {
            shortcut(hands, usage, modifiers, true)?;
            // Games look at the keyboard now and then: a key must be down for a moment.
            thread::sleep(Duration::from_millis(30));
            shortcut(hands, usage, modifiers, false)
        }
        Step::Media { usage } => {
            let strokes = [true, false].map(|down| strokes::of(Stroke::Media { usage, down }));
            hands.send(&strokes.into_iter().flatten().collect::<Vec<_>>())
        }
        Step::Sound { path } => {
            let stop = Arc::new(AtomicBool::new(false));
            {
                let mut sounds = sounds.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(playing) = sounds.remove(&path) {
                    playing.store(true, Ordering::Relaxed);
                    return Ok(());
                }
                sounds.insert(path.clone(), Arc::clone(&stop));
            }
            let played = hands.play_sound(&path, &stop);
            let mut sounds = sounds.lock().unwrap_or_else(PoisonError::into_inner);
            // Pressed again, then again: the one that plays now is not ours.
            if sounds.get(&path).is_some_and(|playing| Arc::ptr_eq(playing, &stop)) {
                sounds.remove(&path);
            }
            played
        }
        Step::AppVolume { program, by } => hands.app_volume(&program, by),
        Step::VolumeTo { program, percent } => hands.volume_to(program.as_deref(), percent),
        Step::OpenProgram { program } => hands
            .open(&hands.file_of(&program), "")
            .map_err(|error| format!("{program} did not open: {error}")),
        Step::Wait { ms } => {
            thread::sleep(Duration::from_millis(ms.into()));
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The modifiers around the key, let go in the other order.
fn shortcut(hands: &dyn Hands, usage: u8, modifiers: u8, down: bool) -> Result<(), String> {
    let modifiers = (0..8).filter(|bit| modifiers >> bit & 1 == 1).map(|bit| 0xE0 + bit);
    let mut keys: Vec<u8> = modifiers.chain([usage]).collect();
    if !down {
        keys.reverse();
    }
    let strokes: Vec<_> = keys
        .into_iter()
        .filter_map(|usage| strokes::of(Stroke::Key { usage, down }))
        .collect();
    hands.send(&strokes)
}
