//! Windows Dynamic Lighting. Enumeration is passive; only a user-selected lamp
//! gets an active LampArray object. Holding the object keeps the effect alive.
mod effects;
pub use effects::{Effect, Scene};
pub mod openrgb;

#[derive(Clone, Debug)]
pub struct Light {
    pub key: String,
    pub name: String,
    pub active: bool,
    pub scene: Option<Scene>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paint {
    pub from: [u8; 3],
    pub to: [u8; 3],
    pub brightness: u8,
}

pub fn rgb(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some([0, 2, 4].map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("two hex digits")))
}

impl Paint {
    fn at(&self, index: u32, count: u32) -> [u8; 3] {
        let last = count.saturating_sub(1).max(1);
        let x = index.min(last);
        std::array::from_fn(|i| {
            ((u32::from(self.from[i]) * (last - x) + u32::from(self.to[i]) * x + last / 2) / last) as u8
        })
    }
}

#[cfg(windows)]
pub use win32::Desk;
#[cfg(windows)]
mod win32 {
    #![allow(unsafe_code)]
    use super::*;
    use std::{collections::BTreeMap, marker::PhantomData, rc::Rc};
    use windows::Devices::Lights::Effects::{
        LampArrayCustomEffect, LampArrayEffectPlaylist, LampArrayRepetitionMode, LampArrayUpdateRequestedEventArgs,
    };
    use windows::Devices::{Enumeration::DeviceInformation, Lights::LampArray};
    use windows::Foundation::{TimeSpan, TypedEventHandler};
    use windows::UI::Color;
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
    use windows::core::HSTRING;

    // The delegate only owns an immutable description of the animation. It
    // references neither the device nor the playlist, avoiding a COM cycle.
    struct Animation {
        playlist: LampArrayEffectPlaylist,
        effect: LampArrayCustomEffect,
        token: i64,
    }

    impl Animation {
        fn prepare(lamp: &LampArray, scene: Scene, points: Vec<effects::Point>) -> windows::core::Result<Self> {
            let indices: Vec<_> = (0..points.len() as i32).collect();
            let effect = LampArrayCustomEffect::CreateInstance(lamp, &indices)?;
            let playlist = LampArrayEffectPlaylist::new()?;
            let interval = lamp.MinUpdateInterval()?.Duration.max(500_000); // at most 20 updates per second
            // Keep a full cycle even on a particularly slow controller.
            let duration = (i64::from(scene.seconds) * 10_000_000).max(interval);
            effect.SetDuration(TimeSpan { Duration: duration })?;
            effect.SetUpdateInterval(TimeSpan { Duration: interval })?;
            let handler =
                TypedEventHandler::<LampArrayCustomEffect, LampArrayUpdateRequestedEventArgs>::new(move |_, args| {
                    let frame = args.ok()?;
                    let elapsed = frame.SinceStarted()?.Duration.rem_euclid(duration);
                    let phase = elapsed as f32 / duration as f32;
                    let colours: Vec<_> = points.iter().map(|&p| colour(scene.sample(p, phase))).collect();
                    frame.SetColorsForIndices(&colours, &indices)
                });
            let token = effect.UpdateRequested(&handler)?;
            let animation = Self {
                playlist,
                effect,
                token,
            };
            animation.playlist.SetRepetitionMode(LampArrayRepetitionMode::Forever)?;
            animation.playlist.Append(&animation.effect)?;
            Ok(animation)
        }
    }

    impl Drop for Animation {
        fn drop(&mut self) {
            let _ = self.playlist.Stop();
            let _ = self.effect.RemoveUpdateRequested(self.token);
        }
    }

    struct Claim {
        scene: Scene,
        _animation: Option<Animation>,
        lamp: LampArray,
    }

    // Some firmware gives every key the same position. Avoid an unbounded
    // sequence of COM calls on large addressable strips.
    fn positions(lamp: &LampArray, n: i32) -> Vec<effects::Point> {
        let coords = if (2..=512).contains(&n) {
            (0..n)
                .map(|i| {
                    let p = lamp.GetLampInfo(i)?.Position()?;
                    Ok([p.X, p.Y])
                })
                .collect::<windows::core::Result<Vec<_>>>()
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        effects::layout(n as u32, &coords)
    }

    pub struct Desk {
        claimed: BTreeMap<String, Claim>,
        // Balanced RoUninitialize and all device operations on the same thread.
        local: PhantomData<Rc<()>>,
    }
    fn error(e: windows::core::Error) -> String {
        e.to_string()
    }

    fn colour([r, g, b]: [u8; 3]) -> Color {
        Color {
            A: 255,
            R: r,
            G: g,
            B: b,
        }
    }

    impl Desk {
        pub fn new() -> Result<Self, String> {
            // SAFETY: initialise the current worker. Only success is balanced in Drop.
            unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(error)?;
            Ok(Self {
                claimed: BTreeMap::new(),
                local: PhantomData,
            })
        }

        fn enumerate(&self) -> windows::core::Result<Vec<(Light, HSTRING)>> {
            let query = LampArray::GetDeviceSelector()?;
            let found = DeviceInformation::FindAllAsyncAqsFilter(&query)?.join()?;
            let mut list = Vec::new();
            for info in found {
                let id = info.Id()?;
                let key = crate::inventory::instance("lamp", &id.to_string_lossy());
                let name = info.Name().map(|n| n.to_string_lossy()).unwrap_or_default();
                let active = self
                    .claimed
                    .get(&key)
                    .is_some_and(|c| c.lamp.IsConnected().unwrap_or(false) && c.lamp.IsAvailable().unwrap_or(true));
                list.push((
                    Light {
                        scene: self.claimed.get(&key).map(|c| c.scene),
                        key,
                        name: if name.is_empty() { "LampArray".to_owned() } else { name },
                        active,
                    },
                    id,
                ));
            }
            Ok(list)
        }

        pub fn list(&mut self) -> Result<Vec<Light>, String> {
            let entries = self.enumerate().map_err(error)?;
            self.claimed
                .retain(|key, c| entries.iter().any(|(l, _)| l.key == *key) && c.lamp.IsConnected().unwrap_or(false));
            Ok(entries.into_iter().map(|(light, _)| light).collect())
        }

        pub fn apply(&mut self, key: &str, paint: Paint) -> Result<usize, String> {
            self.play(key, paint.into())
        }

        pub fn play(&mut self, key: &str, scene: Scene) -> Result<usize, String> {
            let paint = scene.paint;
            if paint.brightness > 100 || !(2..=16).contains(&scene.seconds) {
                return Err("invalid brightness or period".to_owned());
            }
            let mut choices = self
                .enumerate()
                .map_err(error)?
                .into_iter()
                .filter(|(l, _)| l.key == key);
            let (_, id) = choices.next().ok_or("lighting device no longer connected")?;
            if choices.next().is_some() {
                return Err("ambiguous device".to_owned());
            }
            let lamp = match self.claimed.get(key) {
                Some(claim) => claim.lamp.clone(),
                None => LampArray::FromIdAsync(&id).map_err(error)?.join().map_err(error)?,
            };
            if !lamp.IsConnected().map_err(error)? || !lamp.IsAvailable().unwrap_or(true) {
                return Err("Windows has assigned this light to another application".to_owned());
            }
            let n = lamp.LampCount().map_err(error)?;
            if !(1..=16384).contains(&n) {
                return Err("unsupported lamp count".into());
            }
            let points = positions(&lamp, n);
            let animation = if scene.effect == Effect::Still {
                None
            } else {
                Some(Animation::prepare(&lamp, scene, points.clone()).map_err(error)?)
            };
            // Only stop a previous animation after validating its replacement.
            self.claimed.remove(key);
            lamp.SetBrightnessLevel(f64::from(paint.brightness) / 100.)
                .map_err(error)?;
            if animation.is_none() {
                if paint.from == paint.to || n == 1 {
                    lamp.SetColor(colour(scene.sample(points[0], 0.))).map_err(error)?;
                } else {
                    let indices: Vec<_> = (0..n).collect();
                    let colours: Vec<_> = points.iter().map(|&p| colour(scene.sample(p, 0.))).collect();
                    lamp.SetColorsForIndices(&colours, &indices).map_err(error)?;
                }
            }
            lamp.SetIsEnabled(true).map_err(error)?;
            if let Some(animation) = &animation {
                animation.playlist.Start().map_err(error)?;
            }
            self.claimed.insert(
                key.to_owned(),
                Claim {
                    lamp,
                    _animation: animation,
                    scene,
                },
            );
            Ok(n as usize)
        }

        pub fn release(&mut self, key: &str) {
            self.claimed.remove(key);
        }
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            self.claimed.clear();
            // SAFETY: successful matching RoInitialize, same thread and no live object.
            unsafe {
                RoUninitialize();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_colour_and_fade_endpoints() {
        assert_eq!(rgb(" #fe890a "), Some([254, 137, 10]));
        for invalid in ["fff", "00bb9x", "1234ab3", "é5555"] {
            assert_eq!(rgb(invalid), None)
        }
        let paint = Paint {
            from: [0, 32, 255],
            to: [255, 12, 120],
            brightness: 80,
        };
        assert_eq!(paint.at(0, 1), paint.from);
        assert_eq!(paint.at(0, 3), paint.from);
        assert_eq!(paint.at(1, 3), [128, 22, 188]);
        assert_eq!(paint.at(2, 3), paint.to);
    }
}
