use super::compx::{self, Compx};
use super::*;
use crate::color::Rgb;
use crate::fake::SimulatedCompx;
use crate::logitech_hidpp20::onboard::LedEffect;
use crate::razer::Special;

/// A Lamzu Maya by its cable.
fn maya() -> (SmallMouse, SimulatedCompx) {
    open([0x0B, 4, 2, 0], compx::COMPX, 0xF50F)
}

fn open(who: [u8; 4], vendor: u16, product: u16) -> (SmallMouse, SimulatedCompx) {
    let mouse = SimulatedCompx::new(who);
    let link = Compx::new(mouse.clone(), false).without_waiting();
    (compx::connect(link, vendor, product, None).unwrap(), mouse)
}

fn number(mouse: &mut SmallMouse, id: &str) -> Option<i32> {
    let image = mouse.read_image().unwrap();
    number_of(&mouse.options(&image), id)
}

#[test]
fn shows_what_the_mouse_has_and_writes_nothing() {
    let (mut mouse, fake) = maya();
    assert_eq!((mouse.maker(), mouse.name()), ("Lamzu", "Maya"));
    for (id, value) in [
        (PROFILE, 1),
        (DPI_STEPS, 4),
        (DPI_ACTIVE, 2),
        ("dpi-step-1", 400),
        ("dpi-step-4", 3200),
        ("report-rate", 1000),
        ("lift-off-mm", 10),
        ("debounce", 4),
        ("motion-sync", 1),
        ("auto-sleep", 60),
    ] {
        assert_eq!(number(&mut mouse, id), Some(value), "{id}");
    }
    assert_eq!(number(&mut mouse, "dpi-step-5"), None, "not in use");
    let image = mouse.read_image().unwrap();
    assert_eq!(mouse.jobs(&image)[5], (6, Some(Remap::Special(Special::DpiCycle))));
    assert!(!fake.state().commands.contains(&7));
    let before = fake.state().commands.len();
    mouse.read_image().unwrap();
    let asked = fake.state().commands.len() - before;
    assert!(asked < 25, "neighbours are read together: {asked}");
}

#[test]
fn changes_one_value_and_its_sum() {
    let (mut mouse, fake) = maya();
    let before = fake.state().memory.clone();
    let now = mouse.set_option("dpi-step-2", 1200.into()).unwrap();
    assert_eq!(now.value, 1200.into());
    mouse.set_option("ripple-control", 1.into()).unwrap();
    let red = OptionValue::Light(LedEffect::Fixed {
        color: Rgb::new(255, 16, 0),
    });
    mouse.set_option("dpi-colour-1", red).unwrap();
    let after = fake.state().memory.clone();
    let changed: Vec<usize> = (0..before.len()).filter(|&at| before[at] != after[at]).collect();
    assert_eq!(changed, [16, 17, 19, 45, 46, 47, 177, 178]);
    assert_eq!(after[16..20], [23, 23, 0, 0x27]);
    assert!(mouse.set_option("dpi-step-2", 40_000.into()).is_err());
    assert!(
        mouse.set_option("report-rate", 8000.into()).is_err(),
        "not by its cable"
    );
    assert!(mouse.set_option(DPI_ACTIVE, 5.into()).is_err());
    drop(mouse);
    assert_eq!(fake.state().commands.last(), Some(&3), "let go");
}

#[test]
fn a_new_step_has_a_speed() {
    let (mut mouse, _) = maya();
    mouse.set_option(DPI_STEPS, 6.into()).unwrap();
    assert_eq!(number(&mut mouse, "dpi-step-6"), Some(3200));
    mouse.set_option(DPI_ACTIVE, 6.into()).unwrap();
    mouse.set_option(DPI_STEPS, 3.into()).unwrap();
    assert_eq!(number(&mut mouse, DPI_ACTIVE), Some(1));
}

#[test]
fn buttons_keep_a_left_click() {
    let (mut mouse, fake) = maya();
    mouse.remap(4, Some(Remap::Special(Special::DpiUp))).unwrap();
    assert_eq!(fake.state().memory[108..112], [2, 2, 0, 0x51]);
    assert!(mouse.remap(1, Some(Remap::Nothing)).is_err());
    assert!(mouse.remap(9, Some(Remap::Nothing)).is_err());
    assert!(
        mouse.remap(4, Some(Remap::Special(Special::Hypershift))).is_err(),
        "it cannot"
    );
    mouse.remap(5, Some(Remap::Mouse(1))).unwrap();
    mouse.remap(1, Some(Remap::Nothing)).unwrap();
    mouse.remap(1, None).unwrap();
    mouse.remap(4, None).unwrap();
    assert_eq!(fake.state().memory[108..112], [1, 8, 0, 0x4C]);
    fake.state().memory[108] = 6;
    let image = mouse.read_image().unwrap();
    assert_eq!(mouse.jobs(&image)[3], (4, None), "a macro");
}

#[test]
fn a_button_types_a_key_unless_something_else_is_there() {
    let (mut mouse, fake) = maya();
    let undo = Remap::Key {
        usage: 0x1D,
        modifiers: 1,
    };
    mouse.remap(4, Some(undo)).unwrap();
    assert_eq!(fake.state().memory[108..112], [5, 0, 0, 0x50]);
    assert_eq!(fake.state().memory[0x160], 4);
    mouse.remap(4, Some(Remap::Media(0xE9))).unwrap();
    let image = mouse.read_image().unwrap();
    assert_eq!(mouse.jobs(&image)[3], (4, Some(Remap::Media(0xE9))));
    mouse.remap(4, None).unwrap();
    fake.state().memory[0x180..0x184].copy_from_slice(&[9, 8, 7, 6]);
    let before = fake.state().memory.clone();
    assert!(mouse.remap(5, Some(undo)).is_err());
    assert_eq!(fake.state().memory, before);
}

#[test]
fn a_backup_gives_everything_back() {
    let (mut mouse, fake) = maya();
    let backup = MemoryBackup {
        model: "Lamzu Maya".to_owned(),
        image: mouse.read_image().unwrap(),
    };
    let before = fake.state().memory.clone();
    let identity = crate::backup_file::BackupIdentity {
        device: "maya".to_owned(),
        vendor_id: 0x3554,
        product_id: 0xF50F,
        unit_id: None,
        firmware: None,
        created: "now".to_owned(),
    };
    let (_, back) = MemoryBackup::from_text(&backup.to_text(&identity)).unwrap();
    assert_eq!(back, backup);
    mouse.set_option("dpi-step-1", 6400.into()).unwrap();
    mouse.remap(6, Some(Remap::Nothing)).unwrap();
    assert_eq!(mouse.put_back(&back.image).unwrap(), 2);
    assert_eq!(fake.state().memory, before);
    let (mut other, _) = open([14, 1, 1, 0], compx::COMPX, 0xF520);
    assert!(other.put_back(&back.image).is_err());
}

#[test]
fn each_model_has_its_own() {
    let (mut pulsar, _) = open([0x57, 0x46, 3, 3], compx::PULSAR, 0x5406);
    assert_eq!((pulsar.maker(), pulsar.name()), ("Pulsar", "X2 CrazyLight Medium"));
    // Its sensor counts by 10.
    assert_eq!(number(&mut pulsar, "dpi-step-2"), Some(160));
    assert_eq!(
        pulsar.set_option("dpi-step-2", 31_250.into()).unwrap().value,
        31_300.into()
    );
    pulsar.set_option("report-rate", 8000.into()).unwrap();
    let (atk, fake) = open([1, 3, 3, 0], compx::ATK, 0x11D9);
    assert_eq!((atk.maker(), atk.name()), ("ATK", "A9 Ultimate"));
    assert!(fake.state().commands.contains(&0x10));
    let (mut wolves, _) = open([1, 11, 3, 0], compx::G_WOLVES, 0x3854);
    assert_eq!(wolves.name(), "HTS Plus Pro");
    let image = wolves.read_image().unwrap();
    assert_eq!(wolves.jobs(&image).len(), 5);
    for (vendor, product, who) in [(compx::COMPX, 0xF524, [7, 99, 0, 0]), (compx::ATK, 1, [9, 9, 0, 0])] {
        let link = Compx::new(SimulatedCompx::new(who), false).without_waiting();
        assert!(compx::connect(link, vendor, product, None).is_err());
    }
}

#[test]
fn a_change_of_an_atk_mouse_is_saved_by_its_profiles() {
    let (mut mouse, fake) = open([1, 3, 3, 0], compx::ATK, 0x11D9);
    mouse.set_option("motion-sync", 0.into()).unwrap();
    let state = fake.state();
    let profiles = state.commands.iter().filter(|command| **command == 0x0F).count();
    assert_eq!((profiles, state.profile), (2, 0));
}

#[test]
fn a_sleeping_mouse_is_only_silent() {
    let fake = SimulatedCompx::new([0x0B, 4, 0, 0]);
    fake.state().asleep = true;
    let link = Compx::new(fake, false).without_waiting();
    assert!(is_silence(
        &compx::connect(link, compx::COMPX, 0xF50D, None).err().unwrap()
    ));
    let alone = Compx::new(SimulatedCompx::new([0, 0, 0, 0]), false).without_waiting();
    assert!(is_silence(
        &compx::connect(alone, compx::COMPX, 0xF50D, None).err().unwrap()
    ));
}

#[test]
fn only_the_makers_collections_are_used() {
    use crate::listing::{Collection, HidList};
    let sample = |product, usages, path| Collection::sample((compx::COMPX, product), usages, 1, "mouse", path);
    let list = HidList::from_collections(vec![
        sample(0xF50F, (0x01, 0x02), "mouse"),
        sample(0xF50F, (0xFF02, 2), "settings"),
        sample(0xF50F, (0x01, 0x06), "keys"),
        sample(0x1234, (0xFF02, 2), "unknown"),
    ]);
    let found = find_endpoints(&list);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, "settings");
}

#[test]
fn a_sabre_v2_pro_is_not_asked_who_it_is() {
    let (mut mouse, fake) = open([0; 4], compx::CORSAIR, 11050);
    assert_eq!((mouse.maker(), mouse.name()), ("Corsair", "SABRE v2 PRO"));
    assert!(!fake.state().commands.contains(&1));
    mouse.set_option("dpi-step-1", 33_000.into()).unwrap();
    // As its documentation says: 659, its high bits in the flags, for both axes.
    assert_eq!(fake.state().memory[12..16], [0x93, 0x93, 0x88, 0xA7]);
}

#[test]
fn a_dareu_is_known_by_its_usb_number() {
    let (mut mouse, fake) = open([0; 4], compx::DAREU, 0x1117);
    assert_eq!((mouse.maker(), mouse.name()), ("Dareu", "A950 PRO Mg"));
    assert!(!fake.state().commands.contains(&1), "it is not asked who it is");
    mouse.set_option("dpi-step-2", 1000.into()).unwrap();
    assert_eq!(number(&mut mouse, "dpi-step-2"), Some(1000));
    let before = number(&mut mouse, "auto-sleep");
    assert_ne!(before, Some(300));
    mouse.set_option("auto-sleep", 300.into()).unwrap();
    assert_eq!(number(&mut mouse, "auto-sleep"), Some(300));
    assert_eq!(fake.state().memory[181..185], [1, 0x54, 30, 0x37]);
}
