use rigsapp_core::macros::{Play, Step};
use rigsapp_hid::fake::SimulatedX3Pro;

use super::*;
use crate::test_support::{TempDir, lock_name, safeguards};

const UNIT: &str = "3151:402A-0000000000000001";

fn spec() -> DeviceSpec {
    DeviceDb::builtin().unwrap().find_id("x3pro").unwrap().clone()
}

struct Bench {
    simulated: SimulatedX3Pro,
    mouse: BlockMouse<SimulatedX3Pro>,
    spec: DeviceSpec,
    dir: TempDir,
    safeguards: Safeguards,
}

impl Bench {
    fn new(simulated: SimulatedX3Pro, tag: &str) -> Self {
        let link = if simulated.state().behind_receiver {
            Link::Receiver
        } else {
            Link::Cable
        };
        let dir = TempDir::new(tag);
        Self {
            mouse: BlockMouse::new_without_pauses(simulated.clone(), link),
            simulated,
            spec: spec(),
            safeguards: safeguards(&dir.0, tag),
            dir,
        }
    }

    fn parts(&mut self) -> (Target<'_, SimulatedX3Pro>, &mut Safeguards) {
        let target = Target {
            mouse: &mut self.mouse,
            spec: &self.spec,
            unit: UNIT,
        };
        (target, &mut self.safeguards)
    }

    fn write(&mut self, edits: &[Edit]) -> Result<Option<BackupFile>, Error> {
        let (mut target, safeguards) = self.parts();
        write(&mut target, safeguards, 0, edits)
    }

    fn state(&mut self) -> BlockState {
        BlockState::read(&mut self.mouse, UNIT).unwrap()
    }
}

fn copy(play: Play) -> Macro {
    let key = |usage, down| Step::Key { usage, down };
    Macro {
        name: "Copy".to_owned(),
        play,
        steps: vec![
            key(0xE0, true),
            key(0x06, true),
            Step::Wait { ms: 20 },
            key(0x06, false),
            Step::Wait { ms: 500 },
            key(0xE0, false),
        ],
        release: Vec::new(),
    }
}

#[test]
fn a_change_is_backed_up_written_and_undone() {
    for simulated in [SimulatedX3Pro::older(), SimulatedX3Pro::newer().behind_receiver()] {
        let mut bench = Bench::new(simulated, "rongyuan-write");
        let before = bench.state();
        let edits = [
            Edit::Dpi { slot: 1, dpi: 1650 },
            Edit::StageColour {
                slot: 1,
                colour: Rgb::new(9, 8, 7),
            },
            Edit::Rate(2000),
            Edit::Delay {
                delay: Delay::Radio,
                seconds: 0,
            },
        ];
        let backup = bench.write(&edits).unwrap().expect("written");
        assert!(backup.path.to_string_lossy().ends_with("_original.toml"));
        assert_eq!(bench.write(&edits).unwrap(), None, "made twice, nothing changes");
        assert_eq!(bench.dir.files().len(), 1);
        let after = bench.state();
        assert_eq!(after.config.stages()[1], Stage::new(1650, Rgb::new(9, 8, 7)));

        bench.write(&[Edit::Restore(Box::new(before.config.clone()))]).unwrap();
        assert_eq!(bench.state(), before);

        bench.write(&edits).unwrap();
        let text = fs::read_to_string(&backup.path).unwrap();
        let (_, saved) = Backup::from_text(&text).unwrap();
        let (mut target, safeguards) = bench.parts();
        restore(&mut target, safeguards, &saved).unwrap();
        assert_eq!(bench.state(), before);
        assert!(bench.simulated.state().unknown.is_empty());
    }
}

#[test]
fn what_the_mouse_would_not_take_is_refused() {
    let mut bench = Bench::new(SimulatedX3Pro::older(), "rongyuan-refused");
    for edit in [
        Edit::Dpi { slot: 0, dpi: 26_050 },
        Edit::Dpi { slot: 0, dpi: 825 },
        Edit::Dpi { slot: 6, dpi: 800 },
        Edit::Rate(3000),
        Edit::Debounce(11),
        Edit::LiftOff(15),
        Edit::MotionSync(true),
        Edit::Button {
            slot: 0,
            action: Action::DISABLED,
        },
    ] {
        assert!(bench.write(std::slice::from_ref(&edit)).is_err(), "{edit}");
    }
    bench.safeguards = Safeguards::new(
        bench.dir.0.clone(),
        |_| Ok(Some("Attack Shark Driver")),
        lock_name("x3-vendor"),
    );
    assert!(
        bench
            .write(&[Edit::Rate(500)])
            .unwrap_err()
            .to_string()
            .contains("is running")
    );
    assert!(bench.simulated.state().stored.is_empty());
    assert!(bench.dir.files().is_empty());
}

#[test]
fn a_stage_goes_and_the_one_in_use_keeps_its_dpi() {
    let mut bench = Bench::new(SimulatedX3Pro::older(), "rongyuan-stages");
    let config = bench.state().config;
    let removed = Edit::removing_stage(&config, 0).unwrap();
    bench.write(&[removed]).unwrap();
    let config = bench.state().config;
    assert_eq!((config.stages().len(), config.active_stage()), (5, 1));
    assert_eq!(config.stages()[1].dpi, 2400);
    bench.write(&[Edit::Dpi { slot: 5, dpi: 400 }]).unwrap();
    assert_eq!(bench.state().config.stages()[5].dpi, 400);
}

#[test]
fn a_macro_is_given_to_a_button_and_named_again() {
    for play in [Play::Once, Play::WhileHeld, Play::UntilPressedAgain] {
        let mut bench = Bench::new(SimulatedX3Pro::newer(), "rongyuan-macro");
        // Another profile plays the macro in place 0.
        bench.simulated.state().keys[3][12..16].copy_from_slice(&[9, 0, 0, 0]);
        bench
            .simulated
            .state()
            .macros
            .insert(0, vec![1, 0, 4, 0x81, 4, 1, 0, 0, 0, 0]);
        let one = copy(play);
        let (mut target, safeguards) = bench.parts();
        assign_macro(&mut target, safeguards, 4, &one, &[1]).unwrap();
        let state = bench.state();
        let action = state.config.actions()[4];
        assert_eq!(action.macro_index(), Some(2), "0 is played, 1 is kept");
        assert!(state.macro_of(action).unwrap().plays_like(&one));
    }
    let mut wheel = copy(Play::Once);
    wheel.steps.push(Step::Wheel { by: 1 });
    assert!(macros::encode(&wheel).is_err());
}

#[test]
fn another_profile_is_put_in_use() {
    let mut bench = Bench::new(SimulatedX3Pro::older().behind_receiver(), "rongyuan-profile");
    let (mut target, safeguards) = bench.parts();
    assert!(use_profile(&mut target, safeguards, 2).unwrap());
    assert!(!use_profile(&mut target, safeguards, 2).unwrap());
    assert!(use_profile(&mut target, safeguards, 5).is_err());
    let error = bench.write(&[Edit::Rate(500)]).unwrap_err().to_string();
    assert!(error.contains("no longer on its profile 1"), "{error}");
}

#[test]
fn a_mouse_is_listed_once_and_asleep_only_if_seen() {
    let db = DeviceDb::builtin().unwrap();
    let endpoint = |link, instance: &str| BlockEndpoint {
        product_id: 0x402D,
        link,
        path: String::new(),
        instance: format!("{instance}-{}", std::process::id()),
    };
    let receiver = endpoint(Link::Receiver, "receiver");
    let asleep = || Err(protocol::Error::Asleep);
    assert_eq!(place(&db, receiver.clone(), asleep()), None);
    let awake = place(&db, receiver.clone(), Ok(Model::of(1660).unwrap())).unwrap();
    assert!(awake.awake);
    let sleeping = place(&db, receiver.clone(), asleep()).unwrap();
    assert!(!sleeping.awake);
    let cable = place(&db, endpoint(Link::Cable, "cable"), Ok(Model::of(1660).unwrap())).unwrap();
    let wired = [cable.clone()];
    assert_eq!(one_each(vec![sleeping, cable.clone()]), wired);
    assert_eq!(one_each(vec![awake.clone(), cable]), wired);
    let other = Place {
        endpoint: endpoint(Link::Receiver, "other"),
        ..awake.clone()
    };
    assert_eq!(one_each(vec![awake, other]).len(), 2);
    // Another mouse was paired to the receiver.
    assert_eq!(
        place(&db, receiver.clone(), Err(protocol::Error::UnknownModel(3486))),
        None
    );
    assert_eq!(place(&db, receiver, asleep()), None);
    assert_eq!(parse_seen("a 1660\nbad\nb x\n"), Seen::from([("a".to_owned(), 1660)]));
}

#[test]
fn what_is_at_an_endpoint_is_said_once_until_it_changes() {
    let say = |what: &str| note("noted".to_owned(), 0x402D, what.to_owned());
    assert!(say("no mouse known here (asleep)"));
    assert!(!say("no mouse known here (asleep)"));
    assert!(say("Attack Shark X3 Pro, model 3015, by its receiver"));
    assert!(!say("Attack Shark X3 Pro, model 3015, by its receiver"));
    assert!(say("no mouse known here (asleep)"));
}

#[test]
fn a_report_reads_only() {
    let db = DeviceDb::builtin().unwrap();
    for (id, words) in [(1660, "DPI [800 #FF0000"), (3486, "not known to Rigsapp")] {
        let mut bench = Bench::new(SimulatedX3Pro::older().behind_receiver(), "rongyuan-report");
        bench.simulated.state().id = id;
        let mut text = String::new();
        report::one(&mut bench.mouse, &db, &mut text);
        assert!(text.contains(words), "{text}");
        assert!(bench.simulated.state().stored.is_empty());
    }
}
