//! Where the buttons of each controller are on its own drawing, and where the lines that leave
//! them lead: for the controllers page. No I/O.

use crate::{AppWindow, DrawnModel, PadArt, PadLabel, PadPlan, PadZone, drawings};
use slint::{ComponentHandle, Model as _, ModelRc};

type At = (i16, i16);

/// A drawing seen from the front, in its own units.
struct Places {
    id: &'static str,
    /// The left and the right button on its edge; the triggers stand above them.
    edges: [At; 2],
    /// The middle of the directional pad, and how far its ways are.
    ways: (i16, i16, i16),
    sticks: [At; 2],
    /// The top, right, bottom and left buttons, and how wide they are.
    faces: [At; 4],
    wide: i16,
    /// Left, right and middle: "View", "Menu" and the maker's own; (0, 0): not drawn.
    small: [At; 3],
    /// Its touchpad, width and height; (0, 0, 0, 0): none.
    pad: (i16, i16, i16, i16),
    microphone: At,
    quick: At,
    paddles: [At; 2],
}

const NONE: At = (0, 0);
const NO_PAD: (i16, i16, i16, i16) = (0, 0, 0, 0);

macro_rules! places {
    ($($id:literal $edges:expr, $ways:expr, $sticks:expr, $faces:expr, $wide:expr, $small:expr $(, $field:ident: $value:expr)*;)*) => {
        &[$(Places { $($field: $value,)* ..Places {
            id: $id, edges: $edges, ways: $ways, sticks: $sticks, faces: $faces, wide: $wide, small: $small,
            pad: NO_PAD, microphone: NONE, quick: NONE, paddles: [NONE; 2],
        } },)*]
    };
}

/// Those whose buttons are where a controller has them; the others show on the drawing of any.
#[rustfmt::skip]
const DRAWN: &[Places] = places! {
    "advantage" [(130, 12), (440, 12)], (208, 189, 48), [(138, 99), (355, 180)], [(432, 72), (471, 109), (433, 145), (393, 107)], 39, [(241, 101), (323, 101), (283, 55)];
    "any-gamepad" [(77, 22), (222, 22)], (67, 77, 20), [(108, 118), (192, 118)], [(233, 56), (254, 77), (233, 98), (212, 77)], 18, [(101, 45), (198, 45), (150, 95)], pad: (150, 58, 76, 40);
    "apex5" [(135, 18), (436, 18)], (207, 195, 56), [(133, 95), (358, 188)], [(434, 70), (474, 109), (435, 146), (396, 107)], 41, [(212, 47), (358, 47), (284, 45)];
    "controller26" [(115, 15), (432, 15)], (105, 85, 42), [(195, 128), (353, 128)], [(442, 56), (474, 88), (442, 119), (410, 88)], 35, [(175, 47), (370, 47), (273, 85)], quick: (273, 230);
    "direwolf4" [(135, 18), (420, 18)], (199, 174, 52), [(114, 80), (326, 165)], [(407, 58), (444, 94), (405, 128), (368, 91)], 41, [(215, 77), (310, 77), (263, 42)];
    "dualsense" [(110, 10), (472, 10)], (110, 111, 48), [(198, 191), (384, 191)], [(472, 68), (515, 111), (472, 154), (429, 111)], 38, [(155, 47), (427, 47), (291, 186)], pad: (291, 66, 216, 108), microphone: (291, 247);
    "dualsenseedge" [(105, 10), (433, 10)], (103, 89, 46), [(185, 158), (355, 158)], [(438, 50), (477, 90), (438, 129), (399, 90)], 36, [(157, 25), (383, 25), (270, 155)], pad: (270, 60, 196, 92), microphone: (270, 196), paddles: [(130, 226), (410, 226)];
    "dualshock4" [(140, 12), (488, 12)], (133, 108, 46), [(223, 192), (410, 192)], [(497, 67), (540, 110), (497, 153), (454, 110)], 41, [(196, 50), (434, 50), (316, 190)], pad: (316, 75, 190, 100);
    "elite2" [(135, 12), (440, 12)], (207, 207, 50), [(136, 110), (362, 199)], [(436, 72), (476, 111), (436, 150), (396, 111)], 40, [(243, 110), (329, 110), (285, 50)];
    "espro" [(125, 15), (445, 15)], (210, 200, 50), [(137, 105), (362, 190)], [(432, 69), (471, 108), (433, 144), (392, 106)], 42, [(222, 58), (345, 58), (284, 58)];
    "fusionpro4" [(115, 75), (370, 75)], (173, 218, 42), [(117, 138), (304, 211)], [(370, 117), (403, 150), (371, 180), (336, 148)], 36, [(204, 141), (275, 141), (240, 103)];
    "g5pro" [(145, 22), (395, 22)], (205, 196, 40), [(146, 110), (332, 196)], [(393, 78), (427, 110), (394, 142), (361, 110)], 37, [(202, 87), (314, 87), (259, 103)];
    "g7he" [(100, 120), (308, 120)], (148, 231, 36), [(97, 170), (257, 226)], [(309, 146), (337, 171), (309, 196), (281, 171)], 29, [(155, 141), (253, 141), (204, 151)];
    "g7pro" [(95, 10), (290, 10)], (145, 120, 34), [(95, 52), (246, 105)], [(297, 39), (324, 63), (297, 87), (270, 63)], 27, [(149, 32), (243, 32), (196, 40)];
    "g7se" [(100, 118), (312, 118)], (149, 240, 36), [(98, 173), (264, 235)], [(316, 148), (345, 175), (316, 202), (287, 175)], 29, [(158, 141), (256, 141), (207, 151)];
    "gc20v2" [(120, 15), (440, 15)], (195, 180, 48), [(120, 90), (353, 181)], [(434, 51), (476, 91), (434, 134), (393, 91)], 40, [(221, 76), (334, 76), (277, 87)];
    "gc30v2" [(120, 15), (440, 15)], (195, 180, 48), [(120, 90), (353, 181)], [(434, 51), (476, 91), (434, 134), (393, 91)], 40, [(221, 76), (334, 76), (277, 87)];
    "instinctpro" [(125, 15), (425, 15)], (201, 197, 46), [(130, 105), (351, 193)], [(418, 72), (457, 110), (420, 146), (382, 108)], 43, [(233, 107), (316, 107), (275, 50)];
    "joycon" [(90, 12), (360, 12)], (103, 230, 50), [(74, 113), (338, 237)], [(375, 86), (411, 125), (375, 164), (340, 125)], 36, [(137, 60), (314, 60), (333, 320)];
    "m6hd" [(30, 5), (365, 5)], (52, 78, 20), [(33, 40), (342, 78)], [(360, 28), (373, 41), (360, 53), (348, 41)], 14, [(63, 23), (333, 23), NONE];
    "nemesispro" [(115, 14), (420, 14)], (194, 173, 44), [(131, 98), (340, 167)], [(400, 66), (436, 102), (403, 133), (367, 99)], 34, [(213, 62), (320, 62), (265, 62)];
    "nova2lite" [(145, 12), (445, 12)], (220, 161, 52), [(138, 74), (370, 143)], [(451, 58), (490, 91), (451, 124), (412, 91)], 43, [(237, 46), (354, 46), (295, 31)];
    "octapro" [(150, 15), (388, 83)], (83, 70, 32), [(115, 127), (227, 180)], [(332, 97), (353, 145), (303, 174), (284, 128)], 40, [(152, 27), (320, 43), (200, 121)], pad: (230, 57, 160, 70);
    "probfg" [(135, 15), (480, 15)], (133, 115, 60), [(218, 217), (402, 217)], [(485, 77), (526, 119), (485, 161), (444, 119)], 43, [(175, 22), (446, 22), (311, 50)];
    "raijuv3pro" [(140, 14), (478, 14)], (130, 115, 52), [(215, 204), (397, 204)], [(484, 81), (522, 119), (484, 157), (446, 119)], 40, [(177, 50), (437, 50), (307, 168)], pad: (307, 65, 190, 96);
    "rainbow2" [(130, 20), (455, 20)], (210, 195, 56), [(130, 85), (373, 172)], [(447, 60), (486, 100), (450, 137), (409, 97)], 42, [(247, 97), (338, 97), (293, 45)];
    "realmz" [(130, 15), (475, 15)], (228, 212, 50), [(153, 115), (380, 207)], [(454, 81), (495, 120), (454, 161), (414, 120)], 52, [(254, 40), (352, 40), (303, 62)];
    "revolutionx" [(115, 12), (455, 12)], (186, 207, 52), [(104, 108), (377, 205)], [(461, 77), (501, 117), (462, 156), (422, 117)], 47, [(176, 56), (389, 56), (283, 140)];
    "stealthultra2" [(130, 18), (475, 18)], (198, 217, 52), [(121, 121), (419, 217)], [(495, 80), (536, 122), (495, 164), (454, 122)], 43, [(173, 60), (441, 60), (307, 207)];
    "switch2pro" [(130, 14), (425, 14)], (200, 200, 50), [(129, 121), (349, 200)], [(426, 76), (471, 121), (426, 166), (381, 121)], 45, [(213, 77), (348, 77), (314, 120)];
    "ultimate2" [(115, 18), (425, 18)], (190, 183, 54), [(106, 95), (347, 183)], [(431, 56), (470, 96), (431, 136), (392, 96)], 40, [(197, 47), (340, 47), (270, 47)];
    "ultimate2c" [(125, 18), (445, 18)], (206, 200, 54), [(120, 111), (364, 203)], [(449, 70), (490, 111), (449, 152), (408, 111)], 40, [(208, 60), (360, 60), (284, 60)];
    "v2" [(110, 28), (437, 28)], (199, 192, 46), [(111, 98), (346, 178)], [(436, 87), (471, 123), (437, 155), (402, 119)], 39, [NONE, NONE, NONE];
    "vader5pro" [(130, 15), (445, 15)], (210, 167, 54), [(138, 68), (362, 149)], [(433, 56), (473, 94), (435, 124), (396, 89)], 39, [(239, 78), (335, 78), (287, 42)];
    "vader5s" [(130, 15), (445, 15)], (210, 167, 54), [(140, 70), (354, 147)], [(427, 56), (466, 94), (429, 124), (390, 89)], 39, [(237, 80), (332, 80), (285, 42)];
    "valorpro" [(110, 14), (430, 14)], (191, 173, 44), [(131, 98), (339, 168)], [(405, 65), (439, 99), (405, 133), (370, 99)], 37, [(210, 61), (318, 61), (265, 61)];
    "victrixbfg" [(140, 15), (475, 15)], (218, 215, 52), [(130, 116), (401, 219)], [(483, 77), (525, 119), (483, 161), (441, 119)], 42, [(257, 20), (362, 20), (309, 60)];
    "wireless" [(130, 12), (440, 12)], (210, 201, 48), [(141, 109), (361, 195)], [(432, 73), (470, 111), (432, 149), (393, 111)], 41, [(243, 109), (326, 109), (285, 52)];
    "wolverinev3pro" [(130, 22), (462, 22)], (209, 226, 52), [(131, 135), (383, 228)], [(460, 96), (500, 136), (460, 176), (420, 136)], 42, [(240, 100), (352, 100), (296, 52)];
    "wolverinev4pro" [(130, 22), (462, 22)], (209, 226, 52), [(131, 135), (383, 228)], [(460, 96), (500, 136), (460, 176), (420, 136)], 42, [(240, 100), (352, 100), (296, 52)];
    "wolverinev4te" [(110, 145), (302, 145)], (147, 283, 36), [(95, 223), (265, 285)], [(317, 196), (343, 223), (317, 250), (290, 223)], 28, [(168, 199), (243, 199), (206, 167)];
    "x05" [(150, 18), (446, 18)], (219, 200, 54), [(136, 117), (376, 200)], [(456, 81), (495, 120), (456, 159), (417, 120)], 43, [(258, 100), (336, 100), (297, 42)];
    "x20" [(110, 28), (375, 28)], (140, 130, 44), [(120, 50), (252, 115)], [(344, 42), (368, 72), (324, 98), (303, 68)], 32, [(194, 68), (255, 68), (215, 86)];
};

/// Those whose buttons are the cross, the circle, the square and the triangle.
const SHAPES: [&str; 5] = ["dualsense", "dualsenseedge", "dualshock4", "octapro", "raijuv3pro"];

/// What the trigger of a drawing 582 units wide looks like, its edge button at (110, 10).
const TRIGGER: &str = "M82 -8C80 -44 90 -74 112 -77L146 -80C160 -81 165 -68 162 -50L154 -14Z";
const TRIGGER_SHINE: &str = "M96 -40C98 -58 104 -66 116 -67L144 -69";

fn of(id: &str) -> &'static Places {
    let find = |id: &str| DRAWN.iter().find(|places| places.id == id);
    find(id)
        .or_else(|| find("any-gamepad"))
        .unwrap_or_else(|| unreachable!("the drawing of any controller is in the table"))
}

/// Whether the buttons under it show on the drawing of this id.
pub fn shows_under(id: &str) -> bool {
    of(id).paddles[0] != NONE
}

/// The zones of a drawing, by the numbers of `PLACES` (view/pad_settings.rs), then 19: the
/// touchpad, 20: the microphone button, 21: the quick menu.
fn zones(places: &Places, width: f32) -> Vec<PadZone> {
    let unit = width / 582.0;
    let mut zones = Vec::new();
    let mut add = |id: i32, at: At, (w, h): (f32, f32), up: bool| {
        if at != NONE {
            let (x, y) = (f32::from(at.0), f32::from(at.1));
            zones.push(PadZone { id, x, y, w, h, up });
        }
    };
    let trigger = |at: At, side: f32| (at.0 + (8.0 * side * unit) as i16, at.1 - (54.0 * unit) as i16);
    let edge = (84.0 * unit, 30.0 * unit);
    let pull = (82.0 * unit, 70.0 * unit);
    add(0, trigger(places.edges[0], 1.0), pull, true);
    add(7, trigger(places.edges[1], -1.0), pull, true);
    add(1, places.edges[0], edge, true);
    add(8, places.edges[1], edge, true);
    let (x, y, far) = places.ways;
    let way = f32::from(far);
    let out = far * 2 / 3;
    for (id, at, up) in [
        (2, (x, y - out), true),
        (3, (x, y + out), false),
        (4, (x - out, y), false),
        (5, (x + out, y), true),
    ] {
        add(id, at, (way * 0.68, way * 0.68), up);
    }
    let stick = f32::from(places.wide) * 2.0;
    add(6, places.sticks[0], (stick, stick), false);
    add(13, places.sticks[1], (stick, stick), false);
    let face = f32::from(places.wide);
    for (id, at, up) in [
        (9, places.faces[0], true),
        (10, places.faces[1], true),
        (11, places.faces[2], false),
        (12, places.faces[3], false),
    ] {
        add(id, at, (face, face), up);
    }
    let small = face * 0.7;
    add(14, places.small[0], (small, small), true);
    add(15, places.small[1], (small, small), true);
    add(16, places.small[2], (face, face), true);
    let (x, y, w, h) = places.pad;
    add(19, (x, y), (f32::from(w), f32::from(h)), true);
    add(20, places.microphone, (small, small * 0.7), false);
    add(21, places.quick, (face, small), false);
    add(17, places.paddles[0], (face * 1.2, face), false);
    add(18, places.paddles[1], (face * 1.2, face), false);
    zones
}

fn plan(id: &str) -> PadPlan {
    let places = of(id);
    let Some(drawn) = drawings::of(places.id) else {
        return PadPlan::default();
    };
    let edge = |at: At| (f32::from(at.0), f32::from(at.1));
    let ((left, top), (right, other)) = (edge(places.edges[0]), edge(places.edges[1]));
    // The strips of light beside the touchpad: what the controller's own colour lights.
    let strips = drawn.parts().iter().filter(|part| part.colour == 0x2F_7C_F4);
    PadPlan {
        model: DrawnModel {
            id: drawn.id.into(),
            units: drawn.width,
            tall: drawn.height,
        },
        zones: ModelRc::new(slint::VecModel::from(zones(places, drawn.width))),
        left,
        top,
        right,
        right_top: other,
        bar: strips.map(|part| part.path.as_str()).collect::<String>().into(),
        any: places.id == "any-gamepad",
        sony: SHAPES.contains(&places.id),
    }
}

/// The lines that leave the buttons shown, and their labels above and below a drawing: from the
/// left to the right, never one over another. In the units of the drawing.
fn labels(id: &str, shown: &[bool]) -> Vec<PadLabel> {
    let places = of(id);
    let width = drawings::of(places.id).map_or(300.0, |model| model.width);
    let zones = zones(places, width);
    let unit = width / 582.0;
    let mut labels = Vec::new();
    for up in [true, false] {
        let mut side: Vec<&PadZone> = zones
            .iter()
            .filter(|zone| zone.up == up && usize::try_from(zone.id).is_ok_and(|id| shown.get(id) == Some(&true)))
            .collect();
        side.sort_by(|one, other| one.x.total_cmp(&other.x));
        if side.is_empty() {
            continue;
        }
        let gap = 10.0 * unit;
        let wide = (146.0 * unit).min(width / side.len() as f32 - gap);
        let mut lefts = Vec::with_capacity(side.len());
        let mut last = -wide - gap;
        for zone in &side {
            last = (zone.x - 22.0 * unit).max(last + wide + gap).max(0.0);
            lefts.push(last);
        }
        let mut most = width + gap;
        for left in lefts.iter_mut().rev() {
            *left = left.min(most - wide - gap);
            most = *left;
        }
        for (zone, left) in side.into_iter().zip(lefts) {
            let edge = if zone.id == 19 { 30.0 * unit } else { 12.0 * unit };
            labels.push(PadLabel {
                id: zone.id,
                x: zone.x,
                y: if up { zone.y - edge } else { zone.y + edge },
                left,
                wide,
                up,
            });
        }
    }
    labels
}

/// How hard a trigger is to press all along its way, `w` wide and `h` high: a path. The effects
/// are those of `rigsapp_hid::controllers` (`trigger-effect`).
fn force(effect: i32, start: f32, strength: f32, width: f32, height: f32) -> String {
    let (start, strong) = (start.clamp(0.0, 1.0) * 0.8, 0.15 + strength.clamp(0.0, 1.0) * 0.85);
    let at = |u: f32| match effect {
        0 => 0.05 + 0.1 * u,
        1 if u >= start => 0.06 + strong * ((u - start) * 9.0).min(1.0),
        2 if u >= start => 0.1 + strong * (0.5 + 0.5 * (u * 58.0).sin().signum()),
        3 if u >= start && u < start + 0.22 => 0.05 + strong * (u - start) / 0.22,
        4 if u >= start => 0.06 + strong * ((u - start) * 30.0).min(1.0),
        5 if u >= start => 0.1 + strong * (0.5 + 0.5 * (u * 70.0).sin()) * 0.7,
        _ => 0.05,
    };
    let steps = 120;
    let mut path = String::new();
    for step in 0..=steps {
        let u = step as f32 / steps as f32;
        let letter = if step == 0 { 'M' } else { 'L' };
        path.push_str(&format!(
            "{letter}{:.1} {:.1}",
            u * width,
            height - at(u).min(1.0) * height
        ));
    }
    path
}

pub fn connect(window: &AppWindow) {
    let art = window.global::<PadArt>();
    art.set_trigger(TRIGGER.into());
    art.set_shine(TRIGGER_SHINE.into());
    art.on_plan(|id| plan(&id));
    art.on_labels(|id, shown| {
        let shown: Vec<bool> = shown.iter().collect();
        ModelRc::new(slint::VecModel::from(labels(&id, &shown)))
    });
    art.on_force(|effect, start, strength, width, height| force(effect, start, strength, width, height).into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_button_is_on_its_drawing() {
        for places in DRAWN {
            let model = drawings::of(places.id).expect(places.id);
            assert_eq!(model.kind, "gamepad", "{}", places.id);
            let zones = zones(places, model.width);
            for zone in &zones {
                assert!((0.0..=model.width).contains(&zone.x), "{} of {}", zone.id, places.id);
                // The triggers stand above it.
                assert!(zone.y < model.height && (zone.y >= 0.0 || [0, 7].contains(&zone.id)));
            }
            // None under another.
            for (one, other) in zones.iter().zip(zones.iter().skip(1)) {
                assert!((one.x, one.y) != (other.x, other.y), "{} of {}", one.id, places.id);
            }
        }
    }

    #[test]
    fn no_label_covers_another() {
        for places in DRAWN {
            let width = drawings::of(places.id).unwrap().width;
            let labels = labels(places.id, &[true; 22]);
            for pair in labels.windows(2).filter(|pair| pair[0].up == pair[1].up) {
                assert!(pair[0].left + pair[0].wide <= pair[1].left + 0.1, "{}", places.id);
            }
            assert!(
                labels
                    .iter()
                    .all(|label| label.left >= -0.1 && label.left + label.wide <= width + 0.1)
            );
        }
    }

    #[test]
    fn a_trigger_is_as_hard_as_it_is_told() {
        let height = |path: &str| -> f32 {
            let last = path.rsplit(' ').next().unwrap();
            last.parse().unwrap()
        };
        assert!(height(&force(1, 0.2, 1.0, 100.0, 50.0)) < height(&force(1, 0.2, 0.2, 100.0, 50.0)));
        assert!(height(&force(3, 0.2, 1.0, 100.0, 50.0)) > 45.0);
    }
}
