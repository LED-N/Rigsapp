//! A HyperX Pulsefire Haste, for tests: it keeps what it is told.

use super::Answering;

/// What stays after the connection is closed.
#[derive(Debug)]
pub struct HasteState {
    /// What it says of its DPI, whole.
    dpi: Vec<u8>,
    pub rate: Option<u8>,
    /// Its receiver answers, the mouse is elsewhere.
    pub is_away: bool,
}

pub type SimulatedHaste = Answering<HasteState>;

impl SimulatedHaste {
    /// 400, 800 and 1600 DPI, the second one in use; 72 %.
    pub fn new_mouse() -> Self {
        let mut dpi = vec![0; 64];
        dpi[..9].copy_from_slice(&[0x53, 0, 0, 0, 1, 0b111, 0, 0, 160]);
        for (step, hundreds) in [4, 8, 16, 32, 64].into_iter().enumerate() {
            dpi[12 + 2 * step] = hundreds;
        }
        dpi[37] = 2;
        let state = HasteState {
            dpi,
            rate: None,
            is_away: false,
        };
        Answering::new(state, says)
    }
}

fn says(state: &mut HasteState, report: &[u8]) -> Option<Vec<u8>> {
    let answer = |bytes: &[u8]| {
        let mut answer = bytes.to_vec();
        answer.resize(64, 0);
        Some(answer)
    };
    match report[1..] {
        [0x46, ..] => return answer(&[0x46, 0, 0, u8::from(!state.is_away)]),
        [0x51, ..] => return answer(&[0x51, 0, 0, 0, 72, 0]),
        [0x53, ..] => return answer(&state.dpi),
        [0xD0, 0, 0, 1, rate, ..] => state.rate = Some(rate),
        [0xD3, 0, 0, 1, step, ..] => state.dpi[4] = step,
        [0xD3, 1, 0, 1, mask, ..] => state.dpi[5] = mask,
        [0xD3, 2, step, 2, low, high, ..] => {
            let at = 12 + 2 * usize::from(step);
            state.dpi[at..at + 2].copy_from_slice(&[low, high]);
        }
        [0xD3, 5, 0, 1, height, ..] => state.dpi[37] = height,
        _ => panic!("never documented: {report:02X?}"),
    }
    None
}
