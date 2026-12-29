//! Test doubles of a device, for unit tests: protocol code runs without any hardware.
//!
//! - [`FakeTransport`] follows a script: a list of expected requests, each with the replies
//!   the "device" sends back. Writing anything else than the next expected request fails the
//!   test.
//! - [`SimulatedMouse`] answers from its own state, as a G502 HERO does: for the layers above
//!   the protocol (Rigsapp's devices, the service), whose tests would otherwise script hundreds
//!   of requests.
//! - [`SimulatedKeyboard`] does the same as a K70 LUX RGB, [`SimulatedApex`] as an Apex Pro TKL
//!   Gen 3, [`SimulatedStreak`] as a Fnatic miniSTREAK, [`SimulatedHeadset`] as a HyperX Cloud
//!   Alpha Wireless, [`SimulatedX3Pro`] as an Attack Shark X3 Pro.
//! - [`SimulatedLogitech`] is a Logitech device without onboard profiles, [`SimulatedCenturion`]
//!   one of its recent headsets, [`SimulatedBragi`] a recent Corsair device, [`SimulatedCompx`] a mouse of a small maker,
//!   [`SimulatedRival`] and [`SimulatedArctis`] a SteelSeries mouse and headset, [`SimulatedWooting`] and [`SimulatedKeychron`] keyboards that keep their settings.
//! - [`SimulatedCloud`] is any other wireless HyperX headset.
//!
//! Compiled for this crate's tests, and for the crates that enable the `fake` feature in their
//! `[dev-dependencies]` (never in a program).

mod apex;
mod apex_other;
mod arctis;
mod bragi;
mod centurion;
mod cloud;
mod haste;
mod headset;
mod kept_keyboard;
mod keyboard;
mod lamps;
mod logitech;
mod mouse;
mod razer;
mod rival;
mod rongyuan;
mod small_mouse;
mod streak;

pub use apex::{SharedApex, SimulatedApex};
pub use apex_other::SimulatedApexOther;
pub use arctis::SimulatedArctis;
pub use bragi::{SimulatedBragi, SimulatedPlace};
pub use centurion::SimulatedCenturion;
pub use cloud::{CloudState, SimulatedCloud};
pub use haste::{HasteState, SimulatedHaste};
pub use headset::SimulatedHeadset;
pub use kept_keyboard::{SimulatedKeychron, SimulatedWooting};
pub use keyboard::SimulatedKeyboard;
pub use lamps::{LampsState, SimulatedLamps};
pub use logitech::{SimulatedControl, SimulatedLogitech};
pub use mouse::{G502_BACKUP, SimulatedMouse, SimulatedZone, superstrike_profile};
pub use razer::{SimulatedBlackShark, SimulatedRazer};
pub use rival::SimulatedRival;
pub use rongyuan::SimulatedX3Pro;
pub use small_mouse::{Answering, CompxState, SimulatedCompx};
pub use streak::SimulatedStreak;

use std::collections::VecDeque;
use std::time::Duration;

use crate::logitech_hidpp20::SOFTWARE_ID;
use crate::transport::{Transport, TransportError};

/// HID++ device index used by the test reports (device plugged directly).
pub const DEVICE: u8 = 0xFF;

/// Function byte of one of Rigsapp's requests: function in the high nibble, our software ID.
pub const fn fsw(function: u8) -> u8 {
    (function << 4) | SOFTWARE_ID
}

/// Raw HID++ long report (0x11), parameters zero-padded to 16 bytes.
pub fn long(feature_index: u8, function_and_sw_id: u8, params: &[u8]) -> Vec<u8> {
    long_at(DEVICE, feature_index, function_and_sw_id, params)
}

/// Raw HID++ short report (0x10), parameters zero-padded to 3 bytes.
pub fn short(feature_index: u8, function_and_sw_id: u8, params: &[u8]) -> Vec<u8> {
    short_at(DEVICE, feature_index, function_and_sw_id, params)
}

/// [`long`] for another device index (a device paired to a receiver).
pub fn long_at(device_index: u8, feature_index: u8, function_and_sw_id: u8, params: &[u8]) -> Vec<u8> {
    report(0x11, 20, device_index, feature_index, function_and_sw_id, params)
}

/// [`short`] for another device index (a receiver's own HID++ 1.0 replies).
pub fn short_at(device_index: u8, feature_index: u8, function_and_sw_id: u8, params: &[u8]) -> Vec<u8> {
    report(0x10, 7, device_index, feature_index, function_and_sw_id, params)
}

fn report(
    report_id: u8,
    len: usize,
    device_index: u8,
    feature_index: u8,
    function_and_sw_id: u8,
    params: &[u8],
) -> Vec<u8> {
    let mut report = vec![report_id, device_index, feature_index, function_and_sw_id];
    report.extend_from_slice(params);
    assert!(report.len() <= len, "too many parameters for this report");
    report.resize(len, 0);
    report
}

pub struct FakeTransport {
    /// IDs of the output reports the fake device accepts.
    output_report_ids: Vec<u8>,
    script: VecDeque<(Vec<u8>, Vec<Vec<u8>>)>,
    inbox: VecDeque<Vec<u8>>,
    /// Every report written, in order.
    pub written: Vec<Vec<u8>>,
    /// Every feature report sent, in order.
    pub features: Vec<Vec<u8>>,
    /// Every output report sent through the control channel, in order.
    pub controls: Vec<Vec<u8>>,
    /// Output reports are never taken: their time runs out.
    hangs_output: bool,
    /// Output reports fail, as Windows answers for a device that takes feature reports only.
    refuses_output: bool,
    /// Takes anything, without a script: `written` and `features` say what came.
    records: bool,
}

impl Default for FakeTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeTransport {
    /// A device with both the short and the long HID++ collections.
    pub fn new() -> Self {
        Self::with_output_reports(&[0x10, 0x11])
    }

    /// A device that accepts output reports with these IDs (0x00: a collection without report IDs).
    pub fn with_output_reports(output_report_ids: &[u8]) -> Self {
        Self {
            output_report_ids: output_report_ids.to_vec(),
            script: VecDeque::new(),
            inbox: VecDeque::new(),
            written: Vec::new(),
            features: Vec::new(),
            controls: Vec::new(),
            hangs_output: false,
            refuses_output: false,
            records: false,
        }
    }

    /// A device that takes anything and never answers.
    pub fn recording(output_report_ids: &[u8]) -> Self {
        Self {
            records: true,
            ..Self::with_output_reports(output_report_ids)
        }
    }

    /// Makes output reports fail: requests must then go as feature reports.
    pub fn refusing_output_reports(mut self) -> Self {
        self.refuses_output = true;
        self
    }

    /// Makes output reports time out: requests must then go through the control channel.
    pub fn hanging_output_reports(mut self) -> Self {
        self.hangs_output = true;
        self
    }

    /// Checks `report` against the next expected request, and makes its replies available.
    fn run_script(&mut self, report: &[u8]) {
        if self.records {
            return;
        }
        let (expected, replies) = self
            .script
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected request {report:02X?}"));
        assert_eq!(report, expected.as_slice(), "request differs from the script");
        self.inbox.extend(replies);
    }

    /// A device that only has the short HID++ collection.
    pub fn short_only() -> Self {
        Self::with_output_reports(&[0x10])
    }

    /// Expects `request` as the next write, then makes `replies` available to reads.
    pub fn expect(&mut self, request: Vec<u8>, replies: Vec<Vec<u8>>) -> &mut Self {
        self.script.push_back((request, replies));
        self
    }

    /// Expects a long request and answers it with a single long reply.
    pub fn expect_call(&mut self, feature_index: u8, function: u8, params: &[u8], reply: &[u8]) -> &mut Self {
        self.expect(
            long(feature_index, fsw(function), params),
            vec![long(feature_index, fsw(function), reply)],
        )
    }

    /// Expects the Root lookup of `feature_id` and answers it with `index` (0 = unsupported).
    pub fn expect_feature_lookup(&mut self, feature_id: u16, index: u8) -> &mut Self {
        self.expect_call(0x00, 0, &feature_id.to_be_bytes(), &[index, 0x00, 0x01])
    }

    /// [`FakeTransport::expect_call`] for the device at `device_index`.
    pub fn expect_call_at(
        &mut self,
        device_index: u8,
        feature_index: u8,
        function: u8,
        params: &[u8],
        reply: &[u8],
    ) -> &mut Self {
        self.expect(
            long_at(device_index, feature_index, fsw(function), params),
            vec![long_at(device_index, feature_index, fsw(function), reply)],
        )
    }

    /// [`FakeTransport::expect_feature_lookup`] for the device at `device_index`.
    pub fn expect_feature_lookup_at(&mut self, device_index: u8, feature_id: u16, index: u8) -> &mut Self {
        self.expect_call_at(device_index, 0x00, 0, &feature_id.to_be_bytes(), &[index, 0x00, 0x01])
    }

    /// Queues a report that is already waiting before the next request is written.
    pub fn queue(&mut self, report: Vec<u8>) -> &mut Self {
        self.inbox.push_back(report);
        self
    }

    pub fn assert_script_done(&self) {
        assert!(
            self.script.is_empty(),
            "{} expected request(s) never sent",
            self.script.len()
        );
    }
}

impl Transport for FakeTransport {
    fn can_write(&self, report_id: u8) -> bool {
        self.output_report_ids.contains(&report_id)
    }

    fn write(&mut self, report: &[u8]) -> Result<(), TransportError> {
        if self.refuses_output {
            return Err(TransportError::Io(std::io::Error::other("Incorrect function.")));
        }
        if self.hangs_output {
            return Err(TransportError::Io(std::io::ErrorKind::TimedOut.into()));
        }
        self.written.push(report.to_vec());
        self.run_script(report);
        Ok(())
    }

    fn write_by_control(&mut self, report: &[u8]) -> Result<(), TransportError> {
        if self.refuses_output {
            return Err(TransportError::NoControlReports);
        }
        self.controls.push(report.to_vec());
        self.run_script(report);
        Ok(())
    }

    fn send_feature(&mut self, report: &[u8]) -> Result<(), TransportError> {
        self.features.push(report.to_vec());
        self.run_script(report);
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, TransportError> {
        // An empty inbox behaves like an expired timeout, without actually waiting.
        Ok(self.inbox.pop_front())
    }
}
