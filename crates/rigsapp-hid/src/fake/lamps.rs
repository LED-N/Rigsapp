//! A HyperX device with lights, for tests: it remembers the reports it was sent.

use super::Answering;

#[derive(Debug, Default)]
pub struct LampsState {
    pub sent: Vec<Vec<u8>>,
    /// It says that it took each report.
    pub answers: bool,
}

pub type SimulatedLamps = Answering<LampsState>;

impl SimulatedLamps {
    pub fn lamps(answers: bool) -> Self {
        let state = LampsState {
            answers,
            ..LampsState::default()
        };
        Answering::new(state, says)
    }
}

fn says(state: &mut LampsState, report: &[u8]) -> Option<Vec<u8>> {
    assert_eq!(report.len(), 65, "{report:02X?}");
    state.sent.push(report.to_vec());
    state.answers.then(|| {
        let mut answer = vec![0; 64];
        answer[14..16].copy_from_slice(&report[..2]);
        answer
    })
}
