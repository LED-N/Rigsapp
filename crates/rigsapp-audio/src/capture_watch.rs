//! Notices a microphone that has stopped sending: pure logic, so that it is tested without one.

use std::time::Duration;

/// Notices a microphone that sends nothing while the output goes on. A microphone always
/// sends packets, silent ones included: without any, it hangs (seen with a Yeti after a
/// replug), or its driver does.
#[derive(Debug, Default)]
pub(crate) struct CaptureWatch {
    /// How long the output has run since the last packet.
    quiet: Duration,
    last_tick: Duration,
    heard: bool,
}

impl CaptureWatch {
    /// A microphone that was sending is silent after this long without a packet.
    const SILENT: Duration = Duration::from_secs(2);
    /// Before its first packet, it gets longer: a Bluetooth headset first opens its voice link.
    const SILENT_AT_START: Duration = Duration::from_secs(5);
    /// The most one tick counts for: time the PC spent asleep is not the microphone's.
    const LONGEST_STEP: Duration = Duration::from_millis(100);

    pub(crate) fn packet(&mut self) {
        self.quiet = Duration::ZERO;
        self.heard = true;
    }

    /// The output took audio, `now` after the start: for how long the microphone has been
    /// silent, once that is too long.
    pub(crate) fn tick(&mut self, now: Duration) -> Option<Duration> {
        self.quiet += now.saturating_sub(self.last_tick).min(Self::LONGEST_STEP);
        self.last_tick = now;
        let limit = if self.heard {
            Self::SILENT
        } else {
            Self::SILENT_AT_START
        };
        (self.quiet >= limit).then_some(limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The output takes audio every 10 ms.
    fn ticks(watch: &mut CaptureWatch, from_ms: u64, to_ms: u64) -> Option<u64> {
        (from_ms / 10 + 1..=to_ms / 10)
            .map(|tick| tick * 10)
            .find(|&now| watch.tick(Duration::from_millis(now)).is_some())
    }

    #[test]
    fn a_microphone_that_stops_is_noticed_after_two_seconds() {
        let mut watch = CaptureWatch::default();
        watch.packet();
        assert_eq!(ticks(&mut watch, 0, 1_500), None);
        watch.packet();
        assert_eq!(ticks(&mut watch, 1_500, 10_000), Some(3_500));
    }

    #[test]
    fn its_first_packet_may_take_longer() {
        let mut watch = CaptureWatch::default();
        assert_eq!(ticks(&mut watch, 0, 10_000), Some(5_000));
    }

    #[test]
    fn the_pc_asleep_is_not_a_silent_microphone() {
        let mut watch = CaptureWatch::default();
        watch.packet();
        assert_eq!(ticks(&mut watch, 0, 1_000), None);
        // Three hours later, the output wakes up a moment before the microphone.
        let back = 3 * 3_600_000;
        assert!(watch.tick(Duration::from_millis(back)).is_none());
        assert_eq!(ticks(&mut watch, back, back + 500), None);
    }
}
