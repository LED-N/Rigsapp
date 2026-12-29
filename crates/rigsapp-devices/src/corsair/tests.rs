use rigsapp_hid::corsair_bragi::models::{MODELS, Role};
use rigsapp_hid::fake::SimulatedBragi;
use rigsapp_hid::logitech_hidpp20::DeviceType;

use super::*;

pub(super) fn found(name: &str, target: u8) -> Found {
    let model = MODELS.iter().find(|model| model.name == name).unwrap();
    Found {
        endpoint: BragiEndpoint {
            model: Some(model),
            receiver: None,
            path: "requests".to_owned(),
            events: None,
            product_id: model.product_ids[0],
            instance: "instance".to_owned(),
            product: None,
        },
        model,
        dialect: model.dialect,
        target,
        serial: "1234".to_owned(),
    }
}

fn read(name: &str, wanted: &AllWanted) -> Device {
    let found = found(name, 0);
    let mut open = Bragi::connect(SimulatedBragi::new(found.model), found.dialect, 0).unwrap();
    let device = read_device(&mut open, &found, wanted).unwrap();
    assert!(open.transport().writes.is_empty(), "only read");
    device
}

#[test]
fn a_device_is_read_with_what_the_user_chose() {
    let mouse = read("M75", &AllWanted::new());
    assert_eq!((mouse.maker, mouse.kind), (Maker::Corsair, Some(DeviceType::Mouse)));
    assert!(
        mouse
            .controls
            .iter()
            .any(|control| control.id == BUTTONS + Role::Back as u16)
    );
    assert!(mouse.lights.is_some() && mouse.travel == 0 && is_index(mouse.place.device_index));

    let mut keyboard = read("K70 MAX", &AllWanted::new());
    assert_eq!(keyboard.travel, 40);
    let deeper = KeyDepth {
        press: 31,
        ..keyboard.depths[0]
    };
    let depths = set_depths(&keyboard, Some(&[deeper])).unwrap();
    assert_eq!((depths[0], depths.len()), (deeper, keyboard.depths.len()));
    assert!(set_depths(&keyboard, Some(&[KeyDepth { press: 90, ..deeper }])).is_err());
    let own = keyboard.depths.clone();
    keyboard.depths = depths;
    assert_eq!(set_depths(&keyboard, None).unwrap(), own);

    let wanted = Wanted {
        options: vec![("dpi-step-2".to_owned(), 2000.into()), ("dpi".to_owned(), 7.into())],
        ..Wanted::default()
    };
    let mouse = read("M75", &AllWanted::from([(mouse.key, wanted)]));
    let value = |id: &str| {
        let option = mouse.options.iter().find(|option| option.id == id).unwrap();
        option.value.number().unwrap()
    };
    assert_eq!((value("dpi-step-2"), value("dpi")), (2000, 1200));
}
