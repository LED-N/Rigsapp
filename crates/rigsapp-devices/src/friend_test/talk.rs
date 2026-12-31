//! The questions of the test, in the friend's language, and the order of things: what is read first, then what
//! the user is asked, then what is tried when they say yes.

use std::time::Duration;

use rigsapp_core::conflicts;
use rigsapp_hid::logitech_hidpp20::options::OptionValue;

use super::trial::{self, Trial, What};
use super::{Found, deck, differences, read_all, read_cooler, title, value};
use crate::Error;
use crate::logitech::{self, AllWanted, Device};

/// Tests ask in French, whatever this PC speaks.
#[cfg(not(test))]
pub(super) use rigsapp_core::language::pick;
#[cfg(test)]
pub(super) fn pick<T>(_english: T, french: T) -> T {
    french
}

const DECK_TIME: Duration = Duration::from_secs(40);
/// A Corsair or HyperX device takes its own lights back a moment after it is let go.
const SETTLE: Duration = Duration::from_secs(2);

/// Who runs the test: the console, or a test's list of answers.
pub trait Talk {
    fn say(&mut self, line: &str);
    /// The next line typed; `None`: they want to stop.
    fn hear(&mut self) -> Option<String>;
    /// Whether they asked to stop, without waiting.
    fn wants_to_stop(&mut self) -> bool;
    /// Keeps what is known so far: the test can be stopped, or the window closed, at any time.
    fn save(&mut self, report: &str) -> Result<(), Error>;
}

/// The user asked to stop.
struct Stopped;

/// Runs the whole test. `false`: stopped before its end; what was found is saved all the same.
pub fn run(talk: &mut dyn Talk) -> Result<bool, Error> {
    match read(talk, &mut read_all)? {
        Some(found) => converse(found, talk),
        None => {
            talk.save("RigsApp, stopped by the user before anything was read\n")?;
            Ok(false)
        }
    }
}

/// Reads once everything is awake, and once more when a device still sleeps. `None`: stopped
/// before anything was read.
fn read(talk: &mut dyn Talk, reading: &mut dyn FnMut() -> Result<Found, Error>) -> Result<Option<Found>, Error> {
    talk.say("");
    talk.say(pick(
        "A wireless device that sleeps does not answer. Turn on your headset and your controller, move your\n\
         mouse and press a key on your keyboard, then press Enter.",
        "Un appareil sans fil qui dort ne répond pas. Allume ton casque et ta manette, bouge ta souris et\n\
         appuie sur une touche de ton clavier, puis appuie sur Entrée.",
    ));
    if talk.hear().is_none() {
        return Ok(None);
    }
    talk.say(pick(
        "Reading what is plugged in. This can take a minute: move the mouse now and then...",
        "Je lis ce qui est branché. Cela peut prendre une minute : bouge la souris de temps en temps...",
    ));
    let found = reading()?;
    if !found.asleep {
        return Ok(Some(found));
    }
    // Kept now: they may close the window here.
    talk.save(&found.text)?;
    talk.say("");
    talk.say(pick(
        "A Logitech receiver is plugged in, but its device does not answer: it is asleep or turned off.\n\
         Wake it up (move the mouse, click, turn on the headset), then type yes: I read everything again.\n\
         If it is plugged in by its cable, or if you do not have it, just press Enter.",
        "Un récepteur Logitech est branché, mais son appareil ne répond pas : il dort, ou il est éteint.\n\
         Réveille-le (bouge la souris, clique, allume le casque), puis écris oui : je relis tout.\n\
         S'il est branché par son câble, ou si tu ne l'as pas, appuie juste sur Entrée.",
    ));
    // A stop is heard again at the first question: what was read is kept.
    if talk.hear().is_some_and(|answer| is_yes(&answer)) {
        talk.say(pick("Reading again...", "Je relis..."));
        return reading().map(Some);
    }
    Ok(Some(found))
}

fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_lowercase().as_str(), "o" | "oui" | "y" | "yes" | "ok")
}

fn converse(found: Found, talk: &mut dyn Talk) -> Result<bool, Error> {
    let mut test = Test { found, talk };
    test.save()?;
    let done = test.all();
    title(&mut test.found.text, "End");
    let end = match done {
        Ok(Ok(())) => "finished",
        Ok(Err(Stopped)) => "stopped by the user",
        Err(_) => "failed",
    };
    test.write(end);
    test.save()?;
    Ok(done?.is_ok())
}

struct Test<'a> {
    found: Found,
    talk: &'a mut dyn Talk,
}

/// The device a trial is for.
#[derive(Clone)]
struct Tried {
    name: String,
    /// As it was read, when it can be read again after.
    read: Option<Device>,
    /// Its maker's program, when it runs: both would drive it.
    driven_by: Option<String>,
}

/// Outside, what went wrong with the file; inside, that the user stopped.
type Going<T = ()> = Result<Result<T, Stopped>, Error>;

/// Goes on, or hands over that the user stopped.
macro_rules! go {
    ($step:expr) => {
        match $step? {
            Ok(value) => value,
            Err(Stopped) => return Ok(Err(Stopped)),
        }
    };
}

impl Test<'_> {
    fn save(&mut self) -> Result<(), Error> {
        // What was typed may hold a name too.
        self.talk.save(&self.found.hidden.clean(&self.found.text))
    }

    fn write(&mut self, line: &str) {
        self.found.text.push_str(line);
        self.found.text.push('\n');
    }

    fn say(&mut self, line: &str) {
        self.talk.say(line);
    }

    /// Asks, and writes the answer down.
    fn ask(&mut self, question: &str) -> Going<String> {
        self.talk.say(question);
        let Some(answer) = self.talk.hear() else {
            return Ok(Err(Stopped));
        };
        let answer = answer.trim().to_owned();
        self.write(&format!("Q: {question}\nA: {answer}"));
        self.save()?;
        Ok(Ok(answer))
    }

    /// Anything but a yes is a no.
    fn agrees(&mut self, question: &str) -> Going<bool> {
        let answer = go!(self.ask(&format!(
            "{question} {}",
            pick(
                "Type yes, or just press Enter for no.",
                "Tape oui, ou juste Entrée pour non."
            )
        )));
        Ok(Ok(is_yes(&answer)))
    }

    fn all(&mut self) -> Going {
        go!(self.confirm_what_was_read());
        go!(self.try_lights_and_speed());
        go!(self.ask_for_coolers());
        go!(self.try_decks());
        Ok(Ok(()))
    }

    fn confirm_what_was_read(&mut self) -> Going {
        title(&mut self.found.text, "What the user says");
        let names = self.names();
        self.say("");
        if names.is_empty() {
            self.say(pick(
                "I didn't recognize any device. That's fine: the file will say why.",
                "Je n'ai reconnu aucun appareil. Ce n'est pas grave : le fichier dira pourquoi.",
            ));
        } else {
            self.say(pick("I recognized:", "J'ai reconnu :"));
            for name in &names {
                self.say(&format!("  - {name}"));
            }
        }
        go!(self.ask(
            pick("Which devices are missing from this list? Write their brand and exact model, as on the label underneath. If none is missing, press Enter.", "Quels appareils manquent dans cette liste ? Écris leur marque et leur modèle exact, \
             comme sur l'étiquette dessous. S'il n'en manque pas, appuie sur Entrée.")
        ));
        for device in self.found.devices.clone() {
            let lines = main_values(&device);
            if lines.is_empty() {
                continue;
            }
            self.say("");
            self.say(&pick(
                format!("{} says:", device.name),
                format!("{} dit :", device.name),
            ));
            for line in &lines {
                self.say(&format!("  {line}"));
            }
            self.write(&format!("-- {}: {}", device.name, lines.join("; ")));
            go!(self.ask(pick(
                "Is this right? Write yes, no (and what is wrong), or I don't know.",
                "Est-ce que c'est juste ? Écris oui, non (et ce qui est faux), ou je ne sais pas."
            )));
        }
        for (name, buttons) in self.found.mice.clone() {
            self.say("");
            self.say(&pick(
                format!("Here is what the buttons of your {name} do, according to the mouse:"),
                format!("Voici ce que font les boutons de ta {name}, d'après elle :"),
            ));
            for button in &buttons {
                self.say(&format!("  {button}"));
            }
            self.write(&format!("-- {name}, buttons"));
            go!(self.ask(
                pick("Is each name on the right button? Press each one to check, then write yes, no (and which one is wrong), or I don't know.", "Est-ce que chaque nom est sur le bon bouton ? Appuie sur chacun pour vérifier, \
                 puis écris oui, non (et lequel est faux), ou je ne sais pas.")
            ));
        }
        Ok(Ok(()))
    }

    fn names(&self) -> Vec<String> {
        let devices = self.found.devices.iter().map(|device| device.name.clone());
        let mut names: Vec<String> = devices
            .chain(self.found.others.iter().cloned())
            .chain(self.found.decks.iter().map(|deck| deck.model.name.to_owned()))
            .chain(self.found.coolers.iter().map(|cooler| cooler.model.name.to_owned()))
            .collect();
        names.sort();
        names.dedup();
        names
    }

    fn try_lights_and_speed(&mut self) -> Going {
        let mut trials: Vec<(Tried, Trial)> = Vec::new();
        for device in &self.found.devices {
            let tried = Tried {
                name: device.name.clone(),
                read: Some(device.clone()),
                driven_by: logitech::running_maker_app(device.maker).map(str::to_owned),
            };
            for trial in trial::on_device(device) {
                trials.push((tried.clone(), trial));
            }
        }
        for spec in &self.found.keyboards {
            let running = conflicts::running_vendor_apps(spec.vendor_id).unwrap_or_default();
            let tried = Tried {
                name: spec.name.clone(),
                read: None,
                driven_by: running.first().map(|running| running.app.name.to_owned()),
            };
            trials.extend(trial::on_keyboard(spec).map(|trial| (tried, trial)));
        }
        if trials.is_empty() {
            return Ok(Ok(()));
        }
        title(&mut self.found.text, "Tried for a moment");
        self.say("");
        self.say(pick(
            "Now, some optional trials. Each one changes something for a short moment, then puts it",
            "Maintenant, des essais facultatifs. Ils changent une chose un court instant, puis la",
        ));
        self.say(pick(
            "back as it was. Nothing is saved in the device. Don't close this window",
            "remettent comme avant. Rien n'est enregistré dans l'appareil. Ne ferme pas la fenêtre",
        ));
        self.say(pick("during a trial.", "pendant un essai."));
        for (tried, trial) in trials {
            go!(self.try_one(&tried, trial));
        }
        Ok(Ok(()))
    }

    fn try_one(&mut self, tried: &Tried, mut trial: Trial) -> Going {
        let name = &tried.name;
        self.say("");
        if let Some(app) = &tried.driven_by {
            self.say(&pick(
                format!("{name}: {app} is open, so I won't try anything."),
                format!("{name} : {app} est ouvert, je n'essaie rien."),
            ));
            self.write(&format!("-- {name}: not tried, {app} runs"));
            return Ok(Ok(()));
        }
        let what = trial.what.clone();
        self.write(&format!("-- {name}: {what:?}"));
        let question = match &what {
            What::Green { red } if red.is_empty() => pick(
                format!("{name}: can I turn its lights green?"),
                format!("{name} : je mets ses lumières en vert ?"),
            ),
            What::Green { .. } => pick(
                format!("{name}: can I turn its keys green, and a few of them red?"),
                format!("{name} : je mets ses touches en vert, et quelques-unes en rouge ?"),
            ),
            What::Dpi { from, to } => pick(
                format!("{name}: can I change the pointer speed for a moment ({from} DPI, then {to})?"),
                format!("{name} : je change la vitesse du pointeur un instant ({from} DPI, puis {to}) ?"),
            ),
        };
        if !go!(self.agrees(&question)) {
            return Ok(Ok(()));
        }
        match trial.show() {
            Ok(()) => self.write("shown"),
            // Some light up all the same: the user says.
            Err(error) => self.write(&format!("showing it: {error}")),
        }
        let look = match &what {
            What::Green { red } if red.is_empty() => pick(
                "Look at the device. Is everything green, without flickering? Write yes, or what you see.",
                "Regarde l'appareil. Tout est vert, sans clignoter ? Écris oui, ou ce que tu vois.",
            ),
            What::Green { .. } => pick(
                "Look at the keyboard. Write which keys are red, and whether a key is off, has another color, or flickers.",
                "Regarde le clavier. Écris quelles touches sont rouges, et si une touche est éteinte, \
                 d'une autre couleur, ou clignote.",
            ),
            What::Dpi { .. } => pick(
                "Move the mouse. Does the pointer go faster, slower, or the same?",
                "Bouge la souris. Le pointeur va-t-il plus vite, moins vite, ou pareil ?",
            ),
        };
        let seen = self.ask(look);
        // First of all, whatever was answered, even a stop.
        let back = trial.put_back();
        match &back {
            Ok(()) => self.write("put back"),
            Err(error) => self.write(&format!("PUTTING BACK FAILED: {error}")),
        }
        if back.is_err() {
            self.say(pick(
                "I couldn't put it back as it was: unplug it, then plug it back in.",
                "Je n'ai pas réussi à le remettre comme avant : débranche-le, puis rebranche-le.",
            ));
        }
        self.save()?;
        go!(seen);
        if let Some(device) = &tried.read {
            self.compare(device);
        }
        let after = go!(self.ask(pick(
            "Is it back to how it was? Write yes, or what you see.",
            "C'est redevenu comme avant ? Écris oui, ou ce que tu vois."
        )))
        .to_lowercase();
        if after.starts_with("no") {
            self.say(pick(
                "Unplug it, then plug it back in: it goes back to its own settings.",
                "Débranche-le, puis rebranche-le : il reprend alors ses propres réglages.",
            ));
        }
        Ok(Ok(()))
    }

    /// Reads the device again: nothing must have moved.
    fn compare(&mut self, before: &Device) {
        std::thread::sleep(SETTLE);
        let line = match logitech::read_at(&before.place, &AllWanted::new()) {
            Ok(Some(now)) => {
                let moved = differences(before, &now);
                if moved.is_empty() {
                    "read again: same settings".to_owned()
                } else {
                    format!("READ AGAIN, DIFFERENT: {}", moved.join("; "))
                }
            }
            Ok(None) => "read again: no answer".to_owned(),
            Err(error) => format!("read again: {error}"),
        };
        self.write(&line);
    }

    fn ask_for_coolers(&mut self) -> Going {
        for cooler in std::mem::take(&mut self.found.coolers) {
            self.say("");
            let name = cooler.model.name;
            let question = pick(
                format!(
                    "{name}: to read its speeds and temperature, RigsApp has to talk to it like its own software does, for a short moment. It sets no speed. OK?"
                ),
                format!(
                    "{name} : pour lire les vitesses et la température, RigsApp doit lui parler comme son logiciel, un \
                 court instant. Il ne règle aucune vitesse. D'accord ?"
                ),
            );
            if go!(self.agrees(&question)) {
                let measures = read_cooler(&cooler);
                self.write(&measures);
                self.say(&measures);
                go!(self.ask(pick(
                    "Do these speeds and this temperature look right?",
                    "Est-ce que ces vitesses et cette température te semblent justes ?"
                )));
            }
        }
        Ok(Ok(()))
    }

    fn try_decks(&mut self) -> Going {
        for found in std::mem::take(&mut self.found.decks) {
            if !deck::can_try(&found) {
                continue;
            }
            self.say("");
            let name = found.model.name;
            let seconds = DECK_TIME.as_secs();
            let question = pick(
                format!(
                    "{name}: can I show a number on each key for {seconds} seconds, then leave it as if no software were running? Close its maker's software first."
                ),
                format!(
                    "{name} : je montre un numéro sur chaque touche pendant {seconds} secondes, puis je le laisse comme \
                 débranché de tout logiciel ? Ferme d'abord le logiciel de sa marque."
                ),
            );
            if !go!(self.agrees(&question)) {
                continue;
            }
            self.say(pick(
                "Press each key in order, then turn each dial to the right.",
                "Appuie sur chaque touche dans l'ordre, puis tourne chaque molette vers la droite.",
            ));
            let talk = std::cell::RefCell::new(&mut *self.talk);
            let heard = deck::try_deck(&found, DECK_TIME, &|| talk.borrow_mut().wants_to_stop());
            match heard {
                Ok(lines) => self.write(&format!("{name} heard: {}", lines.join(", "))),
                Err(error) => self.write(&format!("{name}: {error}")),
            }
            go!(self.ask(pick(
                "Were the numbers the right way up, and in order from left to right?",
                "Les numéros étaient-ils à l'endroit, et dans l'ordre de gauche à droite ?"
            )));
        }
        Ok(Ok(()))
    }
}

/// The settings anybody can check, in their language.
fn main_values(device: &Device) -> Vec<String> {
    const KNOWN: &[(&str, (&str, &str), &str)] = &[
        ("profile", ("profile", "profil"), ""),
        ("dpi", ("sensitivity", "sensibilité"), " DPI"),
        ("report-rate", ("polling rate", "fréquence"), " Hz"),
        ("brightness", ("brightness", "luminosité"), ""),
        ("sidetone", ("hearing your own voice", "retour de ta voix"), ""),
        (
            "sidetone-volume",
            ("volume of your own voice", "volume du retour de ta voix"),
            "",
        ),
        ("microphone-muted", ("microphone muted", "micro coupé"), ""),
        (
            "auto-off",
            ("turns off by itself after", "extinction automatique"),
            " minutes",
        ),
    ];
    KNOWN
        .iter()
        .filter_map(|&(id, name, unit)| {
            // One the device does not tell is what a new one does: nothing to check.
            if device.guessed.iter().any(|guessed| guessed == id) {
                return None;
            }
            let option = device.options.iter().find(|option| option.id == id)?;
            let shown = match (&option.kind, option.value) {
                (super::OptionKind::Switch, OptionValue::Number(0)) => pick("no", "non").to_owned(),
                (super::OptionKind::Switch, _) => pick("yes", "oui").to_owned(),
                (_, told) => value(told),
            };
            Some(pick(
                format!("{}: {shown}{unit}", name.0),
                format!("{} : {shown}{unit}", name.1),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use rigsapp_hid::logitech_hidpp20::options::DeviceOption;
    use rigsapp_hid::logitech_hidpp20::{GameKeys, LightKind, Lights};

    use super::*;
    use crate::friend_test::Hidden;
    use crate::logitech::{Events, Maker, Place};

    #[derive(Default)]
    struct Script {
        answers: Vec<&'static str>,
        said: String,
        saved: String,
    }

    impl Talk for Script {
        fn say(&mut self, line: &str) {
            self.said.push_str(line);
            self.said.push('\n');
        }

        fn hear(&mut self) -> Option<String> {
            (!self.answers.is_empty()).then(|| self.answers.remove(0).to_owned())
        }

        fn wants_to_stop(&mut self) -> bool {
            false
        }

        fn save(&mut self, report: &str) -> Result<(), Error> {
            report.clone_into(&mut self.saved);
            Ok(())
        }
    }

    fn found(devices: Vec<Device>) -> Found {
        let mut hidden = Hidden::default();
        hidden.add("Camille");
        Found {
            text: "RigsApp\n".to_owned(),
            devices,
            others: Vec::new(),
            asleep: false,
            mice: Vec::new(),
            keyboards: Vec::new(),
            decks: Vec::new(),
            coolers: Vec::new(),
            hidden,
        }
    }

    fn device(maker: Maker) -> Device {
        Device {
            key: "key".to_owned(),
            maker,
            name: "A device".to_owned(),
            kind: None,
            base: None,
            place: Place {
                endpoint: "nowhere".to_owned(),
                device_index: 1,
            },
            options: Vec::new(),
            controls: Vec::new(),
            thumb_wheel_notch: None,
            game_keys: GameKeys::default(),
            live: None,
            lights: None,
            light: None,
            events: Events::default(),
            remappable: Vec::new(),
            jobs: Vec::new(),
            takes_keys: false,
            can: Vec::new(),
            depths: Vec::new(),
            travel: 0,
            guessed: Vec::new(),
            read_only: false,
            refused: Vec::new(),
        }
    }

    #[test]
    fn answers_are_saved_as_they_come_without_names() {
        let mut talk = Script {
            answers: vec!["une souris de Camille"],
            ..Script::default()
        };
        assert!(converse(found(vec![]), &mut talk).unwrap());
        assert!(talk.saved.contains("A: une souris de [hidden]"), "{}", talk.saved);
        assert!(talk.saved.ends_with("finished\n"));
    }

    #[test]
    fn a_sleeping_device_is_read_again_once_when_the_user_woke_it() {
        for (answers, times, stopped) in [
            (vec![], 0, true),
            (vec!["", "oui"], 2, false),
            (vec!["", ""], 1, false),
            (vec![""], 1, false),
        ] {
            let mut talk = Script {
                answers: answers.clone(),
                ..Script::default()
            };
            let mut readings = 0;
            let read = read(&mut talk, &mut || {
                readings += 1;
                let mut found = found(vec![]);
                found.asleep = true;
                Ok(found)
            });
            assert_eq!((readings, read.unwrap().is_none()), (times, stopped), "{answers:?}");
        }
    }

    #[test]
    fn a_headset_and_a_webcam_are_named_once() {
        let mut found = found(vec![device(Maker::Logitech)]);
        found.others = ["Brio 300", "HyperX Cloud Alpha Wireless", "HyperX Cloud Alpha Wireless"]
            .map(str::to_owned)
            .to_vec();
        let mut talk = Script {
            answers: vec![""],
            ..Script::default()
        };
        converse(found, &mut talk).unwrap();
        assert_eq!(talk.said.matches("  - ").count(), 3, "{}", talk.said);
        assert!(talk.said.contains("  - Brio 300"));
    }

    /// A trial that writes down what it does.
    fn watched(log: &Rc<RefCell<Vec<&'static str>>>, fails: bool) -> Trial {
        let (shown, back) = (Rc::clone(log), Rc::clone(log));
        Trial::new(
            What::Green { red: Vec::new() },
            Box::new(move || {
                shown.borrow_mut().push("shown");
                if fails { Err("refused".into()) } else { Ok(()) }
            }),
            Box::new(move || {
                back.borrow_mut().push("back");
                Ok(())
            }),
        )
    }

    #[test]
    fn a_trial_needs_a_yes_and_is_always_put_back() {
        for (answers, fails, expected) in [
            (vec![""], false, vec![]),
            (vec!["non"], false, vec![]),
            (vec!["oui", "tout est vert", "oui"], false, vec!["shown", "back"]),
            // Shown half way, or stopped while it was shown.
            (vec!["oui", "rien", "oui"], true, vec!["shown", "back"]),
            (vec!["oui"], false, vec!["shown", "back"]),
        ] {
            let log = Rc::default();
            let mut talk = Script {
                answers: answers.clone(),
                ..Script::default()
            };
            let mut test = Test {
                found: found(vec![]),
                talk: &mut talk,
            };
            let tried = Tried {
                name: "A device".to_owned(),
                read: None,
                driven_by: None,
            };
            test.try_one(&tried, watched(&log, fails)).unwrap().ok();
            assert_eq!(*log.borrow(), expected, "{answers:?}");
        }
    }

    #[test]
    fn nothing_is_tried_while_the_makers_program_runs() {
        let log = Rc::default();
        let mut talk = Script {
            answers: vec!["oui", "oui", "oui"],
            ..Script::default()
        };
        let mut test = Test {
            found: found(vec![]),
            talk: &mut talk,
        };
        let tried = Tried {
            name: "A device".to_owned(),
            read: None,
            driven_by: Some("iCUE".to_owned()),
        };
        test.try_one(&tried, watched(&log, false)).unwrap().ok();
        assert!(log.borrow().is_empty());
    }

    #[test]
    fn a_trial_let_go_is_put_back() {
        let log = Rc::default();
        let mut trial = watched(&log, false);
        trial.show().unwrap();
        drop(trial);
        drop(watched(&log, false));
        assert_eq!(*log.borrow(), ["shown", "back"]);
    }

    #[test]
    fn nothing_is_tried_on_a_device_that_keeps_what_it_is_given() {
        let lit = |maker| {
            let mut device = device(maker);
            device.lights = Some(Lights::of_kinds(&[LightKind::Colours], (1..=100).collect()));
            trial::on_device(&device).len()
        };
        for maker in [Maker::Logitech, Maker::Razer, Maker::Corsair, Maker::HyperX] {
            assert_eq!(lit(maker), 1, "{maker:?}");
        }
        for maker in [Maker::Small("Keychron"), Maker::SteelSeries, Maker::PlayStation] {
            assert_eq!(lit(maker), 0, "{maker:?}");
        }
    }

    #[test]
    fn the_speed_is_only_tried_when_it_can_be_put_back_exactly() {
        let mouse = |maker, exact| {
            let mut device = device(maker);
            device.options = vec![
                DeviceOption::range("dpi", (100, 1500, 50), 800),
                DeviceOption::range("dpi-vertical", (100, 1500, 50), 800).with_detail(exact),
            ];
            let trials = trial::on_device(&device);
            trials.first().map(|trial| trial.what.clone())
        };
        assert_eq!(mouse(Maker::Razer, 800), Some(What::Dpi { from: 800, to: 400 }));
        assert_eq!(mouse(Maker::Razer, 810), None);
        assert_eq!(mouse(Maker::Logitech, 800), None);
        assert_eq!(mouse(Maker::Small("Pulsar"), 800), None);
    }

    #[test]
    fn what_the_device_does_not_tell_is_not_asked() {
        let mut device = device(Maker::HyperX);
        device.options = vec![
            DeviceOption::range("dpi", (100, 1500, 50), 800),
            DeviceOption::range("report-rate", (125, 1000, 125), 1000),
            DeviceOption::switch("sidetone", true),
        ];
        device.guessed = vec!["report-rate".to_owned()];
        assert_eq!(
            main_values(&device),
            ["sensibilité : 800 DPI", "retour de ta voix : oui"]
        );
    }
}
