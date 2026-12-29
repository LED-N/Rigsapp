//! Manual WGI adapter for HID gamepads and joysticks without a known layout.
//! Enumeration uses only metadata. Read only the explicitly selected physical
//! source. Keyboard/mouse collections, Valve vendor reports and ViGEm output
//! identities are never candidates.
use super::native::WindowsInput;
use rigsapp_core::{
    gamepad::{
        State,
        generic::{AXES, BUTTONS, DEVICES, Device, HATS, Layout, Reading},
    },
    trusted,
};
use rigsapp_hid::{
    gamepad::{self, Frame},
    listing::HidList,
};
use windows::Gaming::Input::{GameControllerSwitchPosition, RawGameController};

type Slot = (Device, RawGameController);

fn index<T>(values: &[T], one_based: u8) -> Option<&T> {
    values.get(usize::from(one_based.checked_sub(1)?))
}
fn translate(layout: &Layout, buttons: &[bool], axes: &[f64], hats: &[GameControllerSwitchPosition]) -> Option<Frame> {
    if axes.iter().any(|a| !a.is_finite() || !(0.0..=1.0).contains(a)) {
        return None;
    }
    let mut frame = Frame::default();
    let down = |n| index(buttons, n).copied().unwrap_or(false);
    for (i, key) in layout.buttons.iter().enumerate() {
        if down(*key) {
            frame.buttons |= 1 << i
        }
    }
    if let Some(value) = index(hats, layout.hat) {
        // WGI: centre, north, north-east etc., clockwise.
        let bits = [0_u16, 1, 9, 8, 10, 2, 6, 4, 5].get(value.0 as usize)?;
        frame.buttons |= *bits << 6;
    }
    for (i, axis) in layout.axes.iter().enumerate() {
        if *axis == 0 {
            continue;
        }
        let mut v = *index(axes, axis.unsigned_abs())?;
        if *axis < 0 {
            v = 1. - v;
        }
        frame.axes[i] = if i < 4 {
            ((2. * v - 1.) * 32767.).round() as i16
        } else {
            (v * 32767.).round() as i16
        };
    }
    for (side, b) in layout.triggers.iter().enumerate() {
        if down(*b) {
            frame.axes[4 + side] = 32767
        }
    }
    Some(frame)
}

fn describe(pad: RawGameController, list: &HidList) -> Option<Slot> {
    let vid = pad.HardwareVendorId().ok()?;
    let pid = pad.HardwareProductId().ok()?;
    if vid == 0
        || pid == 0
        || matches!(
            (vid, pid),
            (0x28de, _) | (0x045e, 0x028e) | (0x054c, 0x05c4 | 0x09cc | 0x0ce6 | 0x0df2)
        )
    {
        return None;
    }
    // Corroborate WGI with a physical HID game collection. Reject the pair
    // altogether if a virtual device using the same VID/PID could be confused.
    let mut found = false;
    for c in list
        .collections()
        .filter(|c| c.vendor_id == vid && c.product_id == pid && c.usage_page == 1 && matches!(c.usage, 4 | 5))
    {
        if !gamepad::physical(&c.path) {
            return None;
        }
        found = true;
    }
    if !found {
        return None;
    }
    let buttons = u8::try_from(pad.ButtonCount().ok()?).ok()?;
    let axes = u8::try_from(pad.AxisCount().ok()?).ok()?;
    let hats = u8::try_from(pad.SwitchCount().ok()?).ok()?;
    if buttons as usize > BUTTONS
        || axes as usize > AXES
        || hats as usize > HATS
        || (buttons == 0 && axes == 0 && hats == 0)
    {
        return None;
    }
    let identity = pad.NonRoamableId().ok()?.to_string();
    if identity.is_empty() {
        return None;
    }
    let key = trusted::digest(format!("{vid}:{pid}:{identity}:{buttons}:{axes}:{hats}").as_bytes())[..32].to_owned();
    let label = pad.DisplayName().ok().map(|s| s.to_string()).unwrap_or_default();
    let label: String = label
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '"'))
        .take(36)
        .collect();
    let name = format!("{} · {vid:04X}:{pid:04X} · {}", label.trim(), &key[..4]);
    Some((
        Device {
            key,
            name,
            buttons,
            axes,
            hats,
        },
        pad,
    ))
}

pub struct Source {
    pub layout: Layout,
    slots: Vec<Slot>,
    pub reading: Reading,
    _apartment: WindowsInput,
}

impl Source {
    pub fn new(layout: Layout) -> Result<Self, State> {
        Ok(Self {
            layout,
            slots: vec![],
            reading: Reading::default(),
            _apartment: WindowsInput::new()?,
        })
    }
    pub fn scan(&mut self) -> Result<bool, State> {
        let list = HidList::all().map_err(|_| State::Unknown)?;
        let devices = RawGameController::RawGameControllers().map_err(|_| State::Unknown)?;
        let mut slots: Vec<_> = devices.into_iter().filter_map(|pad| describe(pad, &list)).collect();
        slots.sort_by(|(a, _), (b, _)| a.key.cmp(&b.key));
        let mut unique = Vec::new();
        for group in slots.chunk_by(|(a, _), (b, _)| a.key == b.key) {
            if group.len() == 1 && unique.len() < DEVICES {
                unique.push(group[0].clone())
            }
        }
        self.slots = unique;
        self.reading = Reading {
            devices: self.slots.iter().map(|(d, _)| d.clone()).collect(),
            ..Default::default()
        };
        if self.slots.iter().any(|(d, _)| self.layout.compatible(d)) {
            self.reading.selected.clone_from(&self.layout.device);
            Ok(true)
        } else {
            Ok(false)
        }
    }
    pub fn connected(&self) -> bool {
        !self.reading.selected.is_empty()
    }
    pub fn read(&mut self) -> Option<Frame> {
        let (device, pad) = self.slots.iter().find(|(d, _)| self.layout.compatible(d))?;
        let mut buttons = [false; BUTTONS];
        let mut hats = [GameControllerSwitchPosition::Center; HATS];
        let mut axes = [0.; AXES];
        let buttons = &mut buttons[..device.buttons as usize];
        let axes = &mut axes[..device.axes as usize];
        let hats = &mut hats[..device.hats as usize];
        pad.GetCurrentReading(buttons, hats, axes).ok()?;
        let frame = translate(&self.layout, buttons, axes, hats)?;
        if !self.layout.output {
            let r = &mut self.reading;
            r.pressed.clear();
            r.pressed.extend(
                buttons
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| **b)
                    .map(|(i, _)| (i + 1) as u8),
            );
            r.axes.clear();
            r.axes.extend(axes.iter().map(|v| (*v * 100.).round() as u16));
            r.hats.clear();
            r.hats.extend(hats.iter().map(|h| h.0 as u8));
        }
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translated_joystick_supports_inversion_diagonals_and_digital_triggers() {
        let mut map = Layout {
            axes: [1, -2, 3, 4, 5, 0],
            triggers: [0, 3],
            hat: 1,
            ..Default::default()
        };
        map.buttons[2] = 1;
        map.buttons[1] = 2;
        let f = translate(
            &map,
            &[true, false, true],
            &[1., 0., 0.5, 0., 0.5],
            &[GameControllerSwitchPosition::DownLeft],
        )
        .unwrap();
        assert_eq!(f.buttons, 4 | (6 << 6));
        assert_eq!(f.axes, [32767, 32767, 0, -32767, 16384, 32767]);
        assert!(translate(&map, &[], &[0., f64::NAN], &[]).is_none());
        assert!(translate(&map, &[], &[0.], &[]).is_none());
        assert_eq!(
            translate(&Layout::default(), &[true], &[1.], &[]),
            Some(Frame::default())
        );
    }
}
