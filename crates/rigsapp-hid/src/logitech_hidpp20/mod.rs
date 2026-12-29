//! Logitech HID++ 2.0 protocol (HID++ 4.x is wire-compatible and handled the same way).
//!
//! Layout of every request, reply and notification:
//!
//! ```text
//! byte 0    report ID: 0x10 short (7 bytes in total) or 0x11 long (20 bytes in total)
//! byte 1    device index: 0xFF for a device plugged directly
//! byte 2    feature index: position of the feature in this device's feature table
//! byte 3    function (high nibble) | software ID (low nibble)
//! byte 4..  parameters: 3 bytes (short) or 16 bytes (long)
//! ```
//!
//! Features have a stable 16-bit ID (0x2201 = Adjustable DPI) but are called through their
//! per-device index, which the Root feature (always at index 0) resolves.
//!
//! Protocol knowledge comes from public documentation, with libratbag, Solaar and
//! cvuchener/hidpp used as references; no code was copied from them.
//!
//! Each feature lives in its own file, as an extra `impl Hidpp20Device` block: Rust lets
//! the methods of one type be spread over several modules of the same crate.

mod adjustable_dpi;
mod analog_buttons;
mod battery;
mod color_led_effects;
mod controls;
mod device_information;
mod device_name;
mod discovery;
mod error;
mod extended_dpi;
mod extended_report_rate;
mod feature_names;
mod feature_set;
mod game_keys;
mod led_control;
mod live_lights;
mod older_key_lights;
pub mod onboard;
mod onboard_profiles;
pub mod options;
mod receiver;
mod report;
mod report_rate;
mod rgb_effects;
mod root;
mod survey;
mod thumb_wheel;

use std::collections::{HashMap, VecDeque};
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use crate::transport::Transport;
use report::Reply;

pub use adjustable_dpi::{DpiList, DpiSegment, SensorDpi};
pub use analog_buttons::AnalogLimits;
pub use battery::{
    BatteryLevel, BatteryReading, BatterySource, BatteryStatus, Charging, CoarseLevel, decode_battery,
    percent_from_millivolts,
};
pub use color_led_effects::{LedEffectsInfo, LedZoneEffectInfo, LedZoneInfo, ZoneLocation, effect_name};
pub use controls::{Control, ControlEvent};
pub use device_information::{FirmwareEntity, FirmwareType};
pub use device_name::DeviceType;
pub use discovery::{
    HIDPP_USAGE_LONG, HIDPP_USAGE_PAGE, HIDPP_USAGE_SHORT, HidppEndpoint, find_endpoints, is_hidpp, is_webcam,
};
pub use error::{Error, Hidpp10ErrorCode, Hidpp20ErrorCode};
pub use extended_dpi::{ExtendedDpi, ExtendedDpiCapabilities};
pub use feature_names::feature_name;
pub use feature_set::{FeatureEntry, FeatureFlags};
pub use game_keys::{GameKeyEvent, GameKeyFeatures, GameKeys};
pub use led_control::{IndicatorInfo, IndicatorKind};
pub use live_lights::{Direction, Light, LightKind, Lights, user_activity};
pub use onboard_profiles::{OnboardDescription, OnboardMode, ProfileRef, WriteOutcome};
pub use receiver::{
    FlagsChange, NOTIFICATION_BITS, NOTIFY_SOFTWARE_PRESENT, NOTIFY_WIRELESS, ReceiverNotice, receiver_notice,
};
pub use report::{Message, REPORT_ID_LONG, REPORT_ID_SHORT, ReportKind, SOFTWARE_ID};
pub use report_rate::{ReportIntervals, format_rate};
pub use root::ProtocolVersion;
pub use survey::{Found, FoundState, Slot, Survey};
pub use thumb_wheel::thumb_wheel_turn;

/// Stable IDs of the features Rigsapp uses.
pub mod feature {
    pub const ROOT: u16 = 0x0000;
    pub const FEATURE_SET: u16 = 0x0001;
    pub const DEVICE_INFORMATION: u16 = 0x0003;
    pub const DEVICE_NAME: u16 = 0x0005;
    pub const BATTERY_STATUS: u16 = 0x1000;
    pub const BATTERY_VOLTAGE: u16 = 0x1001;
    pub const UNIFIED_BATTERY: u16 = 0x1004;
    pub const ADC_MEASUREMENT: u16 = 0x1F20;
    pub const LED_CONTROL: u16 = 0x1300;
    pub const ADJUSTABLE_DPI: u16 = 0x2201;
    pub const ADJUSTABLE_REPORT_RATE: u16 = 0x8060;
    pub const COLOR_LED_EFFECTS: u16 = 0x8070;
    pub const ONBOARD_PROFILES: u16 = 0x8100;
    pub const EXTENDED_ADJUSTABLE_DPI: u16 = 0x2202;
    pub const EXTENDED_REPORT_RATE: u16 = 0x8061;
    pub const RGB_EFFECTS: u16 = 0x8071;
    pub const ANALOG_BUTTONS: u16 = 0x1B0C;
    pub const HI_RES_SCROLLING: u16 = 0x2120;
    pub const HI_RES_WHEEL: u16 = 0x2121;
    pub const SMART_SHIFT: u16 = 0x2110;
    pub const SMART_SHIFT_2: u16 = 0x2111;
    pub const THUMB_WHEEL: u16 = 0x2150;
    pub const POINTER_SPEED: u16 = 0x2205;
    pub const ANGLE_SNAPPING: u16 = 0x2230;
    pub const MODE_STATUS: u16 = 0x8090;
    pub const WIRELESS_STATUS: u16 = 0x1D4B;
    pub const HAPTIC: u16 = 0x19B0;
    pub const FORCE_SENSING_BUTTON: u16 = 0x19C0;
    pub const CONTROLS: u16 = 0x1B04;
    pub const FN_INVERSION: u16 = 0x40A0;
    pub const NEW_FN_INVERSION: u16 = 0x40A2;
    pub const HOST_FN_INVERSION: u16 = 0x40A3;
    pub const HOSTS_INFO: u16 = 0x1815;
    pub const CHANGE_HOST: u16 = 0x1814;
    pub const BACKLIGHT_2: u16 = 0x1982;
    pub const BACKLIGHT_3: u16 = 0x1983;
    pub const BRIGHTNESS_CONTROL: u16 = 0x8040;
    pub const DISABLE_KEYS: u16 = 0x4521;
    pub const GESTURES_2: u16 = 0x6501;
    /// Keys that say how far they are pressed.
    pub const ANALOG_KEYS: u16 = 0x1B08;
    pub const DUAL_PLATFORM: u16 = 0x4530;
    pub const MULTI_PLATFORM: u16 = 0x4531;
    pub const KEYBOARD_LAYOUT: u16 = 0x4540;
    pub const G_KEYS: u16 = 0x8010;
    pub const M_KEYS: u16 = 0x8020;
    pub const RECORD_KEY: u16 = 0x8030;
    pub const OLDER_PER_KEY_LIGHTING: u16 = 0x8080;
    pub const PER_KEY_LIGHTING: u16 = 0x8081;
    pub const SIDETONE: u16 = 0x8300;
    pub const EQUALIZER: u16 = 0x8310;
}

/// HID++ device index of a device plugged directly (cable or Bluetooth), not via a receiver.
/// A receiver answers there too, for itself (in HID++ 1.0).
pub const DEVICE_INDEX_CORDED: u8 = 0xFF;

/// Device indices of the devices paired to a receiver (Unifying, Lightspeed, Bolt).
pub const RECEIVER_SLOTS: RangeInclusive<u8> = 1..=6;

/// How long to wait for the reply to a request.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(1);

/// The Root feature always sits at index 0.
const ROOT_INDEX: u8 = 0x00;

/// Device notifications kept while nobody collects them; the oldest are dropped beyond that.
const MAX_QUEUED_NOTIFICATIONS: usize = 32;

/// The software ID of the devices this program opens from now on ([`set_default_software_id`]).
///
/// A `static` atomic is Rust's `std::atomic<uint8_t>` global: readable and writable from any
/// thread without a lock, and without `unsafe` (a plain `static mut` would need it).
static DEFAULT_SOFTWARE_ID: AtomicU8 = AtomicU8::new(SOFTWARE_ID);

/// Makes the devices opened from now on stamp their requests with `software_id` (1 to 15; 0
/// is for notifications, and is ignored like any value that does not fit in a nibble).
///
/// The service uses its own, so that its replies never mix with those of a CLI command that
/// talks to the same device at the same time: each program only sees its own.
pub fn set_default_software_id(software_id: u8) {
    if (1..=0x0F).contains(&software_id) {
        DEFAULT_SOFTWARE_ID.store(software_id, Ordering::Relaxed);
    }
}

pub(crate) fn default_software_id() -> u8 {
    DEFAULT_SOFTWARE_ID.load(Ordering::Relaxed)
}

/// What a call may change on the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// Only reads the device's state.
    Read,
    /// Changes the device's live state, as its own buttons do: a replug (or a profile switch,
    /// in onboard mode) undoes it, except what the device remembers on its own after its
    /// buttons (the active profile and DPI slot of the G502 HERO). No profile or setting is
    /// written.
    Volatile,
    /// Changes one everyday setting (a wheel's mode, a headset's sidetone…) with the command the
    /// maker made for it; some devices keep it when turned off, as after their own buttons.
    /// Only `set_option`, `remap_control`, `divert_control` and `divert_game_keys` send these,
    /// on the user's request, after checking what the device accepts.
    Setting,
    /// Writes to the device's persistent memory (flash). Never sent through `call`: only
    /// `write_sector` (onboard_profiles.rs) may send these, after its safety checks.
    Flash,
}

/// Every (feature, function) Rigsapp may send, with what it changes. Anything else is refused
/// before it reaches the device: principle 5 (never write to the device's persistent memory
/// without the user's explicit consent) is enforced by code, not only by convention.
///
/// Before adding a function here, check whether it writes to flash. If it does, it needs
/// the user's explicit agreement first, and it must be marked [`Access::Flash`].
const ALLOWED_CALLS: &[(u16, u8, Access)] = &[
    (feature::ROOT, root::GET_FEATURE, Access::Read),
    (feature::ROOT, root::GET_PROTOCOL_VERSION, Access::Read),
    (feature::FEATURE_SET, feature_set::GET_COUNT, Access::Read),
    (feature::FEATURE_SET, feature_set::GET_FEATURE_ID, Access::Read),
    (
        feature::DEVICE_INFORMATION,
        device_information::GET_DEVICE_INFO,
        Access::Read,
    ),
    (
        feature::DEVICE_INFORMATION,
        device_information::GET_FW_INFO,
        Access::Read,
    ),
    (feature::DEVICE_NAME, device_name::GET_NAME_LENGTH, Access::Read),
    (feature::DEVICE_NAME, device_name::GET_NAME, Access::Read),
    (feature::DEVICE_NAME, device_name::GET_TYPE, Access::Read),
    (feature::BATTERY_STATUS, battery::STATUS_GET_LEVEL, Access::Read),
    (feature::BATTERY_VOLTAGE, battery::VOLTAGE_GET, Access::Read),
    (
        feature::UNIFIED_BATTERY,
        battery::UNIFIED_GET_CAPABILITIES,
        Access::Read,
    ),
    (feature::UNIFIED_BATTERY, battery::UNIFIED_GET_STATUS, Access::Read),
    (feature::ADC_MEASUREMENT, battery::ADC_GET, Access::Read),
    (feature::LED_CONTROL, led_control::GET_COUNT, Access::Read),
    (feature::LED_CONTROL, led_control::GET_INFO, Access::Read),
    (feature::LED_CONTROL, led_control::GET_SW_CONTROL, Access::Read),
    (feature::ADJUSTABLE_DPI, adjustable_dpi::GET_SENSOR_COUNT, Access::Read),
    (
        feature::ADJUSTABLE_DPI,
        adjustable_dpi::GET_SENSOR_DPI_LIST,
        Access::Read,
    ),
    (feature::ADJUSTABLE_DPI, adjustable_dpi::GET_SENSOR_DPI, Access::Read),
    (
        feature::ADJUSTABLE_DPI,
        adjustable_dpi::SET_SENSOR_DPI,
        Access::Volatile,
    ),
    (
        feature::ADJUSTABLE_REPORT_RATE,
        report_rate::GET_REPORT_RATE_LIST,
        Access::Read,
    ),
    (
        feature::ADJUSTABLE_REPORT_RATE,
        report_rate::GET_REPORT_RATE,
        Access::Read,
    ),
    (
        feature::ADJUSTABLE_REPORT_RATE,
        report_rate::SET_REPORT_RATE,
        Access::Volatile,
    ),
    (feature::COLOR_LED_EFFECTS, color_led_effects::GET_INFO, Access::Read),
    (
        feature::COLOR_LED_EFFECTS,
        color_led_effects::GET_ZONE_INFO,
        Access::Read,
    ),
    (
        feature::COLOR_LED_EFFECTS,
        color_led_effects::GET_ZONE_EFFECT_INFO,
        Access::Read,
    ),
    // Always sent with the persistence byte set to 0 (volatile).
    (
        feature::COLOR_LED_EFFECTS,
        color_led_effects::SET_ZONE_EFFECT,
        Access::Volatile,
    ),
    (
        feature::COLOR_LED_EFFECTS,
        color_led_effects::GET_ZONE_EFFECT,
        Access::Read,
    ),
    (
        feature::EXTENDED_ADJUSTABLE_DPI,
        extended_dpi::GET_SENSOR_COUNT,
        Access::Read,
    ),
    (
        feature::EXTENDED_ADJUSTABLE_DPI,
        extended_dpi::GET_CAPABILITIES,
        Access::Read,
    ),
    (
        feature::EXTENDED_ADJUSTABLE_DPI,
        extended_dpi::GET_DPI_RANGES,
        Access::Read,
    ),
    (feature::EXTENDED_ADJUSTABLE_DPI, extended_dpi::GET_DPI, Access::Read),
    (
        feature::EXTENDED_ADJUSTABLE_DPI,
        extended_dpi::SET_DPI,
        Access::Volatile,
    ),
    (
        feature::EXTENDED_REPORT_RATE,
        extended_report_rate::GET_RATE_LIST,
        Access::Read,
    ),
    (
        feature::EXTENDED_REPORT_RATE,
        extended_report_rate::GET_RATE,
        Access::Read,
    ),
    (
        feature::EXTENDED_REPORT_RATE,
        extended_report_rate::SET_RATE,
        Access::Volatile,
    ),
    (feature::RGB_EFFECTS, rgb_effects::GET_INFO, Access::Read),
    // The lights while Rigsapp runs (live_lights.rs): nothing of this reaches the memory.
    (feature::RGB_EFFECTS, live_lights::SET_EFFECT, Access::Volatile),
    (feature::RGB_EFFECTS, live_lights::SET_CONTROL, Access::Volatile),
    (feature::RGB_EFFECTS, live_lights::SET_POWER, Access::Volatile),
    (feature::PER_KEY_LIGHTING, live_lights::GET_KEYS, Access::Read),
    (feature::PER_KEY_LIGHTING, live_lights::SET_ONE_COLOUR, Access::Volatile),
    (feature::PER_KEY_LIGHTING, live_lights::SHOW_KEYS, Access::Volatile),
    (
        feature::OLDER_PER_KEY_LIGHTING,
        older_key_lights::GET_FAMILIES,
        Access::Read,
    ),
    (
        feature::OLDER_PER_KEY_LIGHTING,
        older_key_lights::COUNT_KEYS,
        Access::Read,
    ),
    (
        feature::OLDER_PER_KEY_LIGHTING,
        older_key_lights::GET_COLOURS,
        Access::Read,
    ),
    (
        feature::OLDER_PER_KEY_LIGHTING,
        older_key_lights::SET_COLOURS,
        Access::Volatile,
    ),
    (
        feature::OLDER_PER_KEY_LIGHTING,
        older_key_lights::SHOW_COLOURS,
        Access::Volatile,
    ),
    (feature::KEYBOARD_LAYOUT, live_lights::GET_LAYOUT, Access::Read),
    (feature::G_KEYS, game_keys::G_COUNT, Access::Read),
    (feature::G_KEYS, game_keys::G_TELL, Access::Setting),
    (feature::M_KEYS, game_keys::M_COUNT, Access::Read),
    (feature::M_KEYS, game_keys::M_LIGHTS, Access::Volatile),
    (feature::ANALOG_BUTTONS, analog_buttons::GET_CAPABILITIES, Access::Read),
    // The settings of `options` and `controls`.
    (feature::SMART_SHIFT, options::mouse::SMART_SHIFT_GET, Access::Read),
    (feature::SMART_SHIFT, options::mouse::SMART_SHIFT_SET, Access::Setting),
    (
        feature::SMART_SHIFT_2,
        options::mouse::SMART_SHIFT_2_CAPABILITIES,
        Access::Read,
    ),
    (feature::SMART_SHIFT_2, options::mouse::SMART_SHIFT_2_GET, Access::Read),
    (
        feature::SMART_SHIFT_2,
        options::mouse::SMART_SHIFT_2_SET,
        Access::Setting,
    ),
    (
        feature::HI_RES_SCROLLING,
        options::mouse::HI_RES_SCROLLING_GET,
        Access::Read,
    ),
    (
        feature::HI_RES_SCROLLING,
        options::mouse::HI_RES_SCROLLING_SET,
        Access::Setting,
    ),
    (feature::HI_RES_WHEEL, options::mouse::WHEEL_CAPABILITIES, Access::Read),
    (feature::HI_RES_WHEEL, options::mouse::WHEEL_GET, Access::Read),
    (feature::HI_RES_WHEEL, options::mouse::WHEEL_SET, Access::Setting),
    (feature::THUMB_WHEEL, options::mouse::THUMB_WHEEL_INFO, Access::Read),
    (feature::THUMB_WHEEL, options::mouse::THUMB_WHEEL_GET, Access::Read),
    (feature::THUMB_WHEEL, options::mouse::THUMB_WHEEL_SET, Access::Setting),
    (feature::POINTER_SPEED, options::mouse::POINTER_SPEED_GET, Access::Read),
    (
        feature::POINTER_SPEED,
        options::mouse::POINTER_SPEED_SET,
        Access::Setting,
    ),
    (
        feature::ANGLE_SNAPPING,
        options::mouse::ANGLE_SNAPPING_GET,
        Access::Read,
    ),
    (
        feature::ANGLE_SNAPPING,
        options::mouse::ANGLE_SNAPPING_SET,
        Access::Setting,
    ),
    (feature::MODE_STATUS, options::mouse::MODE_STATUS_GET, Access::Read),
    (feature::MODE_STATUS, options::mouse::MODE_STATUS_SET, Access::Setting),
    (feature::HAPTIC, options::mouse::HAPTIC_GET, Access::Read),
    (feature::HAPTIC, options::mouse::HAPTIC_SET, Access::Setting),
    (feature::FORCE_SENSING_BUTTON, options::mouse::FORCE_COUNT, Access::Read),
    (feature::FORCE_SENSING_BUTTON, options::mouse::FORCE_INFO, Access::Read),
    (feature::FORCE_SENSING_BUTTON, options::mouse::FORCE_GET, Access::Read),
    (
        feature::FORCE_SENSING_BUTTON,
        options::mouse::FORCE_SET,
        Access::Setting,
    ),
    (feature::CONTROLS, controls::GET_COUNT, Access::Read),
    (feature::CONTROLS, controls::GET_INFO, Access::Read),
    (feature::CONTROLS, controls::GET_REPORTING, Access::Read),
    (feature::CONTROLS, controls::SET_REPORTING, Access::Setting),
    (feature::FN_INVERSION, options::keyboard::FN_GET, Access::Read),
    (feature::FN_INVERSION, options::keyboard::FN_SET, Access::Setting),
    (feature::NEW_FN_INVERSION, options::keyboard::FN_GET, Access::Read),
    (feature::NEW_FN_INVERSION, options::keyboard::FN_SET, Access::Setting),
    (feature::HOST_FN_INVERSION, options::keyboard::FN_GET, Access::Read),
    (feature::HOST_FN_INVERSION, options::keyboard::FN_SET, Access::Setting),
    (feature::HOSTS_INFO, options::keyboard::HOSTS_INFO_GET, Access::Read),
    (feature::CHANGE_HOST, options::keyboard::HOST_GET, Access::Read),
    (feature::CHANGE_HOST, options::keyboard::HOST_SET, Access::Setting),
    (feature::BACKLIGHT_2, options::keyboard::BACKLIGHT_GET, Access::Read),
    (feature::BACKLIGHT_2, options::keyboard::BACKLIGHT_LEVELS, Access::Read),
    (feature::BACKLIGHT_2, options::keyboard::BACKLIGHT_SET, Access::Setting),
    (
        feature::BACKLIGHT_3,
        options::keyboard::BACKLIGHT_TIMED_GET,
        Access::Read,
    ),
    (
        feature::BACKLIGHT_3,
        options::keyboard::BACKLIGHT_TIMED_SET,
        Access::Setting,
    ),
    (
        feature::BRIGHTNESS_CONTROL,
        options::keyboard::BRIGHTNESS_INFO,
        Access::Read,
    ),
    (
        feature::BRIGHTNESS_CONTROL,
        options::keyboard::BRIGHTNESS_GET,
        Access::Read,
    ),
    (
        feature::BRIGHTNESS_CONTROL,
        options::keyboard::BRIGHTNESS_SET,
        Access::Setting,
    ),
    (
        feature::DISABLE_KEYS,
        options::keyboard::DISABLE_KEYS_CAPABILITIES,
        Access::Read,
    ),
    (feature::GESTURES_2, options::touchpad::GET_TABLE, Access::Read),
    (feature::GESTURES_2, options::touchpad::GET_ENABLED, Access::Read),
    (feature::GESTURES_2, options::touchpad::SET_ENABLED, Access::Setting),
    (feature::GESTURES_2, options::touchpad::GET_PARAMETER, Access::Read),
    (feature::GESTURES_2, options::touchpad::SET_PARAMETER, Access::Setting),
    (feature::ANALOG_KEYS, options::keyboard::RAPID_TRIGGER_GET, Access::Read),
    (
        feature::ANALOG_KEYS,
        options::keyboard::RAPID_TRIGGER_SET,
        Access::Setting,
    ),
    (feature::ANALOG_KEYS, options::keyboard::KEY_PRIORITY_GET, Access::Read),
    (
        feature::ANALOG_KEYS,
        options::keyboard::KEY_PRIORITY_SET,
        Access::Setting,
    ),
    (feature::DISABLE_KEYS, options::keyboard::DISABLE_KEYS_GET, Access::Read),
    (
        feature::DISABLE_KEYS,
        options::keyboard::DISABLE_KEYS_SET,
        Access::Setting,
    ),
    (
        feature::DUAL_PLATFORM,
        options::keyboard::DUAL_PLATFORM_GET,
        Access::Read,
    ),
    (
        feature::DUAL_PLATFORM,
        options::keyboard::DUAL_PLATFORM_SET,
        Access::Setting,
    ),
    (feature::MULTI_PLATFORM, options::keyboard::PLATFORM_GET, Access::Read),
    (
        feature::MULTI_PLATFORM,
        options::keyboard::PLATFORM_DESCRIPTOR,
        Access::Read,
    ),
    (
        feature::MULTI_PLATFORM,
        options::keyboard::PLATFORM_SET,
        Access::Setting,
    ),
    (feature::SIDETONE, options::headset::SIDETONE_GET, Access::Read),
    (feature::SIDETONE, options::headset::SIDETONE_SET, Access::Setting),
    (feature::EQUALIZER, options::headset::EQUALIZER_INFO, Access::Read),
    (feature::EQUALIZER, options::headset::EQUALIZER_BANDS, Access::Read),
    (feature::EQUALIZER, options::headset::EQUALIZER_GET, Access::Read),
    (feature::EQUALIZER, options::headset::EQUALIZER_SET, Access::Setting),
    (feature::ADC_MEASUREMENT, options::headset::AUTO_OFF_GET, Access::Read),
    (
        feature::ADC_MEASUREMENT,
        options::headset::AUTO_OFF_SET,
        Access::Setting,
    ),
    (
        feature::ONBOARD_PROFILES,
        onboard_profiles::GET_DESCRIPTION,
        Access::Read,
    ),
    (feature::ONBOARD_PROFILES, onboard_profiles::GET_MODE, Access::Read),
    // Same effect as the profile button: the mouse keeps the active profile after a replug.
    (
        feature::ONBOARD_PROFILES,
        onboard_profiles::SET_CURRENT_PROFILE,
        Access::Volatile,
    ),
    (
        feature::ONBOARD_PROFILES,
        onboard_profiles::GET_CURRENT_PROFILE,
        Access::Read,
    ),
    (feature::ONBOARD_PROFILES, onboard_profiles::MEMORY_READ, Access::Read),
    (
        feature::ONBOARD_PROFILES,
        onboard_profiles::GET_CURRENT_DPI_INDEX,
        Access::Read,
    ),
    // Same effect as the DPI buttons: the mouse keeps the slot after a replug.
    (
        feature::ONBOARD_PROFILES,
        onboard_profiles::SET_CURRENT_DPI_INDEX,
        Access::Volatile,
    ),
    (
        feature::ONBOARD_PROFILES,
        onboard_profiles::MEMORY_ADDR_WRITE,
        Access::Flash,
    ),
    (feature::ONBOARD_PROFILES, onboard_profiles::MEMORY_WRITE, Access::Flash),
    (
        feature::ONBOARD_PROFILES,
        onboard_profiles::MEMORY_WRITE_END,
        Access::Flash,
    ),
];

/// What `function` of `feature_id` may change, or `None` if Rigsapp must not send it.
fn access_of(feature_id: u16, function: u8) -> Option<Access> {
    ALLOWED_CALLS
        .iter()
        .find(|&&(id, allowed, _)| id == feature_id && allowed == function)
        .map(|&(_, _, access)| access)
}

/// A HID++ 2.0 device reached through a [`Transport`].
///
/// Requests take `&mut self`: the borrow checker guarantees at compile time that only one
/// request is in flight at a time, which is what one software ID allows.
///
/// Behind a receiver, the same transport reaches up to six devices: [`Self::set_device_index`]
/// picks the one the next requests go to.
pub struct Hidpp20Device<T: Transport> {
    transport: T,
    device_index: u8,
    software_id: u8,
    timeout: Duration,
    /// (device index, feature ID) → index on that device (`None` = not supported), filled
    /// on demand.
    feature_indices: HashMap<(u8, u16), Option<u8>>,
    /// Notifications received while we were waiting for replies: from the device, or from a
    /// receiver and any of its paired devices.
    notifications: VecDeque<Message>,
}

impl<T: Transport> Hidpp20Device<T> {
    pub fn new(transport: T, device_index: u8) -> Self {
        Self {
            transport,
            device_index,
            software_id: default_software_id(),
            timeout: DEFAULT_TIMEOUT,
            feature_indices: HashMap::new(),
            notifications: VecDeque::new(),
        }
    }

    /// The transport: tests look at a test double through it after the requests.
    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// Stamps the next requests with `software_id` (1 to 15; other values are ignored).
    pub fn set_software_id(&mut self, software_id: u8) {
        if (1..=0x0F).contains(&software_id) {
            self.software_id = software_id;
        }
    }

    /// The next notification (see [`Message::is_notification`]): one received during earlier
    /// requests, or the next one to arrive within `timeout` (`Duration::MAX`: no limit). Replies
    /// meant for other programs are skipped. `Ok(None)`: none came in time.
    pub fn next_notification(&mut self, timeout: Duration) -> Result<Option<Message>, Error> {
        if let Some(message) = self.notifications.pop_front() {
            return Ok(Some(message));
        }
        // `None`: no deadline (`Duration::MAX` would overflow an `Instant`).
        let deadline = Instant::now().checked_add(timeout);
        loop {
            let remaining = deadline.map_or(Duration::MAX, |deadline| {
                deadline.saturating_duration_since(Instant::now())
            });
            let Some(raw) = self.transport.read(remaining)? else {
                return Ok(None);
            };
            if let Some(message) = Message::decode(&raw).filter(Message::is_notification) {
                return Ok(Some(message));
            }
        }
    }

    pub fn device_index(&self) -> u8 {
        self.device_index
    }

    /// Sends the next requests to the device at `device_index` (a receiver's slot, or
    /// [`DEVICE_INDEX_CORDED`]). Each device keeps its own feature indices.
    pub fn set_device_index(&mut self, device_index: u8) {
        self.device_index = device_index;
    }

    /// Hands over the notifications received so far (oldest first).
    pub fn take_notifications(&mut self) -> Vec<Message> {
        self.notifications.drain(..).collect()
    }

    /// Index of `feature_id` on this device, or `None` if the device lacks it. Cached.
    pub fn feature_index(&mut self, feature_id: u16) -> Result<Option<u8>, Error> {
        if feature_id == feature::ROOT {
            return Ok(Some(ROOT_INDEX));
        }
        let key = (self.device_index, feature_id);
        if let Some(&cached) = self.feature_indices.get(&key) {
            return Ok(cached);
        }
        let index = self.root_get_feature(feature_id)?;
        self.feature_indices.insert(key, index);
        Ok(index)
    }

    /// Calls `function` of feature `feature_id`, after checking it against [`ALLOWED_CALLS`].
    /// Flash writes are refused here: they go through `write_sector` only.
    fn call(&mut self, feature_id: u16, function: u8, params: &[u8]) -> Result<Message, Error> {
        if !matches!(
            access_of(feature_id, function),
            Some(Access::Read | Access::Volatile | Access::Setting)
        ) {
            return Err(Error::Blocked { feature_id, function });
        }
        let index = self
            .feature_index(feature_id)?
            .ok_or(Error::FeatureNotSupported(feature_id))?;
        self.request(index, function, params)
    }

    /// Sends one request and waits for its reply.
    fn request(&mut self, feature_index: u8, function: u8, params: &[u8]) -> Result<Message, Error> {
        let kind = self.report_kind_for(params.len())?;
        let request = Message::request(
            kind,
            self.device_index,
            feature_index,
            function,
            self.software_id,
            params,
        );
        self.exchange(&request, feature_index, function)
    }

    /// Sends `request` and waits for its reply; `feature_index` and `function` name it in errors.
    fn exchange(&mut self, request: &Message, feature_index: u8, function: u8) -> Result<Message, Error> {
        self.drain_stale_reports()?;
        self.transport.write(&request.to_bytes())?;

        let deadline = Instant::now() + self.timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::Timeout {
                    feature_index,
                    function,
                });
            }
            let Some(raw) = self.transport.read(remaining)? else {
                return Err(Error::Timeout {
                    feature_index,
                    function,
                });
            };
            // Reports that are not HID++ (other report IDs) are simply skipped.
            let Some(message) = Message::decode(&raw) else { continue };
            match request.classify(&message) {
                Reply::Response => return Ok(message),
                Reply::Hidpp20Error(code) => {
                    return Err(Error::Hidpp20 {
                        feature_index,
                        function,
                        code,
                    });
                }
                Reply::Hidpp10Error(code) => {
                    return Err(Error::Hidpp10 {
                        feature_index,
                        function,
                        code,
                    });
                }
                Reply::Unrelated => self.keep_if_notification(message),
            }
        }
    }

    /// Long reports carry every HID++ 2.0 call, so they are preferred; short reports are
    /// the fallback for devices without the long collection.
    fn report_kind_for(&self, params_len: usize) -> Result<ReportKind, Error> {
        [ReportKind::Long, ReportKind::Short]
            .into_iter()
            .find(|kind| params_len <= kind.params_len() && self.transport.can_write(kind.report_id()))
            .ok_or(Error::NoUsableReport { params_len })
    }

    /// Discards replies that arrived too late for an earlier request, keeping notifications.
    fn drain_stale_reports(&mut self) -> Result<(), Error> {
        while let Some(raw) = self.transport.read(Duration::ZERO)? {
            if let Some(message) = Message::decode(&raw) {
                self.keep_if_notification(message);
            }
        }
        Ok(())
    }

    /// Notifications are queued, whichever device behind a receiver sent them; replies meant
    /// for other software, such as G HUB talking to the same device, are dropped.
    fn keep_if_notification(&mut self, message: Message) {
        if message.is_notification() {
            if self.notifications.len() == MAX_QUEUED_NOTIFICATIONS {
                self.notifications.pop_front();
            }
            self.notifications.push_back(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport, fsw, long, short};

    const PING_REQUEST: [u8; 3] = [0x00, 0x00, 0x5A];
    const PING_REPLY: [u8; 3] = [0x04, 0x02, 0x5A];

    fn expect_ping(fake: &mut FakeTransport, replies: Vec<Vec<u8>>) {
        fake.expect(long(0x00, fsw(1), &PING_REQUEST), replies);
    }

    #[test]
    fn falls_back_to_short_reports_and_accepts_long_replies() {
        let mut fake = FakeTransport::short_only();
        fake.expect(
            short(0x00, fsw(1), &PING_REQUEST),
            vec![long(0x00, fsw(1), &PING_REPLY)],
        );
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(
            device.protocol_version().unwrap(),
            ProtocolVersion { major: 4, minor: 2 }
        );
        device.transport.assert_script_done();
    }

    #[test]
    fn refuses_params_that_fit_no_available_report() {
        let mut device = Hidpp20Device::new(FakeTransport::short_only(), DEVICE);
        let error = device.request(0x05, 0, &[1, 2, 3, 4]).unwrap_err();
        assert!(matches!(error, Error::NoUsableReport { params_len: 4 }), "{error}");

        let mut device = Hidpp20Device::new(FakeTransport::new(), DEVICE);
        let error = device.request(0x05, 0, &[0; 17]).unwrap_err();
        assert!(matches!(error, Error::NoUsableReport { params_len: 17 }), "{error}");
        assert!(device.transport.written.is_empty());
    }

    #[test]
    fn reports_hidpp20_errors() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(feature::ADJUSTABLE_DPI, 0x0B).expect(
            long(0x0B, fsw(2), &[0x05]),
            // Error reply: feature index 0xFF, then the request's feature index, function
            // byte and the error code (0x02 = invalid argument).
            vec![long(0xFF, 0x0B, &[fsw(2), 0x02])],
        );
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let error = device.sensor_dpi(5).unwrap_err();
        assert!(
            matches!(
                error,
                Error::Hidpp20 {
                    feature_index: 0x0B,
                    function: 2,
                    code: Hidpp20ErrorCode::InvalidArgument
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn reports_hidpp10_errors() {
        let mut fake = FakeTransport::new();
        expect_ping(&mut fake, vec![short(0x8F, 0x00, &[fsw(1), 0x07])]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let error = device.protocol_version().unwrap_err();
        assert!(
            matches!(
                error,
                Error::Hidpp10 {
                    code: Hidpp10ErrorCode::Busy,
                    ..
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn times_out_without_reply() {
        let mut fake = FakeTransport::new();
        expect_ping(&mut fake, vec![]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let error = device.protocol_version().unwrap_err();
        assert!(
            matches!(
                error,
                Error::Timeout {
                    feature_index: 0x00,
                    function: 1
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn queues_notifications_received_while_waiting() {
        let mut fake = FakeTransport::new();
        expect_ping(
            &mut fake,
            vec![long(0x0C, 0x00, &[0x02]), long(0x00, fsw(1), &PING_REPLY)],
        );
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.protocol_version().unwrap().major, 4);
        let notifications = device.take_notifications();
        assert_eq!(notifications.len(), 1);
        assert_eq!(notifications[0].feature_index(), 0x0C);
        assert!(device.take_notifications().is_empty());
    }

    #[test]
    fn ignores_traffic_of_other_software_and_other_reports() {
        let mut other_device = long(0x00, fsw(1), &[9, 9, 0x5A]);
        other_device[1] = 0x01;
        let mut fake = FakeTransport::new();
        expect_ping(
            &mut fake,
            vec![
                long(0x00, 0x13, &[9, 9, 0x5A]), // same request from another program (software ID 3)
                other_device,                    // reply for another device index
                vec![0x01, 0x00, 0x00],          // not a HID++ report
                long(0x00, fsw(1), &PING_REPLY),
            ],
        );
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(
            device.protocol_version().unwrap(),
            ProtocolVersion { major: 4, minor: 2 }
        );
        assert!(device.take_notifications().is_empty());
    }

    #[test]
    fn keeps_the_notifications_of_every_paired_device() {
        let mut fake = FakeTransport::new();
        let mut from_slot_2 = long(0x06, 0x00, &[40, 0x04]);
        from_slot_2[1] = 0x02;
        expect_ping(
            &mut fake,
            vec![
                from_slot_2.clone(),
                crate::fake::short_at(0x03, 0x41, 0x04, &[0x61, 0x8D, 0x40]),
                long(0x00, fsw(1), &PING_REPLY),
            ],
        );
        // Already waiting before the request: an event, and G HUB's reply (dropped).
        fake.queue(long(0x07, 0x00, &[1, 2])).queue(long(0x07, 0x13, &[9]));
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.protocol_version().unwrap().major, 4);
        let next = |device: &mut Hidpp20Device<FakeTransport>| device.next_notification(Duration::ZERO).unwrap();
        assert_eq!(
            next(&mut device).unwrap().feature_index(),
            0x07,
            "drained before the request"
        );
        assert_eq!(
            next(&mut device).unwrap().device_index(),
            0x02,
            "received while waiting"
        );
        assert_eq!(next(&mut device).unwrap().feature_index(), 0x41, "the receiver's own");
        // Then what arrives: another program's reply is skipped.
        device
            .transport
            .queue(long(0x07, 0x13, &[9]))
            .queue(long(0x08, 0x00, &[5]));
        assert_eq!(next(&mut device).unwrap().feature_index(), 0x08);
        assert_eq!(next(&mut device), None);
    }

    #[test]
    fn uses_the_software_id_it_is_given() {
        let mut fake = FakeTransport::new();
        fake.expect(long(0x00, 0x1B, &PING_REQUEST), vec![long(0x00, 0x1B, &PING_REPLY)]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        device.set_software_id(0x0B);
        device.set_software_id(0); // ignored: 0 is for notifications
        assert_eq!(device.protocol_version().unwrap().major, 4);
        device.transport.assert_script_done();
    }

    #[test]
    fn drains_stale_reports_before_sending() {
        let mut fake = FakeTransport::new();
        fake.queue(long(0x00, fsw(1), &[9, 9, 0x5A])) // late reply to an earlier request
            .queue(long(0x0C, 0x00, &[0x01])); // notification
        expect_ping(&mut fake, vec![long(0x00, fsw(1), &PING_REPLY)]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(
            device.protocol_version().unwrap(),
            ProtocolVersion { major: 4, minor: 2 }
        );
        assert_eq!(device.take_notifications().len(), 1);
    }

    #[test]
    fn caches_feature_indices_including_missing_ones() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(feature::ADJUSTABLE_DPI, 0x0B)
            .expect_call(0x0B, 0, &[], &[1])
            .expect_call(0x0B, 0, &[], &[1])
            .expect_feature_lookup(feature::ONBOARD_PROFILES, 0x00);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        assert_eq!(device.dpi_sensor_count().unwrap(), 1);
        assert_eq!(device.dpi_sensor_count().unwrap(), 1);
        for _ in 0..2 {
            let error = device.onboard_mode().unwrap_err();
            assert!(
                matches!(error, Error::FeatureNotSupported(feature::ONBOARD_PROFILES)),
                "{error}"
            );
        }
        device.transport.assert_script_done();
    }

    #[test]
    fn refuses_calls_outside_the_allow_list_without_touching_the_device() {
        let mut device = Hidpp20Device::new(FakeTransport::new(), DEVICE);
        let forbidden = [
            (feature::ONBOARD_PROFILES, 0x1),       // setOnboardMode
            (feature::ONBOARD_PROFILES, 0x6),       // memoryAddrWrite: only through write_sector
            (feature::ONBOARD_PROFILES, 0x7),       // memoryWrite: only through write_sector
            (feature::ONBOARD_PROFILES, 0x8),       // memoryWriteEnd: only through write_sector
            (feature::ONBOARD_PROFILES, 0x9),       // undocumented
            (feature::ONBOARD_PROFILES, 0xA),       // undocumented
            (feature::COLOR_LED_EFFECTS, 0x8),      // hands the lighting to software
            (feature::RGB_EFFECTS, 0x3),            // undocumented
            (feature::PER_KEY_LIGHTING, 0x2),       // undocumented
            (feature::OLDER_PER_KEY_LIGHTING, 0x4), // sets every key at once: not needed
            (feature::RECORD_KEY, 0x0),             // the light of MR, which Rigsapp has no use for
            (feature::LED_CONTROL, 0x3),            // setSWControl: takes the DPI LEDs from the firmware
            (feature::LED_CONTROL, 0x5),            // setState
            (0x8110, 0x4),                          // Mouse button spy: setRemapping
            (0x1E22, 0x0),                          // SPI direct access
            (0x00C2, 0x0),                          // DFU control
            (0x00D0, 0x0),                          // DFU (firmware update)
            (0x1802, 0x0),                          // device reset
        ];
        for (feature_id, function) in forbidden {
            let error = device.call(feature_id, function, &[]).unwrap_err();
            assert!(
                matches!(error, Error::Blocked { feature_id: f, function: n } if f == feature_id && n == function),
                "{error}"
            );
        }
        assert!(device.transport.written.is_empty(), "nothing may reach the device");
    }

    #[test]
    fn only_the_sector_write_functions_may_write_to_flash() {
        let flash: Vec<(u16, u8)> = ALLOWED_CALLS
            .iter()
            .filter(|&&(_, _, access)| access == Access::Flash)
            .map(|&(feature_id, function, _)| (feature_id, function))
            .collect();
        assert_eq!(
            flash,
            [
                (feature::ONBOARD_PROFILES, 0x6),
                (feature::ONBOARD_PROFILES, 0x7),
                (feature::ONBOARD_PROFILES, 0x8)
            ]
        );
        // SPI direct access, DFU and device reset must never be callable at all.
        for dangerous in [0x1E22, 0x00C2, 0x00D0, 0x1802] {
            assert!(ALLOWED_CALLS.iter().all(|&(feature_id, ..)| feature_id != dangerous));
        }
    }
}
