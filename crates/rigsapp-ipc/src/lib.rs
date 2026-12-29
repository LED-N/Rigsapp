//! Rigsapp's local channel: how the CLI, and later the interface, talk to the service.
//!
//! - [`protocol`]: the messages, as JSON, one per pipe message (no I/O: tested on its own);
//! - [`pipe`]: a Windows named pipe in message mode, kept to the current user;
//! - [`Client`]: what a client uses (connects, checks the version, sends requests, receives
//!   events).
//!
//! The service has the other end: [`pipe::PipeServer`] and the requests it answers.

mod client;
pub mod logitech;
pub mod pipe;
pub mod protocol;

pub use client::{Client, ClientError};
pub use logitech::{
    CORSAIR_BUTTONS, CORSAIR_DIAL_LEFT, CORSAIR_DIAL_RIGHT, CORSAIR_KEYS, ControlJob, DeviceControl, DeviceDepth,
    DeviceLight, DeviceLighting, DeviceSetting, GAME_KEY_SETS, HYPERSHIFT, KEPT_FN_KEYS, KEPT_KEYS, KEPT_KNOB_LEFT,
    KEPT_KNOB_RIGHT, KeyTravel, LogitechDetails, LogitechDevice, LogitechEdit, RAZER_BUTTONS, RAZER_HYPERSHIFT,
    RAZER_KEYS, RECORD_KEY, SMALL_BUTTONS, STEELSERIES_BUTTONS, SettingKind, SettingValue, THUMB_WHEEL, WHEEL_MODE,
    game_key, game_key_of, key_usage,
};
pub use protocol::{
    Band, Battery, BatteryHistory, BatteryPoint, ButtonAction, Charge, CoolingDetails, DeckDetails, DeckInfo, DeckPage,
    DeckPlace, DeckProfile, Device, DeviceDetails, Disguise, DpiRange, DrawingPosition, EffectDetails, EqualizerState,
    Event, FanHelper, Headset, HeadsetEdit, HeadsetSettings, KeyPlace, KeyboardDetails, KeyboardEdit, KeyboardKey,
    LampsDetails, LampsState, Levels, Library, LibraryEdit, LightingEffect, Listening, MacroInfo, Message, Meter,
    Microphone, MicrophoneState, MouseButton, MouseDetails, MouseEdit, MouseSleep, MouseTuning, MouseZone,
    OnboardDetails, OnboardProfile, Output, PROTOCOL, PartOutcome, PartResult, PresetDetails, PresetEdit, PresetInfo,
    Reply, ReplyBody, Request, RequestBody, Setting, SetupDetails, SetupEdit, SetupGame, SleepDelay, SoundOutput,
    SoundsDetails, State, Status, StoreResult, StoredSetups,
};

use std::io;

/// The service's pipe in this Windows session. Pipe names are shared by the whole machine
/// (unlike the `Local\` names of mutexes): the session number keeps two users logged in at the
/// same time apart.
pub fn service_pipe_name() -> io::Result<String> {
    Ok(format!(r"\\.\pipe\Rigsapp.Service.{}", pipe::session_id()?))
}
