//! The light every device shows together ([`rigsapp_core::light_sync`]), as each kind of device
//! takes it: the one chosen, or the nearest it has. Everything here is in the devices' RAM.

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_core::light_show::{Colour, Painted, SCENES};
use rigsapp_core::light_sync::{Follows, Look, Pattern, Plays};
use rigsapp_hid::Transport;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::drawn_lights::is_a_keyboard;
use rigsapp_hid::logitech_hidpp20::onboard::{Brightness, LedEffect};
use rigsapp_hid::logitech_hidpp20::options::{DeviceOption, OptionKind};
use rigsapp_hid::logitech_hidpp20::{Direction, Hidpp20Device, Light, LightKind, Lights, OnboardMode, feature};

use crate::Error;
use crate::logitech::{Device, Maker};
use crate::onboard::OnboardState;
use crate::open::optional;

/// Logitech's number of the effect that breathes.
const BREATHING: u16 = 0x0A;

fn rgb(Colour([red, green, blue]): Colour) -> Rgb {
    Rgb::new(red, green, blue)
}

/// The patterns to try, the one wanted first.
fn from(pattern: Pattern) -> impl Iterator<Item = Pattern> {
    std::iter::successors(Some(pattern), |pattern| pattern.plainer())
}

fn follows(look: &Look, shown: Pattern) -> Follows {
    if shown == look.pattern && look.scene.is_none() {
        Follows::Exactly
    } else {
        Follows::Nearly(shown)
    }
}

/// What a device with these lights shows; `None`: not even a colour.
pub fn light(look: &Look, lights: &Lights) -> Option<(Light, Follows)> {
    let (period_ms, brightness) = (look.period_ms, look.brightness);
    if let Some(scene) = look.scene {
        let light = Light::Painted {
            scene,
            period_ms,
            brightness,
        };
        if lights.accepts(&light) {
            return Some((light, Follows::Exactly));
        }
    }
    from(look.pattern).find_map(|pattern| {
        let light = match pattern {
            Pattern::Fixed => Light::Colours {
                everywhere: rgb(look.still()),
                keys: Vec::new(),
            },
            Pattern::Breathing => Light::Breathing {
                // Without a brightness of its own, a duller colour.
                colour: rgb(if lights.is_paced() { look.colour } else { look.still() }),
                period_ms,
                brightness,
            },
            Pattern::Cycle => Light::Cycle { period_ms, brightness },
            Pattern::Wave => Light::Wave {
                period_ms,
                brightness,
                direction: Direction::Right,
            },
        };
        lights.accepts(&light).then_some((light, follows(look, pattern)))
    })
}

/// The same for a keyboard that plays its own effects: some scenes are close to one of them.
fn nearest(look: &Look, lights: &Lights) -> Option<(Light, Follows)> {
    match look.stars().filter(|_| twinkles(lights)) {
        Some(colour) => Some((Light::Starlight { colour: rgb(colour) }, Follows::Nearly(Pattern::Wave))),
        None => light(look, lights),
    }
}

/// Whether these are the lights of a keyboard that no scene is drawn on, but whose keys can light up here
/// and there.
fn twinkles(lights: &Lights) -> bool {
    let kinds = lights.kinds();
    !kinds.contains(&LightKind::Painted) && kinds.contains(&LightKind::Starlight) && is_a_keyboard(&lights.keys)
}

/// The lights of a device that can be lit for a moment; those that keep all they are given have
/// others for that, if any.
fn lent(device: &Device) -> Option<&Lights> {
    match device.maker {
        Maker::Small(_) => device.live.as_ref().map(|live| &live.lights),
        _ => device.lights.as_ref(),
    }
}

/// What `device` shows of `look` with its [`Device::lights`], or those it has for a moment.
pub fn on_device(look: &Look, device: &Device) -> Option<(Light, Follows)> {
    nearest(look, lent(device)?)
}

/// The same for a light that only knows these effects.
pub fn effect(look: &Look, ids: &[u16]) -> Option<(LedEffect, Follows)> {
    let brightness = Brightness::percent(look.brightness)?;
    from(look.pattern).find_map(|pattern| {
        let effect = match pattern {
            Pattern::Fixed => LedEffect::Fixed {
                color: rgb(look.still()),
            },
            Pattern::Breathing => LedEffect::Breathing {
                color: rgb(look.colour),
                period_ms: look.period_ms,
                brightness,
            },
            Pattern::Cycle => LedEffect::Cycle {
                period_ms: look.period_ms,
                brightness,
            },
            Pattern::Wave => return None,
        };
        let id = u16::from(effect.encode()[0]);
        ids.contains(&id).then_some((effect, follows(look, pattern)))
    })
}

/// The settings of `device` that are lights, each with what it can show.
pub fn light_options(device: &Device) -> impl Iterator<Item = (&DeviceOption, &[u16])> {
    device.options.iter().filter_map(|option| match &option.kind {
        OptionKind::Light(ids) => Some((option, ids.as_slice())),
        _ => None,
    })
}

/// How `device` follows; `None`: it has no light Rigsapp can set.
pub fn follower(look: &Look, device: &Device) -> Option<Follows> {
    let mut options = light_options(device);
    if matches!(device.maker, Maker::Small(_)) && device.live.is_none() {
        return (device.lights.is_some() || options.next().is_some()).then_some(Follows::Not);
    }
    let lit = on_device(look, device).map(|(_, follows)| follows);
    lit.or_else(|| {
        options
            .find_map(|(_, ids)| effect(look, ids))
            .map(|(_, follows)| follows)
    })
}

/// What lights of this kind do of the ready-made looks.
pub fn plays_of(lights: &Lights) -> Plays {
    let scene = Light::Painted {
        scene: Painted::new(&SCENES[0]),
        period_ms: 4000,
        brightness: 100,
    };
    if lights.accepts(&scene) {
        Plays::Ground
    } else if twinkles(lights) {
        Plays::Twinkles
    } else if lights.kinds().contains(&LightKind::Breathing) {
        Plays::Breathes
    } else {
        Plays::Colour
    }
}

/// The same for a whole device.
pub fn plays(device: &Device) -> Plays {
    match lent(device) {
        Some(lights) => plays_of(lights),
        None if light_options(device).any(|(_, ids)| ids.contains(&BREATHING)) => Plays::Breathes,
        None => Plays::Colour,
    }
}

/// What the zones of a mouse of the device base can show, by the zone's number. A mouse that
/// only lights itself from its memory has none.
fn zones<T: Transport>(hidpp: &mut Hidpp20Device<T>, spec: &DeviceSpec) -> Result<Vec<(u8, Vec<u16>)>, Error> {
    if hidpp.feature_index(feature::COLOR_LED_EFFECTS)?.is_none() {
        return Ok(Vec::new());
    }
    spec.leds
        .iter()
        .map(|led| Ok((led.zone, hidpp.led_zone_effect_ids(led.zone)?)))
        .collect()
}

/// Has a mouse of the device base show `look` until it is unplugged or changes profile. `Not`:
/// it takes its light from its memory only.
pub fn show_on_mouse<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    look: &Look,
) -> Result<Follows, Error> {
    let mut follows = Follows::Not;
    for (zone, ids) in zones(hidpp, spec)? {
        let Some((effect, how)) = effect(look, &ids) else {
            continue;
        };
        show_effect(hidpp, zone, &effect)?;
        follows = how;
    }
    Ok(follows)
}

/// Has it show what its profile in use says again.
pub fn show_mouse_profile<T: Transport>(hidpp: &mut Hidpp20Device<T>, spec: &DeviceSpec) -> Result<(), Error> {
    if optional(hidpp.onboard_mode())? != Some(OnboardMode::Onboard) {
        return Ok(());
    }
    let zones = zones(hidpp, spec)?;
    if zones.is_empty() {
        return Ok(());
    }
    let state = OnboardState::read(hidpp)?;
    let number = state.resolve(None)?;
    let profile = state.read_profile(hidpp, number)?;
    for led in &spec.leds {
        let own = led.profile_slot.and_then(|slot| profile.led(slot.into()));
        if let Some(own) = own.filter(|own| !matches!(own, LedEffect::Unknown(_))) {
            show_effect(hidpp, led.zone, &own)?;
        }
    }
    Ok(())
}

/// An effect that shows already is left alone: it would start again.
fn show_effect<T: Transport>(hidpp: &mut Hidpp20Device<T>, zone: u8, effect: &LedEffect) -> Result<(), Error> {
    if hidpp.led_zone_effect(zone).ok() != Some(*effect) {
        hidpp.set_led_zone_effect(zone, effect)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rigsapp_core::device_db::DeviceDb;
    use rigsapp_core::light_show::scene;
    use rigsapp_hid::fake::SimulatedMouse;

    use super::*;

    fn look(pattern: Pattern) -> Look {
        Look {
            pattern,
            colour: Colour([0, 200, 100]),
            period_ms: 3000,
            brightness: 50,
            scene: None,
        }
    }

    #[test]
    fn a_device_shows_the_nearest_light_it_has() {
        let lights = |kinds: &[LightKind]| Lights::of_kinds(kinds, Vec::new());
        let all = lights(&[
            LightKind::Off,
            LightKind::Colours,
            LightKind::Breathing,
            LightKind::Cycle,
            LightKind::Wave,
        ]);
        for pattern in Pattern::ALL {
            assert_eq!(light(&look(pattern), &all).unwrap().1, Follows::Exactly);
        }
        let few = lights(&[LightKind::Off, LightKind::Colours, LightKind::Cycle]);
        assert_eq!(
            light(&look(Pattern::Wave), &few).unwrap().1,
            Follows::Nearly(Pattern::Cycle)
        );
        let (shown, how) = light(&look(Pattern::Breathing), &few).unwrap();
        assert_eq!(how, Follows::Nearly(Pattern::Fixed));
        assert_eq!(
            shown,
            Light::Colours {
                everywhere: Rgb::new(0, 100, 50),
                keys: Vec::new()
            }
        );
        assert_eq!(light(&look(Pattern::Fixed), &lights(&[LightKind::Off])), None);
        // A scene: painted where Rigsapp draws the lights, its main colour elsewhere.
        for scene in SCENES {
            let look = Look::of_scene(scene, 100);
            assert!(matches!(
                light(&look, &all.clone().painted()).unwrap(),
                (Light::Painted { .. }, Follows::Exactly)
            ));
            let (shown, how) = light(&look, &all).unwrap();
            assert_eq!(how, Follows::Nearly(look.pattern), "{}", scene.id);
            let (Light::Colours { everywhere: colour, .. } | Light::Breathing { colour, .. }) = shown else {
                panic!("{}: {shown:?}", scene.id);
            };
            assert_eq!(colour, rgb(look.colour), "{}", scene.id);
        }
        // Only a colour: a controller's light bar.
        assert_eq!(
            effect(&look(Pattern::Wave), &[1]).unwrap().1,
            Follows::Nearly(Pattern::Fixed)
        );
    }

    #[test]
    fn a_keyboard_that_takes_no_picture_plays_what_is_nearest() {
        let kinds = [LightKind::Colours, LightKind::Breathing, LightKind::Starlight];
        let keyboard = Lights::of_kinds(&kinds, (1..=60).collect());
        assert_eq!(plays_of(&keyboard), Plays::Twinkles);
        let shown = |id: &str| {
            let look = Look::of_scene(scene(id).unwrap(), 100);
            let (light, how) = nearest(&look, &keyboard).unwrap();
            assert_eq!(Plays::Twinkles.moves(&look), light.kind() != LightKind::Colours, "{id}");
            assert_ne!(
                light,
                Light::Starlight {
                    colour: Rgb::new(0, 0, 0)
                },
                "{id}"
            );
            (light.kind(), how)
        };
        assert_eq!(shown("code"), (LightKind::Starlight, Follows::Nearly(Pattern::Wave)));
        let of_kind = |kind| SCENES.iter().filter(|scene| shown(scene.id).0 == kind).count();
        for kind in kinds {
            assert!(of_kind(kind) > 0, "{kind:?}");
        }
        // A mouse, and a keyboard without these effects, breathe.
        let mouse = Lights::of_kinds(&kinds, Vec::new());
        assert_eq!(plays_of(&mouse), Plays::Breathes);
        // The plain looks are as they were.
        assert_eq!(
            nearest(&look(Pattern::Breathing), &keyboard).unwrap().1,
            Follows::Exactly
        );
    }

    #[test]
    fn a_mouse_follows_in_its_ram_and_gets_its_profile_back() {
        let spec = DeviceDb::builtin().unwrap().find_id("g502").unwrap().clone();
        let mut hidpp = Hidpp20Device::new(SimulatedMouse::g502(), 0xFF);
        let before = OnboardState::read(&mut hidpp)
            .unwrap()
            .read_profile(&mut hidpp, 2)
            .unwrap();
        let own: Vec<_> = spec
            .leds
            .iter()
            .map(|led| before.led(led.profile_slot.unwrap().into()).unwrap())
            .collect();

        let how = show_on_mouse(&mut hidpp, &spec, &look(Pattern::Wave)).unwrap();
        assert_eq!(how, Follows::Nearly(Pattern::Cycle));
        let cycle = LedEffect::Cycle {
            period_ms: 3000,
            brightness: Brightness::percent(50).unwrap(),
        };
        for led in &spec.leds {
            assert_eq!(hidpp.led_zone_effect(led.zone).unwrap(), cycle);
        }
        let after = OnboardState::read(&mut hidpp)
            .unwrap()
            .read_profile(&mut hidpp, 2)
            .unwrap();
        assert_eq!(after, before, "its memory is not touched");

        show_mouse_profile(&mut hidpp, &spec).unwrap();
        for (led, own) in spec.leds.iter().zip(own) {
            assert_eq!(hidpp.led_zone_effect(led.zone).unwrap(), own);
        }
    }
}
