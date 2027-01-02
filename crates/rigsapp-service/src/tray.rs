//! The tray icons and the menu: Rigsapp's own, and one per wireless device's battery. A hidden
//! window receives the icons' clicks (each opens the same menu), the wake-ups of the voice, of
//! the local channel, of the devices' thread and of the batteries' listeners, the HID devices
//! plugged in and the PC waking up; between two events the thread sleeps in `GetMessageW`
//! (0 % CPU at rest).
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).
//!
//! The window procedure is called by Windows, also from inside calls that wait for the user
//! (the menu, a message box): posted messages are still delivered then, so the local channel
//! is answered even while the menu is open. Its state: a few `Copy` values in thread-local
//! `Cell`s, and the [`App`], the [`Channel`], the [`Profiles`] and the [`Batteries`] in
//! `RefCell`s, borrowed only for short calls
//! that never wait for the user (a second borrow would be refused, not a crash:
//! `try_borrow_mut`).

#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use rigsapp_core::actions::{Library, Trigger};
use rigsapp_core::autostart;
use rigsapp_core::device_pictures;
use rigsapp_core::habits::Habits;
use rigsapp_core::light_sync::{Chosen, Sync};
use rigsapp_core::matches::{Game, Match};
use rigsapp_core::tray_memory;
use rigsapp_core::wide;
use rigsapp_hid::listing::usb_ids;
use rigsapp_ipc::logitech::{LogitechEdit, SettingValue};
use rigsapp_ipc::pipe::ClientId;
use rigsapp_ipc::protocol::{
    KeyboardEdit, LightsState, Listening, MicrophoneState, MouseEdit, PROTOCOL, ReplyBody, RequestBody, State, Status,
};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Power::{
    HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification, UnregisterPowerSettingNotification,
};
use windows_sys::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows_sys::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_LARGE_ICON, NIIF_RESPECT_QUIET_TIME, NIIF_USER,
    NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, CreateIcon, CreateWindowExW, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE,
    DBT_DEVTYP_DEVICEINTERFACE, DBT_DEVTYP_PORT, DEV_BROADCAST_DEVICEINTERFACE_W, DEV_BROADCAST_HDR,
    DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW, EVENT_SYSTEM_FOREGROUND,
    GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowThreadProcessId, HDEVNOTIFY, HICON, KillTimer,
    MB_ICONERROR, MB_OK, MSG, MessageBoxW, PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE,
    PostMessageW, PostQuitMessage, RegisterClassW, RegisterDeviceNotificationW, RegisterWindowMessageW, SM_CXICON,
    SM_CXSMICON, SetTimer, TranslateMessage, UnregisterDeviceNotification, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_DEVICECHANGE, WM_ENDSESSION, WM_HOTKEY, WM_INPUT,
    WM_POWERBROADCAST, WM_SETTINGCHANGE, WM_TIMECHANGE, WM_TIMER, WM_USER, WM_WTSSESSION_CHANGE, WNDCLASSW,
    WS_OVERLAPPED,
};
use windows_sys::core::GUID;

use crate::actions::{Actions, Asked, Source};
use rigsapp_devices::apply::Room;
use rigsapp_devices::profiles::{HeadsetSettings, LightsSettings};

use crate::app::{App, Menu, MicrophoneItem, Notice, NoticeDevice, View, Wake};
use crate::battery::{self, Batteries, BatteryIcon, MenuDevice};
use crate::cooling::Cooling;
use crate::decks::{Decks, Job as DeckJob};
use crate::devices::DeviceThread;
use crate::equalizer::Headphones;
use crate::felt;
use crate::games::GameProfiles;
use crate::hands::{self, WindowsHands};
use crate::icon::{self, BatteryLook, Look, Tone};
use crate::ipc::Channel;
use crate::key_presses::{self, Held};
use crate::keyboard::Keyboards;
use crate::lamps::{Ask, Lamps};
use crate::light_sync::{CaseLights, LightSync};
use crate::log;
use crate::logitech::Logitech;
use crate::matches::Matches;
use crate::mix_rules::Mixing;
use crate::mouse::{Answer, Mice};
use crate::onboard::{OnboardProfiles, Wish};
use crate::plugged::Plugged;
use crate::profiles::{self, Asker, Profiles, ProfilesMenu, Shows};
use crate::room::{Rooms, Step};
use crate::screen::Screen;
use crate::soundboard::{Listeners, Soundboard};
use crate::taskbar::{self, Taskbar, glyph};
use crate::tray_menu::{
    self, Colour, Device, Entry, Group, Item, Mark, Tile, Voice, hue, icon as picture, notice_picture, words,
};
use crate::tuned::{TunedKeyboards, battery_facts};
use crate::updates;
use crate::webcams::{self, Webcams};
use crate::windows_key;
use crate::wireless_headset::WirelessHeadset;
use crate::words::{pick, reason};
use rigsapp_audio::DeviceInfo;
use rigsapp_audio::board::BoardCommand;
use rigsapp_audio::dsp::{DISGUISES, DisguiseSettings};

/// The message the icon sends to the window.
const TRAY_MESSAGE: u32 = WM_APP + 1;
/// The voice has events to read ([`App::handle_events`]).
const VOICE_MESSAGE: u32 = WM_APP + 2;
/// The local channel has requests to answer ([`Channel::take_requests`]).
const CHANNEL_MESSAGE: u32 = WM_APP + 3;
/// The devices' thread finished a job ([`Profiles::take_finished`]).
const DEVICES_MESSAGE: u32 = WM_APP + 4;
/// The batteries have news ([`Batteries::take_inbox`]).
const BATTERY_MESSAGE: u32 = WM_APP + 5;
/// The devices plugged in were listed or read ([`Plugged::take_finished`]).
const PLUGGED_MESSAGE: u32 = WM_APP + 6;
/// A mouse was read, changed or written, or said something ([`Mice::take_finished`]).
const MOUSE_MESSAGE: u32 = WM_APP + 7;
/// A keyboard was read, shown or stored ([`Keyboards::take_finished`]).
const KEYBOARD_MESSAGE: u32 = WM_APP + 8;
const AUDIO_INVENTORY_MESSAGE: u32 = WM_APP + 9;
/// The wireless headset's settings were read or changed ([`WirelessHeadset::take_finished`]).
const HEADSET_MESSAGE: u32 = WM_APP + 10;
/// Logitech devices were looked for, read or changed ([`Logitech::take_finished`]).
const LOGITECH_MESSAGE: u32 = WM_APP + 17;
/// The batteries appeared in the taskbar, or cannot be there ([`Taskbar::told`]).
const TASKBAR_MESSAGE: u32 = WM_APP + 11;
/// Posted when a keyboard's own thread (keys, screen) has news.
const TUNED_MESSAGE: u32 = WM_APP + 12;
/// A program's profile was applied or undone ([`GameProfiles::take_finished`]).
const GAMES_MESSAGE: u32 = WM_APP + 13;
/// An action of the user's could not be done ([`Actions::take_problems`]).
const ACTIONS_MESSAGE: u32 = WM_APP + 14;
/// A profile of a keyboard's own memory was read or written ([`OnboardProfiles::take_finished`]).
const ONBOARD_MESSAGE: u32 = WM_APP + 15;
/// A new version of Rigsapp is ready to install ([`updates::notice`]).
const UPDATE_MESSAGE: u32 = WM_APP + 16;
/// Fans and coolers were read or set ([`Cooling::take_finished`]).
const COOLING_MESSAGE: u32 = WM_APP + 18;
/// A deck was read or set, or a key of one asks for something ([`Decks::take_finished`]).
const DECKS_MESSAGE: u32 = WM_APP + 19;
/// The soundboard has something to say.
const SOUNDS_MESSAGE: u32 = WM_APP + 20;
/// Programs film without the webcam's background: the PC is too busy for it.
const WEBCAM_MESSAGE: u32 = WM_APP + 21;
/// The lamps of the room were read or set ([`Lamps::take_finished`]).
const LAMPS_MESSAGE: u32 = WM_APP + 22;
/// The thread following League of Legends matches has news.
const MATCH_MESSAGE: u32 = WM_APP + 23;
/// The equalizer of the headphones has something to say.
const EQUALIZER_MESSAGE: u32 = WM_APP + 24;
/// Started when a keyboard comes back, restarted at each of its collections: once they have
/// all arrived and it answers, the active profile's colours are applied again.
const REPLUG_TIMER: usize = 1;
const REPLUG_DELAY_MS: u32 = 1500;
/// Started when a Logitech or HyperX device is plugged in (restarted at each of its
/// collections), or when the PC wakes up: the wireless devices are then looked for again.
const BATTERY_SCAN_TIMER: usize = 2;
const BATTERY_SCAN_DELAY_MS: u32 = 1500;
/// After a sleep, USB devices take a few seconds to come back.
const BATTERY_RESUME_DELAY_MS: u32 = 5000;
/// A headset just switched on needs a moment before it answers.
const HEADSET_SETTLE_MS: u32 = 3000;
/// Runs while a device is connected: the devices that sent nothing for a while are read
/// ([`battery::SLOW_READ`]).
const BATTERY_SLOW_TIMER: usize = 3;
/// Started when a HID or audio device comes or goes (restarted at each of its collections):
/// once they have all come or gone, the devices plugged in are listed again.
const PLUGGED_TIMER: usize = 4;
const AUDIO_INVENTORY_TIMER: usize = 8;
const PLUGGED_DELAY_MS: u32 = 1500;
/// Restarted at each change of the microphone's preset: a second after the last one (a slider
/// let go), it is saved.
const PRESET_SAVE_TIMER: usize = 5;
const PRESET_SAVE_DELAY_MS: u32 = 1000;

const MOUSE_WRITE_TIMER: usize = 6;
const MOUSE_WRITE_DELAY_MS: u32 = 1000;
/// How long stopping waits for the mouse's last changes to be written.
const MOUSE_FLUSH_WAIT: Duration = Duration::from_secs(10);
/// How long the devices have, all together, when Windows ends the session (it ends a program that
/// takes more than five seconds).
const SESSION_END_WAIT: Duration = Duration::from_secs(3);
/// The keyboard's colours are stored this long after the last change, as the mouse's.
const KEYBOARD_WRITE_TIMER: usize = 7;
/// Another window came to the front: once it has settled (Alt+Tab goes through several), the
/// keyboard may do what a game's setup says.
const FRONT_TIMER: usize = 9;
const FRONT_DELAY_MS: u32 = 300;
/// The keyboards' setups are saved this long after the last change.
const SETUP_SAVE_TIMER: usize = 10;
const SETUP_SAVE_DELAY_MS: u32 = 1000;
const KEYBOARD_WRITE_DELAY_MS: u32 = 1000;
/// What other devices keep in their memory is written this long after the last change.
const HELD_WRITE_TIMER: usize = 11;

/// The next moment a profile begins or ends by itself.
const HOURS_TIMER: usize = 12;
const HELD_WRITE_DELAY_MS: u32 = 1000;
/// How long the PC going off waits for the lamps to go off.
const LAMPS_OFF_WAIT: Duration = Duration::from_millis(1500);
/// How long stopping waits for the keyboard's last changes to be stored.
const KEYBOARD_FLUSH_WAIT: Duration = Duration::from_secs(10);
/// How long stopping waits for what a game's profile changed to be put back.
const GAME_UNDO_WAIT: Duration = Duration::from_secs(10);
/// Rigsapp's own window: in front, it changes nothing to what a game had set.
const INTERFACE: &str = "Rigsapp.exe";
/// The class of HID device interfaces (GUID_DEVINTERFACE_HID), whose arrivals Windows reports.
const HID_INTERFACE: GUID = GUID::from_u128(0x4D1E_55B2_F16F_11CF_88CB_0011_1100_0030);
/// Rigsapp's icon's number among this window's icons (the batteries' are 0x100 and above).
const ICON_ID: u32 = 1;
const FIRST_BATTERY_ICON: u32 = 0x100;
/// The pictures of the last notifications: Windows may show them one after the other.
const NOTICE_ICONS_KEPT: usize = 8;
/// The icon chosen with the keyboard (Enter or Space), in NOTIFYICON_VERSION_4.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
/// A click on one of our notifications.
const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;

/// Menu commands.
const ID_TITLE: usize = 1;
const ID_AUTOSTART: usize = 2;
const ID_QUIT: usize = 3;
const ID_MICROPHONE_ON: usize = 4;
const ID_BYPASS: usize = 5;
const ID_NO_MICROPHONE: usize = 6;
const ID_OPEN_PROFILES: usize = 7;
const ID_NO_PROFILE: usize = 8;
/// A device's line at the top of the menu: opens Rigsapp's window, as the first one.
const ID_BATTERY: usize = 9;
const ID_OPEN_INTERFACE: usize = 10;
const ID_NO_PRESET: usize = 11;
const ID_PADS: usize = 12;
const ID_PADS_STEAM: usize = 13;
const ID_PADS_RIGSAPP: usize = 14;
const ID_PADS_STEAM_GAME: usize = 15;
const ID_PADS_GAMES_ONLY: usize = 16;
const ID_PADS_STATE: usize = 17;
const ID_MUTED: usize = 60;
const ID_TASKBAR_BATTERY: usize = 18;
const ID_MICROPHONE_USED: usize = 19;
/// The microphones of the submenu: this, plus their index.
const ID_MICROPHONE_FIRST: usize = 100;
/// The presets in their submenu: this, plus their index (after the microphones').
const ID_PRESET_FIRST: usize = 500;
/// The voice changer's in their submenu: the user's own, then this, plus their index.
const ID_OWN_VOICE: usize = 899;
const ID_DISGUISE_FIRST: usize = 900;
/// Rigsapp's profiles in their submenu: this, plus their index (after the microphones').
const ID_PROFILE_FIRST: usize = 1000;

#[derive(Clone, Copy)]
struct Tray {
    window: HWND,
    /// Null until the icon is shown.
    icon: HICON,
    /// What `icon` shows.
    look: Option<Look>,
    /// Broadcast by Explorer when it (re)creates the taskbar; 0 if it could not be registered.
    taskbar_created: u32,
    /// HID devices plugged in are reported to the window; null if they cannot be.
    device_notification: HDEVNOTIFY,
    /// The display going off or on is reported to the window; 0 if it cannot be.
    display_notification: HPOWERNOTIFY,
    /// The session's lock and connection are reported to the window.
    session_notification: bool,
}

/// A battery icon in the tray.
struct ShownBattery {
    id: u16,
    icon: HICON,
    look: BatteryLook,
    tooltip: String,
}

thread_local! {
    /// When the service must have stopped, once Windows ends the session.
    static LEAVING_BY: Cell<Option<Instant>> = const { Cell::new(None) };
    static GAMEPADS: RefCell<Option<crate::gamepads::Gamepads>> = const { RefCell::new(None) };
    static TRAY: Cell<Option<Tray>> = const { Cell::new(None) };
    static NOTICE_ICONS: RefCell<VecDeque<HICON>> = const { RefCell::new(VecDeque::new()) };
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static CHANNEL: RefCell<Option<Channel>> = const { RefCell::new(None) };
    /// Whether anyone may be looking at the screen: the level meters are measured only then.
    static SCREEN: Cell<Screen> = Cell::new(Screen::default());
    static PROFILES: RefCell<Option<Profiles>> = const { RefCell::new(None) };
    static DEVICES: RefCell<Option<DeviceThread>> = const { RefCell::new(None) };
    static BATTERIES: RefCell<Option<Batteries>> = const { RefCell::new(None) };
    static WEBCAMS: RefCell<Option<Webcams>> = const { RefCell::new(None) };
    static COOLING: RefCell<Option<Cooling>> = const { RefCell::new(None) };
    static LAMPS: RefCell<Option<Lamps>> = const { RefCell::new(None) };
    static MATCHES: RefCell<Option<Matches>> = const { RefCell::new(None) };
    static HABITS: Cell<Habits> = Cell::new(Habits::default());
    static MIXING: RefCell<Option<Mixing>> = const { RefCell::new(None) };
    static EQUALIZER: RefCell<Option<Headphones>> = const { RefCell::new(None) };
    static DECKS: RefCell<Option<Decks>> = const { RefCell::new(None) };
    /// The microphone is muted, as the decks were last told.
    static DECKS_MUTED: Cell<bool> = const { Cell::new(false) };
    static PLUGGED: RefCell<Option<Plugged>> = const { RefCell::new(None) };
    static MICE: RefCell<Option<Mice>> = const { RefCell::new(None) };
    static KEYBOARDS: RefCell<Option<Keyboards>> = const { RefCell::new(None) };
    /// The profiles the keyboards play by themselves.
    static ONBOARD: RefCell<Option<OnboardProfiles>> = const { RefCell::new(None) };
    static WIRELESS_HEADSET: RefCell<Option<WirelessHeadset>> = const { RefCell::new(None) };
    static LIGHT_SYNC: RefCell<Option<LightSync>> = const { RefCell::new(None) };
    static CASE_LIGHTS: RefCell<Option<CaseLights>> = const { RefCell::new(None) };
    static LOGITECH: RefCell<Option<Logitech>> = const { RefCell::new(None) };
    static ROOMS: RefCell<Rooms> = RefCell::new(Rooms::default());
    static GAMES: RefCell<Option<GameProfiles>> = const { RefCell::new(None) };
    static ACTIONS: RefCell<Option<Actions>> = const { RefCell::new(None) };
    static SOUNDS: RefCell<Option<Soundboard>> = const { RefCell::new(None) };
    static TUNED: RefCell<Option<TunedKeyboards>> = const { RefCell::new(None) };
    /// Windows says which window comes to the front; null when nobody needs it.
    static FRONT_HOOK: Cell<HWINEVENTHOOK> = const { Cell::new(ptr::null_mut()) };
    /// The keys are read, for a lighting that reacts to them.
    static KEYS_READ: Cell<bool> = const { Cell::new(false) };
    static KEYS_HELD: RefCell<Held> = RefCell::new(Held::default());
    /// The battery icons in the tray.
    static BATTERY_ICONS: RefCell<Vec<ShownBattery>> = const { RefCell::new(Vec::new()) };
    /// Windows may still list battery icons, of this run or an earlier one.
    static BATTERY_ICONS_REMEMBERED: Cell<bool> = const { Cell::new(true) };
    /// The batteries written in the taskbar instead (an option).
    static TASKBAR: RefCell<Option<Taskbar>> = const { RefCell::new(None) };
    /// Why the wireless devices will be looked for when BATTERY_SCAN_TIMER fires (for the log).
    static SCAN_REASON: Cell<&'static str> = const { Cell::new("") };
    static SLOW_TIMER_ON: Cell<bool> = const { Cell::new(false) };
    /// A menu is open: a second click on the icon must not open another one inside it.
    static MENU_OPEN: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` on the app, unless it is already in use further up this thread's stack.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs `f` on the local channel, if it is open (and not in use further up the stack).
fn with_channel<R>(f: impl FnOnce(&mut Channel) -> R) -> Option<R> {
    CHANNEL.with(|channel| channel.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs `f` on the profiles, if their thread runs (and they are not in use further up the stack).
fn with_profiles<R>(f: impl FnOnce(&mut Profiles) -> R) -> Option<R> {
    PROFILES.with(|profiles| profiles.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs `f` on the batteries, if they are watched (and not in use further up the stack).
fn with_batteries<R>(f: impl FnOnce(&mut Batteries) -> R) -> Option<R> {
    BATTERIES.with(|batteries| batteries.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs `f` on the devices plugged in, if they are followed (and not in use further up the stack).
fn with_plugged<R>(f: impl FnOnce(&mut Plugged) -> R) -> Option<R> {
    PLUGGED.with(|plugged| plugged.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs `f` on the mice, if their thread runs (and they are not in use further up the stack).
fn with_mice<R>(f: impl FnOnce(&mut Mice) -> R) -> Option<R> {
    MICE.with(|mice| mice.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs `f` on the keyboards, if their thread runs (and they are not in use further up the stack).
fn with_keyboards<R>(f: impl FnOnce(&mut Keyboards) -> R) -> Option<R> {
    KEYBOARDS.with(|keyboards| keyboards.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs `f` on the wireless headset's settings, if the devices' thread runs (and they are not in
/// use further up the stack).
fn with_lamps<R>(f: impl FnOnce(&Lamps) -> R) -> Option<R> {
    LAMPS.with(|lamps| lamps.try_borrow().ok()?.as_ref().map(f))
}

fn with_matches<R>(f: impl FnOnce(&mut Matches) -> R) -> Option<R> {
    MATCHES.with(|matches| matches.try_borrow_mut().ok()?.as_mut().map(f))
}

fn with_equalizer<R>(f: impl FnOnce(&mut Headphones) -> R) -> Option<R> {
    EQUALIZER.with(|equalizer| equalizer.try_borrow_mut().ok()?.as_mut().map(f))
}

fn with_cooling<R>(f: impl FnOnce(&Cooling) -> R) -> Option<R> {
    COOLING.with(|cooling| cooling.try_borrow().ok()?.as_ref().map(f))
}

fn with_decks<R>(f: impl FnOnce(&Decks) -> R) -> Option<R> {
    DECKS.with(|decks| decks.try_borrow().ok()?.as_ref().map(f))
}

fn with_mixing<R>(f: impl FnOnce(&mut Mixing) -> R) -> Option<R> {
    MIXING.with(|mixing| mixing.try_borrow_mut().ok()?.as_mut().map(f))
}

fn with_light_sync<R>(f: impl FnOnce(&mut LightSync) -> R) -> Option<R> {
    LIGHT_SYNC.with(|sync| sync.try_borrow_mut().ok()?.as_mut().map(f))
}

fn with_case_lights<R>(f: impl FnOnce(&mut CaseLights) -> R) -> Option<R> {
    CASE_LIGHTS.with(|lights| lights.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Has every device follow what the user chose for all of them, or show its own light.
fn follow_light_sync() {
    let Some(sync) = with_light_sync(|light| light.get().clone()) else {
        return;
    };
    with_lamps(|lamps| lamps.set_shared(sync.on.then_some(sync.look)));
    with_mice(|mice| mice.set_sync(&sync));
    with_keyboards(|keyboards| keyboards.set_sync(&sync));
    with_logitech(|logitech| logitech.set_sync(&sync));
    let own = with_case_lights(|lights| lights.get().clone()).unwrap_or_default();
    with_cooling(|cooling| cooling.set_lights(Chosen { sync, own }));
}

/// The user lights this device by itself: it keeps that, and no longer follows the others.
fn leave_light_sync(device: &str) {
    if with_light_sync(|light| light.leave_out(device)).unwrap_or(false) {
        follow_light_sync();
    }
}

fn lights_state() -> LightsState {
    let Some(sync) = with_light_sync(|light| light.get().clone()) else {
        return LightsState::default();
    };
    let look = &sync.look;
    let mut devices = with_keyboards(|keyboards| keyboards.followers(look)).unwrap_or_default();
    devices.extend(with_mice(|mice| mice.followers(look)).unwrap_or_default());
    devices.extend(with_logitech(|logitech| logitech.followers(look)).unwrap_or_default());
    devices.extend(with_cooling(|cooling| cooling.followers(look)).unwrap_or_default());
    let own = with_case_lights(|lights| lights.get().clone()).unwrap_or_default();
    let parts = with_cooling(Cooling::parts).unwrap_or_default();
    LightsState {
        sync,
        devices,
        own,
        parts,
    }
}

fn with_logitech<R>(f: impl FnOnce(&mut Logitech) -> R) -> Option<R> {
    LOGITECH.with(|logitech| logitech.try_borrow_mut().ok()?.as_mut().map(f))
}

fn with_wireless_headset<R>(f: impl FnOnce(&mut WirelessHeadset) -> R) -> Option<R> {
    WIRELESS_HEADSET.with(|headset| headset.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs `f` on the batteries in the taskbar (unless in use further up the stack).
fn with_taskbar<R>(f: impl FnOnce(&mut Taskbar) -> R) -> Option<R> {
    TASKBAR.with(|taskbar| taskbar.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs `f` on the programs' profiles, if the devices' thread runs (and they are not in use
/// further up the stack).
fn with_games<R>(f: impl FnOnce(&mut GameProfiles) -> R) -> Option<R> {
    GAMES.with(|games| games.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs `f` on the soundboard (unless in use further up the stack).
fn with_sounds<R>(f: impl FnOnce(&mut Soundboard) -> R) -> Option<R> {
    SOUNDS.with(|sounds| sounds.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs `f` on the user's actions (unless in use further up the stack).
fn with_actions<R>(f: impl FnOnce(&mut Actions) -> R) -> Option<R> {
    ACTIONS.with(|actions| actions.try_borrow_mut().ok()?.as_mut().map(f))
}

fn with_onboard<R>(f: impl FnOnce(&OnboardProfiles) -> R) -> Option<R> {
    ONBOARD.with(|onboard| onboard.try_borrow().ok()?.as_ref().map(f))
}

fn with_tuned<R>(f: impl FnOnce(&mut TunedKeyboards) -> R) -> Option<R> {
    TUNED.with(|tuned| tuned.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Starts the app, shows the icons and handles their events until "Quit" (or the end of the
/// session). `demo_batteries`: made-up batteries instead of the devices'.
pub fn run(demo_batteries: bool) -> io::Result<()> {
    felt::offer();
    // SAFETY: no pointer (the constant is a pseudo-handle); called before any window exists.
    // A failure (awareness already set) only means a scaled icon.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let window = create_window()?;
    let message_name = wide("TaskbarCreated");
    // SAFETY: `message_name` is a NUL-terminated UTF-16 buffer that lives until the end of the call.
    let taskbar_created = unsafe { RegisterWindowMessageW(message_name.as_ptr()) };
    TRAY.set(Some(Tray {
        window,
        icon: ptr::null_mut(),
        look: None,
        taskbar_created,
        device_notification: watch_hid_arrivals(window),
        display_notification: 0,
        session_notification: false,
    }));
    watch_screen(window);
    GAMEPADS.with_borrow_mut(|pads| *pads = Some(crate::gamepads::Gamepads::start(SCREEN.get().seen())));
    let meters_wanted = Arc::new(AtomicBool::new(false));
    let levels_wanted = Arc::new(AtomicBool::new(false));
    let (app, notices) = App::start(
        wake_for(window, VOICE_MESSAGE),
        Arc::clone(&meters_wanted),
        Arc::clone(&levels_wanted),
    );
    HABITS.set(crate::habits::load());
    MIXING.set(Some(Mixing::start()));
    EQUALIZER.set(Some(Headphones::start(wake_for(window, EQUALIZER_MESSAGE))));
    let view = with_profile_line(app.view());
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    open_channel(window, meters_wanted, levels_wanted);
    let _audio_watch = rigsapp_audio::DeviceWatch::with_wake(wake_for(window, AUDIO_INVENTORY_MESSAGE))
        .map_err(|error| log::line(format_args!("Cannot watch the audio inventory: {error}")));
    let battery_notices = start_devices(window, demo_batteries);
    start_actions(window);
    follow_front();
    hour_changed(window);
    start_taskbar(window);
    // At sign-in the taskbar may not exist yet: "TaskbarCreated" will tell when it does.
    match show_icon(&view, true) {
        Ok(()) => {}
        Err(error) => log::line(format_args!(
            "Tray icon not shown yet ({error}): waiting for the taskbar."
        )),
    }
    show_battery_icons(true);
    forget_other_versions();
    update_slow_timer(window);
    notify(&notices);
    notify(&battery_notices);
    if !demo_batteries {
        updates::start(wake_for(window, UPDATE_MESSAGE));
        crate::settings_copy::when_due();
    }
    let result = message_loop();
    GAMEPADS.with_borrow_mut(Option::take);
    // Normally done in WM_DESTROY; here if the loop ended otherwise.
    close_channel();
    stop_devices();
    stop_app();
    result
}

/// The user's actions and macros, to those that put them in a device.
fn give_library(library: &Library) {
    with_mice(|mice| mice.set_library(library.clone()));
    with_tuned(|tuned| tuned.set_library(library.clone()));
}

/// Has the keys of the user's actions do what they chose.
fn start_actions(window: HWND) {
    let hands = Arc::new(WindowsHands::new(window));
    let actions = Actions::start(hands, wake_for(window, ACTIONS_MESSAGE));
    give_library(actions.library());
    ACTIONS.with(|cell| *cell.borrow_mut() = Some(actions));
    let hands = Arc::new(WindowsHands::new(window));
    SOUNDS.set(Some(Soundboard::start(hands, wake_for(window, SOUNDS_MESSAGE))));
}

/// The macros that play stop, and their keys are let go.
fn stop_actions() {
    let actions = ACTIONS.with(|actions| actions.try_borrow_mut().ok().and_then(|mut actions| actions.take()));
    if let Some(mut actions) = actions {
        actions.stop();
    }
    if let Some(mut sounds) = SOUNDS.take() {
        sounds.shutdown();
    }
}

/// Who hears a sound that starts now.
fn sound_listeners(only_me: bool) -> Listeners<impl FnOnce() -> Result<DeviceInfo, String>> {
    Listeners {
        on_air: with_app(|app| app.on_air()).unwrap_or(false),
        only_me,
        headset: || with_app(|app| app.headset_output()).unwrap_or_else(|| Err("Rigsapp is busy".to_owned())),
    }
}

/// Gives the microphone its part of what the soundboard does.
fn follow_sounds(commands: Result<Vec<BoardCommand>, String>) -> Result<(), String> {
    for command in commands? {
        with_app(|app| app.sound(command));
    }
    Ok(())
}

/// A shortcut or a button asked for a sound: what kept it from playing is notified.
fn sound_asked(commands: Result<Vec<BoardCommand>, String>) {
    let played = follow_sounds(commands);
    refresh();
    if let Err(error) = played {
        log::line(format_args!("Soundboard: {error}."));
        notify(&[Notice::failed(pick("Sound not played", "Son non joué"), &error)]);
    }
}

fn sounds_finished() {
    for ((client, id), body) in with_sounds(Soundboard::take_news).unwrap_or_default() {
        with_channel(|channel| channel.reply(client, id, body));
    }
    let started = with_sounds(Soundboard::take_started).unwrap_or_default();
    for error in started.failed {
        sound_asked(Err(error));
    }
    sound_asked(Ok(started.commands));
}

/// Writes the batteries in the taskbar, if the user chose it.
fn start_taskbar(window: HWND) {
    let mut taskbar = Taskbar::new(window, TASKBAR_MESSAGE, TRAY_MESSAGE);
    match taskbar::load() {
        Ok(true) => {
            if let Err(error) = taskbar.start() {
                log::line(format_args!("Batteries not written in the taskbar: {error}."));
            }
        }
        Ok(false) => {}
        Err(error) => log::line(format_args!("Tray settings not read, batteries as icons: {error}")),
    }
    TASKBAR.with(|cell| *cell.borrow_mut() = Some(taskbar));
}

/// Writes the batteries in the taskbar, or gives each its icon again, and remembers it.
fn set_taskbar_battery(on: bool) -> Result<(), String> {
    let failed = |error: io::Error| {
        log::line(format_args!("Batteries in the taskbar could not be changed: {error}"));
        format!("the batteries in the taskbar could not be changed: {error}")
    };
    taskbar::save(on).map_err(failed)?;
    with_taskbar(|taskbar| {
        if on == taskbar.is_on() {
            return Ok(());
        }
        log::line(format_args!(
            "Batteries in the taskbar: {}.",
            if on { "on" } else { "off" }
        ));
        if on {
            taskbar.start()
        } else {
            taskbar.stop();
            Ok(())
        }
    })
    .unwrap_or(Ok(()))
    .map_err(failed)
}

/// Wakes this thread from any thread with `message`, posted to the window (never sent: the
/// caller never waits for this thread, so it cannot block it).
fn wake_for(window: HWND, message: u32) -> Wake {
    // A window handle is a number for Windows to look up, not memory: it may cross threads.
    let handle = window as isize;
    Arc::new(move || {
        // SAFETY: no pointer is dereferenced; posting to a window that no longer exists fails
        // harmlessly.
        unsafe { PostMessageW(handle as HWND, message, 0, 0) };
    })
}

/// Opens the local channel; without it the menu still works (the log says why).
fn open_channel(window: HWND, meters_wanted: Arc<AtomicBool>, levels_wanted: Arc<AtomicBool>) {
    let opened = rigsapp_ipc::service_pipe_name().and_then(|name| {
        Channel::start(&name, wake_for(window, CHANNEL_MESSAGE), meters_wanted, levels_wanted)
            .map(|channel| (name, channel))
    });
    match opened {
        Ok((name, channel)) => {
            log::line(format_args!("Local channel open: {name}."));
            let mut channel = channel;
            channel.set_screen_seen(SCREEN.get().seen());
            CHANNEL.with(|cell| *cell.borrow_mut() = Some(channel));
        }
        Err(error) => log::line(format_args!(
            "Local channel not opened ({error}): the CLI cannot reach the service."
        )),
    }
}

/// Closes the local channel: the subscribers are told that the service stops, and what is
/// queued is sent first (half a second at most).
fn close_channel() {
    let channel = CHANNEL.with(|channel| channel.try_borrow_mut().ok().and_then(|mut channel| channel.take()));
    if let Some(channel) = &channel {
        channel.publish_stopping();
    }
    drop(channel);
}

/// Starts the devices' thread, which applies the profiles and reads the batteries; without it
/// the menu lists the profiles, but choosing one does nothing, and no battery is shown (the log
/// says why). `demo_batteries`: made-up batteries instead of the devices'; what they call for
/// is returned.
fn start_devices(window: HWND, demo_batteries: bool) -> Vec<Notice> {
    if !demo_batteries {
        WEBCAMS.set(Some(Webcams::start({
            let wake = wake_for(window, WEBCAM_MESSAGE);
            move || wake()
        })));
        let cooling = Cooling::start(wake_for(window, COOLING_MESSAGE));
        cooling.screen_seen(SCREEN.get().seen());
        COOLING.set(Some(cooling));
        LAMPS.set(Some(Lamps::start(wake_for(window, LAMPS_MESSAGE))));
        MATCHES.set(Some(Matches::new(wake_for(window, MATCH_MESSAGE))));
        let hands = Arc::new(WindowsHands::new(window));
        DECKS.set(Some(Decks::start(
            wake_for(window, DECKS_MESSAGE),
            hands,
            SCREEN.get().seen(),
        )));
    }
    let tuned = TunedKeyboards::new(wake_for(window, TUNED_MESSAGE), SCREEN.get().seen());
    TUNED.with(|cell| *cell.borrow_mut() = Some(tuned));
    match DeviceThread::start() {
        Ok(thread) => {
            let light_sync = LightSync::load();
            let profiles = Profiles::start(thread.queue(), wake_for(window, DEVICES_MESSAGE));
            PROFILES.with(|cell| *cell.borrow_mut() = Some(profiles));
            let plugged = Plugged::start(thread.queue(), wake_for(window, PLUGGED_MESSAGE));
            PLUGGED.with(|cell| *cell.borrow_mut() = Some(plugged));
            let mice = Mice::start(thread.queue(), wake_for(window, MOUSE_MESSAGE));
            MICE.with(|cell| *cell.borrow_mut() = Some(mice));
            let mut keyboards = Keyboards::start(thread.queue(), wake_for(window, KEYBOARD_MESSAGE));
            keyboards.screen_seen(SCREEN.get().seen());
            KEYBOARDS.with(|cell| *cell.borrow_mut() = Some(keyboards));
            let onboard = OnboardProfiles::start(thread.queue(), wake_for(window, ONBOARD_MESSAGE));
            ONBOARD.with(|cell| *cell.borrow_mut() = Some(onboard));
            let headset = WirelessHeadset::start(thread.queue(), wake_for(window, HEADSET_MESSAGE));
            WIRELESS_HEADSET.with(|cell| *cell.borrow_mut() = Some(headset));
            let games = GameProfiles::new(thread.queue(), wake_for(window, GAMES_MESSAGE));
            GAMES.with(|cell| *cell.borrow_mut() = Some(games));
            follow_habits();
            if !demo_batteries {
                let batteries = Batteries::start(thread.queue(), wake_for(window, BATTERY_MESSAGE));
                BATTERIES.with(|cell| *cell.borrow_mut() = Some(batteries));
                // After the batteries: their listeners are ready when the buttons speak.
                let hands = Arc::new(WindowsHands::new(window));
                let mut logitech = Logitech::start(thread.queue(), wake_for(window, LOGITECH_MESSAGE), hands);
                logitech.screen_seen(SCREEN.get().seen());
                logitech.set_sync(light_sync.get());
                logitech.scan();
                LOGITECH.with(|cell| *cell.borrow_mut() = Some(logitech));
            }
            LIGHT_SYNC.with(|cell| *cell.borrow_mut() = Some(light_sync));
            CASE_LIGHTS.set(Some(CaseLights::load()));
            follow_light_sync();
            DEVICES.with(|cell| *cell.borrow_mut() = Some(thread));
        }
        Err(error) => log::line(format_args!(
            "Profiles and batteries unavailable: the devices' thread did not start ({error})."
        )),
    }
    if !demo_batteries {
        return Vec::new();
    }
    let (batteries, notices) = Batteries::demo(wake_for(window, BATTERY_MESSAGE));
    BATTERIES.with(|cell| *cell.borrow_mut() = Some(batteries));
    notices
}

/// Writes the mouse's and the keyboard's last changes, waits for the device job under way (a
/// write is never cut short), stops the devices' thread, then puts back the receivers'
/// notification flags.
fn stop_devices() {
    // First: whatever happens next, the PC stays cool.
    if let Some(cooling) = COOLING.take() {
        cooling.shutdown();
    }
    if let Some(lamps) = LAMPS.take() {
        lamps.shutdown();
    }
    if let Some(decks) = DECKS.take() {
        decks.shutdown();
    }
    drop(WEBCAMS.take());
    stop_actions();
    flush_mouse_changes();
    flush_keyboard_changes();
    if let Some(Some(written)) = with_logitech(Logitech::flush) {
        let _ = written.recv_timeout(at_most(KEYBOARD_FLUSH_WAIT));
    }
    watch_front(false);
    undo_game_profile();
    if KEYS_READ.get() {
        read_keys(false);
    }
    let tuned = TUNED.with(|tuned| tuned.try_borrow_mut().ok().and_then(|mut tuned| tuned.take()));
    if let Some(mut tuned) = tuned {
        tuned.shutdown();
    }
    let thread = DEVICES.with(|thread| thread.try_borrow_mut().ok().and_then(|mut thread| thread.take()));
    if let Some(mut thread) = thread {
        thread.stop();
    }
    let logitech = LOGITECH.with(|logitech| logitech.try_borrow_mut().ok().and_then(|mut logitech| logitech.take()));
    if let Some(mut logitech) = logitech {
        logitech.shutdown();
    }
    let profiles = PROFILES.with(|profiles| profiles.try_borrow_mut().ok().and_then(|mut profiles| profiles.take()));
    drop(profiles);
    let plugged = PLUGGED.with(|plugged| plugged.try_borrow_mut().ok().and_then(|mut plugged| plugged.take()));
    drop(plugged);
    let mice = MICE.with(|mice| mice.try_borrow_mut().ok().and_then(|mut mice| mice.take()));
    drop(mice);
    let keyboards = KEYBOARDS.with(|keyboards| {
        keyboards
            .try_borrow_mut()
            .ok()
            .and_then(|mut keyboards| keyboards.take())
    });
    drop(keyboards);
    drop(ONBOARD.with(|onboard| onboard.try_borrow_mut().ok().and_then(|mut onboard| onboard.take())));
    let batteries = BATTERIES.with(|batteries| {
        batteries
            .try_borrow_mut()
            .ok()
            .and_then(|mut batteries| batteries.take())
    });
    if let Some(mut batteries) = batteries {
        batteries.shutdown();
    }
}

/// `wait`, or what is left of it when Windows is ending the session.
fn at_most(wait: Duration) -> Duration {
    match LEAVING_BY.get() {
        Some(by) => wait.min(by.saturating_duration_since(Instant::now())),
        None => wait,
    }
}

/// The changes to a mouse that wait for the write timer are written now (Quit, end of the
/// session), and the service waits for them and for the writes already handed to the devices'
/// thread (10 s at most).
fn flush_mouse_changes() {
    let Some(Some(written)) = with_mice(Mice::flush) else {
        return;
    };
    log::line("Mouse: writing the last changes before stopping.");
    if written.recv_timeout(at_most(MOUSE_FLUSH_WAIT)).is_err() {
        log::line("Mouse: the last changes were not all written in time.");
    }
    // The log says what was written.
    with_mice(Mice::take_finished);
}

/// The same for a keyboard's colours (and the brightness Rigsapp remembers).
fn flush_keyboard_changes() {
    let Some(Some(stored)) = with_keyboards(Keyboards::flush) else {
        return;
    };
    log::line("Keyboard: storing the last changes before stopping.");
    if stored.recv_timeout(at_most(KEYBOARD_FLUSH_WAIT)).is_err() {
        log::line("Keyboard: the last changes were not all stored in time.");
    }
    // The log says what was stored.
    with_keyboards(Keyboards::take_finished);
}

/// What the profile of the program in front changed is put back before stopping.
fn undo_game_profile() {
    let games = GAMES.with(|games| games.try_borrow_mut().ok().and_then(|mut games| games.take()));
    let Some(mut games) = games else { return };
    if let Some(undone) = games.stop()
        && undone.recv_timeout(at_most(GAME_UNDO_WAIT)).is_err()
    {
        log::line("The usual settings were not all put back in time.");
    }
    // The log says what was.
    games.take_finished();
    follow_room(games.take_steps());
}

/// Asks Windows to report HID devices plugged in to the window (WM_DEVICECHANGE); null if it
/// cannot: the keyboard's colours are then not applied again when it comes back.
fn watch_hid_arrivals(window: HWND) -> HDEVNOTIFY {
    let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
        dbcc_size: size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
        dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE,
        dbcc_classguid: HID_INTERFACE,
        ..Default::default()
    };
    // SAFETY: `filter` is a filled DEV_BROADCAST_DEVICEINTERFACE_W that lives until the end of
    // the call (Windows copies what it needs); `window` is alive.
    let handle =
        unsafe { RegisterDeviceNotificationW(window, (&raw const filter).cast(), DEVICE_NOTIFY_WINDOW_HANDLE) };
    if handle.is_null() {
        log::line(format_args!(
            "Devices plugged in will not be noticed: {}",
            io::Error::last_os_error()
        ));
    }
    handle
}

fn unwatch_hid_arrivals() {
    let Some(mut tray) = TRAY.get() else {
        return;
    };
    if !tray.device_notification.is_null() {
        // SAFETY: the handle came from RegisterDeviceNotificationW and is unregistered once.
        unsafe { UnregisterDeviceNotification(tray.device_notification) };
        tray.device_notification = ptr::null_mut();
        TRAY.set(Some(tray));
    }
}

/// Asks Windows to report to the window when the session is locked or disconnected, and when
/// the display goes off: no one sees the level meters then. Without it the levels are measured
/// whenever a program shows a meter (the log says why).
fn watch_screen(window: HWND) {
    // SAFETY: no pointer; `window` is alive and unregistered in `unwatch_screen`.
    let session = unsafe { WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) } != 0;
    if !session {
        log::line(format_args!(
            "Session locks will not be noticed: {}",
            io::Error::last_os_error()
        ));
    }
    let setting = GUID_CONSOLE_DISPLAY_STATE;
    // SAFETY: `setting` lives until the end of the call (Windows copies it); `window` is alive.
    // Windows sends the display's current state at once (WM_POWERBROADCAST), then each change.
    let display = unsafe { RegisterPowerSettingNotification(window, &raw const setting, DEVICE_NOTIFY_WINDOW_HANDLE) };
    if display == 0 {
        log::line(format_args!(
            "The display going off will not be noticed: {}",
            io::Error::last_os_error()
        ));
    }
    if let Some(mut tray) = TRAY.get() {
        tray.session_notification = session;
        tray.display_notification = display;
        TRAY.set(Some(tray));
    }
}

fn unwatch_screen() {
    let Some(mut tray) = TRAY.get() else {
        return;
    };
    if tray.session_notification {
        // SAFETY: registered for this window in `watch_screen`, unregistered once.
        unsafe { WTSUnRegisterSessionNotification(tray.window) };
        tray.session_notification = false;
    }
    if tray.display_notification != 0 {
        // SAFETY: the handle came from RegisterPowerSettingNotification and is unregistered once.
        unsafe { UnregisterPowerSettingNotification(tray.display_notification) };
        tray.display_notification = 0;
    }
    TRAY.set(Some(tray));
}

/// The display's state from a `PBT_POWERSETTINGCHANGE` broadcast, if that is what it carries.
///
/// # Safety
///
/// `lparam` must be the `lparam` of a `WM_POWERBROADCAST` whose `wparam` is
/// `PBT_POWERSETTINGCHANGE`: a pointer to a `POWERBROADCAST_SETTING`.
unsafe fn display_state(lparam: LPARAM) -> Option<u32> {
    let setting = lparam as *const POWERBROADCAST_SETTING;
    if setting.is_null() {
        return None;
    }
    // SAFETY: the caller guarantees a valid POWERBROADCAST_SETTING, alive for the message.
    let header = unsafe { &*setting };
    if !same_guid(&header.PowerSetting, &GUID_CONSOLE_DISPLAY_STATE) || (header.DataLength as usize) < size_of::<u32>()
    {
        return None;
    }
    // SAFETY: `DataLength` bytes follow `Data` (checked above: at least a u32); they may not be
    // aligned.
    Some(unsafe { (&raw const header.Data).cast::<u32>().read_unaligned() })
}

/// windows-sys' GUID has no `==`.
fn same_guid(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

/// Whether anyone may be looking at the screen changed: the level meters follow.
fn screen_changed(screen: Screen) {
    SCREEN.set(screen);
    GAMEPADS.with_borrow_mut(|pads| {
        if let Some(pads) = pads {
            pads.visible(screen.seen())
        }
    });
    match screen.why_unseen() {
        Some(why) => log::line(format_args!("Screen unseen ({why}): no levels measured.")),
        None => log::line("Screen seen again."),
    }
    with_channel(|channel| channel.set_screen_seen(screen.seen()));
    with_tuned(|tuned| tuned.screen_seen(screen.seen() || !HABITS.get().screens_rest));
    with_keyboards(|keyboards| keyboards.screen_seen(screen.seen()));
    with_logitech(|logitech| logitech.screen_seen(screen.seen()));
    with_cooling(|cooling| cooling.screen_seen(screen.seen()));
    with_decks(|decks| decks.send(DeckJob::Seen(screen.seen())));
    follow_lights();
}

/// Tells those that do something by themselves whether they may.
fn follow_habits() {
    let habits = HABITS.get();
    with_decks(|decks| decks.send(DeckJob::Swipes(habits.deck_swipe)));
    with_tuned(|tuned| tuned.screen_seen(SCREEN.get().seen() || !habits.screens_rest));
    if !habits.windows_key_held {
        windows_key::follow(false);
    }
    follow_front();
    with_games(|games| {
        games.set_alone(habits.profiles_alone);
        games.look(store_keyboard_changes)
    });
}

/// The PC goes off or sleeps: so do the lamps, if the user wants it.
fn lamps_off() {
    if HABITS.get().lamps_off {
        with_lamps(|lamps| lamps.turn_off(at_most(LAMPS_OFF_WAIT)));
    }
}

/// Watches the program in front while something depends on it: a keyboard's setups, or a
/// profile made for a program.
fn follow_front() {
    let wanted = HABITS.get().windows_key_held
        || with_tuned(|tuned| tuned.is_present()).unwrap_or(false)
        || with_decks(Decks::follows_programs).unwrap_or(false)
        || follow_matches()
        || rigsapp_devices::profiles::any_for_a_program();
    watch_front(wanted);
}

/// Matches are followed as long as a keyboard or its small screen shows them, which is the answer.
fn follow_matches() -> bool {
    let mut wanted = with_keyboards(|keyboards| keyboards.wanted_matches()).unwrap_or_default();
    if with_tuned(|tuned| tuned.wants_matches()).unwrap_or(false) {
        // The page of the small screen shows any of them.
        wanted.extend(Game::ALL);
    }
    if with_matches(|matches| matches.want(&wanted)).unwrap_or(false) {
        show_match(None);
    }
    !wanted.is_empty()
}

fn show_match(game: Option<&Match>) {
    with_keyboards(|keyboards| keyboards.play_match(game));
    with_tuned(|tuned| tuned.play_match(game));
}

/// The profiles' files changed, or may have.
fn profiles_changed() {
    follow_front();
    if FRONT_HOOK.get().is_null() {
        // No profile is for a program any more: the last one's is undone.
        with_games(|games| games.look(store_keyboard_changes));
    } else {
        front_settled();
        with_games(|games| games.look(store_keyboard_changes));
    }
    if let Some(tray) = TRAY.get() {
        wait_for_the_hour(tray.window);
    }
}

/// The hour may be another: a profile begins or ends.
fn hour_changed(window: HWND) {
    with_games(|games| games.look(store_keyboard_changes));
    wait_for_the_hour(window);
}

/// Waits for the next moment a profile begins or ends by itself; for nothing when none does.
fn wait_for_the_hour(window: HWND) {
    let (now, _) = rigsapp_core::local_time::now();
    match rigsapp_devices::profiles::next_change(crate::games::minute_now()) {
        Some(minutes) => {
            // A second later: a timer may fire a little early.
            let delay = u32::from(minutes) * 60_000 - u32::from(now.second.min(59)) * 1000 + 1000;
            // SAFETY: our own window; the same timer starts again.
            unsafe { SetTimer(window, HOURS_TIMER, delay, None) };
        }
        // SAFETY: our own window; not running, nothing happens.
        None => unsafe {
            KillTimer(window, HOURS_TIMER);
        },
    }
}

/// What a profile sets besides the devices.
fn follow_room(steps: Vec<Step>) {
    for step in steps {
        for error in ROOMS.with_borrow_mut(|rooms| rooms.follow(step, &ThisPc)) {
            log::line(format_args!("A profile's setting was left as it was: {error}."));
        }
    }
}

struct ThisPc;

impl crate::room::Home for ThisPc {
    fn now(&self) -> Room {
        let output = with_app(|app| app.headset_output()).and_then(Result::ok);
        let volume = output.and_then(|output| rigsapp_audio::device_volume(&output.id).ok());
        let headset = HeadsetSettings {
            volume: volume.map(|volume| volume.level),
            bands: with_equalizer(|headphones| headphones.bands()).flatten(),
        };
        Room {
            headset: Some(headset),
            lights: with_light_sync(|light| LightsSettings {
                together: light.get().on,
            }),
        }
    }

    fn put(&self, room: &Room, keep: bool) -> Vec<String> {
        let mut errors = Vec::new();
        let HeadsetSettings { volume, bands } = room.headset.clone().unwrap_or_default();
        if let Some(level) = volume {
            let output = with_app(|app| app.headset_output()).unwrap_or_else(|| Err("no sound".to_owned()));
            let set = output.and_then(|output| {
                rigsapp_audio::set_device_volume(&output.id, level).map_err(|error| error.to_string())
            });
            errors.extend(set.err().map(|error| format!("the volume ({error})")));
        }
        if let Some(bands) = bands {
            let set = with_equalizer(|headphones| {
                if keep {
                    headphones.keep_bands(bands)
                } else {
                    headphones.set_for_now(bands)
                }
            });
            let set = set.unwrap_or_else(|| Err("not started".to_owned()));
            errors.extend(set.err().map(|error| format!("the equalizer ({error})")));
        }
        if let Some(LightsSettings { together }) = room.lights {
            let set = with_light_sync(|light| {
                if keep {
                    let sync = Sync {
                        on: together,
                        ..light.get().clone()
                    };
                    light.set(sync)
                } else {
                    Ok(light.set_for_now(together))
                }
            });
            match set {
                Some(Ok(true)) => follow_light_sync(),
                Some(Ok(false)) => {}
                Some(Err(error)) => errors.push(error),
                None => errors.push("the shared light (no device)".to_owned()),
            }
        }
        errors
    }
}

/// Has Windows say which window comes to the front (or no longer): only while a keyboard may
/// have a setup for a game, or a profile is for one. Nothing is loaded into the other programs (`WINEVENT_OUTOFCONTEXT`)
/// and no key nor click is seen: the event only names a window.
fn watch_front(wanted: bool) {
    let hook = FRONT_HOOK.get();
    if wanted == !hook.is_null() {
        return;
    }
    if wanted {
        // SAFETY: no module (the callback is ours, called on this thread by its message loop);
        // the callback has the signature Windows expects.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                ptr::null_mut(),
                Some(front_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if hook.is_null() {
            log::line("The program in front cannot be watched: no setup nor profile per game.");
        }
        FRONT_HOOK.set(hook);
        front_settled();
    } else {
        // SAFETY: a hook set by this thread, removed once.
        unsafe { UnhookWinEvent(hook) };
        FRONT_HOOK.set(ptr::null_mut());
    }
}

/// Called by the message loop when a window comes to the front.
extern "system" fn front_event(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _window: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if let Some(tray) = TRAY.get() {
        // SAFETY: our own window; another window soon after restarts the same timer.
        unsafe { SetTimer(tray.window, FRONT_TIMER, FRONT_DELAY_MS, None) };
    }
}

/// The program in front now is the one the keyboard follows.
fn front_settled() {
    let mut process = 0;
    // SAFETY: the window may be null or gone (then no process is given); `process` is a number
    // for Windows to fill.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &raw mut process) };
    if process == 0 {
        return;
    }
    let Ok(processes) = rigsapp_core::process_list::running_processes() else {
        return;
    };
    let Some(program) = processes.into_iter().find(|found| found.id == process) else {
        return;
    };
    if program.name.eq_ignore_ascii_case(INTERFACE) {
        windows_key::follow(false);
        return;
    }
    with_tuned(|tuned| tuned.in_front(&program.name));
    with_matches(|matches| matches.in_front(&program.name));
    with_decks(|decks| decks.send(DeckJob::Front(program.name.clone())));
    with_games(|games| games.in_front(&program.name, store_keyboard_changes));
    if HABITS.get().windows_key_held {
        let has_profile = with_games(|games| games.current().is_some()).unwrap_or(false);
        let game = windows_key::is_a_game(&program.name, has_profile, windows_key::full_screen());
        windows_key::follow(game);
    }
}

/// Before a profile is applied: a keyboard's changes that wait are stored first, as they belong
/// to what it shows now.
fn store_keyboard_changes() {
    with_keyboards(Keyboards::profile_applying);
}

/// A program's profile was applied or undone.
fn games_finished() {
    let Some((any, notices)) = with_games(GameProfiles::take_finished) else {
        return;
    };
    if any {
        // The keyboards show other colours now, and the mice perhaps another profile.
        with_keyboards(Keyboards::profile_applied);
    }
    follow_room(with_games(GameProfiles::take_steps).unwrap_or_default());
    refresh();
    notify(&notices);
}

/// The key of one of the user's actions was pressed.
fn hotkey_pressed(id: usize) {
    let Some(trigger) = hands::trigger_of(id) else { return };
    match with_sounds(|sounds| sounds.pressed(trigger, sound_listeners(false))).flatten() {
        Some(commands) => sound_asked(commands),
        None => run_action(trigger),
    }
}

fn run_action(trigger: Trigger) {
    follow_action(with_actions(|actions| actions.pressed(trigger)).flatten());
}

/// The decks answered a client, or one of their keys asks for what only this thread does.
fn decks_finished() {
    let (replies, asked) = with_decks(Decks::take_finished).unwrap_or_default();
    for reply in replies {
        with_channel(|channel| channel.reply(reply.client, reply.id, reply.body));
    }
    for (action, grip) in asked {
        follow_action(with_actions(|actions| actions.run("Stream Deck", action, Source::Grip(grip))).flatten());
    }
    follow_front();
    refresh();
}

fn follow_action(asked: Option<Asked>) {
    match asked {
        Some(Asked::ToggleMicrophone) => {
            let notices = with_app(App::toggle_muted).unwrap_or_default();
            refresh();
            notify(&notices);
        }
        Some(Asked::ChangeVoice(voice)) => {
            let notices = with_app(|app| app.toggle_disguise(&voice)).unwrap_or_default();
            refresh();
            notify(&notices);
        }
        Some(Asked::ApplyProfile(name)) => {
            apply_profile(&name, false, Asker::Menu);
        }
        Some(Asked::PlaySound(sound)) => {
            if let Some(commands) = with_sounds(|sounds| sounds.toggle(&sound, sound_listeners(false))) {
                sound_asked(commands);
            }
        }
        Some(Asked::StopSounds) => sound_asked(Ok(with_sounds(Soundboard::stop_all).unwrap_or_default())),
        None => {}
    }
}

/// Has the devices' thread apply profile `name`; `false`: it does not run.
fn apply_profile(name: &str, store: bool, asker: Asker) -> bool {
    store_keyboard_changes();
    with_games(GameProfiles::replaced);
    with_profiles(|profiles| profiles.apply(name, store, asker)).is_some()
}

/// The keyboards' lighting follows the game in front, and the keys are read as long as it
/// reacts to them (and no longer).
fn follow_lights() {
    if let Some((device, light)) = with_tuned(TunedKeyboards::take_light).flatten() {
        with_keyboards(|keyboards| keyboards.game_light(&device, light.as_ref()));
    }
    with_games(|games| with_keyboards(|keyboards| keyboards.profile_lights(games.lights())));
    let wanted = with_keyboards(|keyboards| keyboards.wants_presses()).unwrap_or(false);
    if wanted != KEYS_READ.get() {
        read_keys(wanted);
    }
}

fn read_keys(wanted: bool) {
    let Some(tray) = TRAY.get() else { return };
    KEYS_READ.set(wanted);
    KEYS_HELD.with_borrow_mut(Held::clear);
    match key_presses::watch(tray.window, wanted) {
        Ok(()) if wanted => log::line("Keyboard lighting: it reacts to the keys, which are read from now on."),
        Ok(()) => log::line("Keyboard lighting: the keys are no longer read."),
        Err(error) => log::line(format_args!(
            "Keyboard lighting: the keys cannot be {}: {error}.",
            if wanted { "read" } else { "left alone" }
        )),
    }
}

/// A key went down or up, on any keyboard: only the lighting of that keyboard hears of it.
fn key_changed(lparam: LPARAM) {
    let Some((key, down)) = key_presses::read(lparam) else {
        return;
    };
    if !KEYS_HELD.with_borrow_mut(|held| held.change(key, down)) {
        return;
    }
    if let (Some(usage), Some(ids)) = (key_presses::usage(key), key_presses::keyboard_ids(key.keyboard)) {
        with_keyboards(|keyboards| keyboards.pressed(ids, usage));
    }
}

fn create_window() -> io::Result<HWND> {
    let class_name = wide("Rigsapp.Service");
    let title = wide("Rigsapp");
    // SAFETY: a null name asks for this program's own module, which stays loaded.
    let instance = unsafe { GetModuleHandleW(ptr::null()) };
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        lpszClassName: class_name.as_ptr(),
        ..Default::default()
    };
    // SAFETY: `class` and the class name it points to live until the end of the call (Windows
    // copies the class).
    if unsafe { RegisterClassW(&raw const class) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the class was just registered for this module; the strings live until the end of
    // the call; no parent, menu or creation data. Never shown: it only receives messages (not a
    // message-only window, which would miss the "TaskbarCreated" broadcast).
    let window = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            ptr::null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(window)
}

fn message_loop() -> io::Result<()> {
    let mut message = MSG::default();
    loop {
        // SAFETY: `message` is a MSG for Windows to fill; null window = every window of this thread.
        match unsafe { GetMessageW(&raw mut message, ptr::null_mut(), 0, 0) } {
            0 => return Ok(()), // WM_QUIT
            -1 => return Err(io::Error::last_os_error()),
            // SAFETY: `message` was just filled by GetMessageW.
            _ => unsafe {
                TranslateMessage(&raw const message);
                DispatchMessageW(&raw const message);
            },
        }
    }
}

extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        TRAY_MESSAGE => {
            // NOTIFYICON_VERSION_4: the event is in the low word of `lparam`, the icon's
            // position (where the menu opens, even when chosen with the keyboard) in `wparam`.
            // A click (or Enter) opens Rigsapp's window, a right click (or the menu key) the menu.
            let event = (lparam & 0xFFFF) as u32;
            match event {
                NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => {
                    let (x, y) = anchor(wparam);
                    open_interface(window, x, y);
                }
                WM_CONTEXTMENU => {
                    let (x, y) = anchor(wparam);
                    show_menu(window, x, y);
                }
                _ => {}
            }
            0
        }
        VOICE_MESSAGE => {
            let taken = with_app(|app| (app.handle_events(), app.take_meter(), app.take_levels()));
            if let Some(((notices, more_than_levels), meter, levels)) = taken {
                // 25 times a second while a level meter is on screen: the icon and the state
                // (read partly from files) are left alone when only the levels came.
                if more_than_levels {
                    if let Some((ended, on_air)) = with_app(|app| (app.take_ended_sounds(), app.on_air())) {
                        with_sounds(|sounds| sounds.left_the_microphone(&ended, on_air));
                    }
                    refresh();
                }
                notify(&notices);
                if let Some(meter) = meter {
                    with_channel(|channel| channel.publish_meter(meter));
                }
                if let Some(levels) = levels {
                    tray_menu::heard(levels.output_dbfs);
                    with_channel(|channel| channel.publish_levels(levels));
                }
            }
            0
        }
        CHANNEL_MESSAGE => {
            answer_requests(window);
            0
        }
        DEVICES_MESSAGE => {
            profiles_finished();
            0
        }
        BATTERY_MESSAGE => {
            batteries_changed(window);
            0
        }
        PLUGGED_MESSAGE => {
            plugged_finished();
            0
        }
        MOUSE_MESSAGE => {
            mice_finished();
            0
        }
        ONBOARD_MESSAGE => {
            onboard_finished();
            0
        }
        KEYBOARD_MESSAGE => {
            keyboards_finished();
            0
        }
        HEADSET_MESSAGE => {
            wireless_headset_finished();
            0
        }
        LOGITECH_MESSAGE => {
            logitech_finished();
            0
        }
        COOLING_MESSAGE => {
            for reply in with_cooling(Cooling::take_finished).unwrap_or_default() {
                with_channel(|channel| channel.reply(reply.client, reply.id, reply.body));
            }
            refresh();
            0
        }
        EQUALIZER_MESSAGE => {
            if with_equalizer(Headphones::handle_events).unwrap_or(false) {
                refresh();
            }
            0
        }
        LAMPS_MESSAGE => {
            for reply in with_lamps(Lamps::take_finished).unwrap_or_default() {
                with_channel(|channel| channel.reply(reply.client, reply.id, reply.body));
            }
            refresh();
            0
        }
        MATCH_MESSAGE => {
            if let Some(game) = with_matches(|matches| matches.take().map(Option::<&Match>::cloned)).flatten() {
                show_match(game.as_ref());
            }
            0
        }
        DECKS_MESSAGE => {
            decks_finished();
            0
        }
        SOUNDS_MESSAGE => {
            sounds_finished();
            0
        }
        TASKBAR_MESSAGE => {
            if with_taskbar(|taskbar| taskbar.told(wparam, lparam)).unwrap_or(false) {
                show_battery_icons(false);
            }
            0
        }
        WM_INPUT => {
            if KEYS_READ.get() {
                key_changed(lparam);
            }
            // SAFETY: the arguments are those Windows passed; it frees the input there.
            unsafe { DefWindowProcW(window, message, wparam, lparam) }
        }
        WM_SETTINGCHANGE => {
            // Perhaps a light or dark taskbar now: cheap to look at, and rare.
            with_taskbar(|taskbar| taskbar.update());
            0
        }
        WEBCAM_MESSAGE => {
            notify(&[webcams::left_out_notice()]);
            0
        }
        GAMES_MESSAGE => {
            games_finished();
            0
        }
        ACTIONS_MESSAGE => {
            notify(&with_actions(Actions::take_problems).unwrap_or_default());
            0
        }
        UPDATE_MESSAGE => {
            if let Some(notice) = updates::notice() {
                log::line(format_args!("Update: {}.", notice.title));
                notify(&[notice]);
            }
            0
        }
        WM_HOTKEY => {
            hotkey_pressed(wparam);
            0
        }
        TUNED_MESSAGE => {
            if with_tuned(TunedKeyboards::take_news).unwrap_or(false) {
                // SAFETY: as in `mouse_answer`.
                unsafe { SetTimer(window, SETUP_SAVE_TIMER, SETUP_SAVE_DELAY_MS, None) };
            }
            refresh();
            0
        }
        AUDIO_INVENTORY_MESSAGE => {
            // SAFETY: our own window; a repeated change restarts the same timer.
            unsafe { SetTimer(window, AUDIO_INVENTORY_TIMER, PLUGGED_DELAY_MS, None) };
            0
        }
        WM_DEVICECHANGE => {
            let arrived = wparam == DBT_DEVICEARRIVAL as usize;
            if arrived || wparam == DBT_DEVICEREMOVECOMPLETE as usize {
                // SAFETY: with DBT_DEVICEARRIVAL or DBT_DEVICEREMOVECOMPLETE, `lparam` is what
                // `is_port` and `interface_path` expect.
                if unsafe { is_port(lparam) } {
                    // Some decks of keys are serial ports: Windows tells of those by itself.
                    schedule_inventory(window);
                }
                // SAFETY: as above.
                if let Some(path) = unsafe { interface_path(lparam) } {
                    if arrived {
                        device_arrived(window, &path);
                    } else {
                        with_logitech(|logitech| logitech.unplugged(&path));
                    }
                    schedule_inventory(window);
                }
            }
            // TRUE: nothing to refuse.
            1
        }
        WM_TIMER if wparam == REPLUG_TIMER => {
            // SAFETY: our own window and timer.
            unsafe { KillTimer(window, REPLUG_TIMER) };
            with_profiles(Profiles::replug_settled);
            with_games(|games| games.again());
            0
        }
        WM_TIMER if wparam == BATTERY_SCAN_TIMER => {
            // SAFETY: our own window and timer.
            unsafe { KillTimer(window, BATTERY_SCAN_TIMER) };
            let why = SCAN_REASON.get();
            with_batteries(|batteries| batteries.rescan(why));
            with_logitech(|logitech| logitech.scan());
            0
        }
        WM_TIMER if wparam == BATTERY_SLOW_TIMER => {
            with_batteries(Batteries::slow_read);
            update_slow_timer(window);
            0
        }
        WM_TIMER if wparam == AUDIO_INVENTORY_TIMER => {
            // SAFETY: our own window and timer.
            unsafe { KillTimer(window, AUDIO_INVENTORY_TIMER) };
            with_plugged(|plugged| plugged.refresh_audio());
            with_batteries(|batteries| batteries.snapshot(false));
            if let Some(notices) = with_app(App::audio_devices_changed).flatten() {
                refresh();
                notify(&notices);
            }
            0
        }
        WM_TIMER if wparam == PLUGGED_TIMER => {
            // SAFETY: our own window and timer.
            unsafe { KillTimer(window, PLUGGED_TIMER) };
            with_mice(Mice::listen_again);
            with_cooling(Cooling::scan);
            with_decks(|decks| decks.send(DeckJob::Scan));
            with_plugged(|plugged| plugged.settled());
            with_batteries(|batteries| batteries.snapshot(true));
            0
        }
        WM_TIMER if wparam == MOUSE_WRITE_TIMER => {
            // SAFETY: our own window and timer.
            unsafe { KillTimer(window, MOUSE_WRITE_TIMER) };
            with_mice(Mice::write_pending);
            refresh();
            0
        }
        WM_TIMER if wparam == KEYBOARD_WRITE_TIMER => {
            // SAFETY: our own window and timer.
            unsafe { KillTimer(window, KEYBOARD_WRITE_TIMER) };
            with_keyboards(Keyboards::write_pending);
            refresh();
            0
        }
        WM_TIMER if wparam == HELD_WRITE_TIMER => {
            // SAFETY: our own window and timer.
            unsafe { KillTimer(window, HELD_WRITE_TIMER) };
            with_logitech(Logitech::write_held);
            0
        }
        WM_TIMER if wparam == FRONT_TIMER => {
            // SAFETY: our own window and timer.
            unsafe { KillTimer(window, FRONT_TIMER) };
            front_settled();
            refresh();
            0
        }
        WM_TIMER if wparam == SETUP_SAVE_TIMER => {
            // SAFETY: our own window and timer.
            unsafe { KillTimer(window, SETUP_SAVE_TIMER) };
            with_tuned(TunedKeyboards::save);
            0
        }
        WM_TIMER if wparam == HOURS_TIMER => {
            hour_changed(window);
            0
        }
        // The clock was set, or went an hour forward.
        WM_TIMECHANGE => {
            hour_changed(window);
            0
        }
        WM_TIMER if wparam == PRESET_SAVE_TIMER => {
            // SAFETY: our own window and timer.
            unsafe { KillTimer(window, PRESET_SAVE_TIMER) };
            if let Some(Some(notice)) = with_app(App::save_preset) {
                notify(&[notice]);
            }
            0
        }
        WM_POWERBROADCAST => {
            if wparam == PBT_APMRESUMEAUTOMATIC as usize {
                log::line("The PC woke up.");
                crate::settings_copy::when_due();
                with_batteries(Batteries::slept);
                hour_changed(window);
                with_tuned(TunedKeyboards::woke_up);
                with_cooling(Cooling::woke_up);
                with_lamps(Lamps::woke_up);
                with_decks(|decks| decks.send(DeckJob::WokeUp));
                schedule_inventory(window);
                schedule_battery_scan(window, "the PC woke up", BATTERY_RESUME_DELAY_MS);
                WEBCAMS.with_borrow(|webcams| {
                    if let Some(webcams) = webcams {
                        webcams.woke_up();
                    }
                });
                if with_profiles(Profiles::woke_up).unwrap_or(false) {
                    // SAFETY: as in `device_arrived`.
                    unsafe { SetTimer(window, REPLUG_TIMER, BATTERY_RESUME_DELAY_MS, None) };
                }
            } else if wparam == PBT_APMSUSPEND as usize {
                // Windows leaves about two seconds.
                lamps_off();
            } else if wparam == PBT_POWERSETTINGCHANGE as usize {
                // SAFETY: with PBT_POWERSETTINGCHANGE, `lparam` is what `display_state` expects.
                if let Some(state) = unsafe { display_state(lparam) } {
                    let mut screen = SCREEN.get();
                    if screen.display_changed(state) {
                        screen_changed(screen);
                    } else {
                        SCREEN.set(screen);
                    }
                }
            }
            // TRUE: nothing to refuse.
            1
        }
        WM_WTSSESSION_CHANGE => {
            let mut screen = SCREEN.get();
            if screen.session_changed(wparam as u32) {
                screen_changed(screen);
            } else {
                SCREEN.set(screen);
            }
            0
        }
        WM_ENDSESSION if wparam != 0 => {
            // Windows ends the process once this returns, or after about five seconds: what is
            // only a file first, then the voice, and the devices last, which may not answer. A
            // device write under way is let finish.
            log::line("Windows session ending.");
            LEAVING_BY.set(Some(Instant::now() + SESSION_END_WAIT));
            with_tuned(TunedKeyboards::save);
            lamps_off();
            close_channel();
            // Windows plays into the headphones again.
            drop(EQUALIZER.take());
            drop(MIXING.take());
            stop_app();
            stop_devices();
            hide_icon();
            // An installer asks for this too, and Windows then leaves the ending to the program.
            // SAFETY: no pointer; ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            0
        }
        WM_DESTROY => {
            TASKBAR.with(|taskbar| taskbar.try_borrow_mut().ok().and_then(|mut taskbar| taskbar.take()));
            hide_icon();
            unwatch_hid_arrivals();
            unwatch_screen();
            close_channel();
            drop(EQUALIZER.take());
            drop(MIXING.take());
            stop_devices();
            stop_app();
            // SAFETY: no pointer; ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            0
        }
        _ if TRAY
            .get()
            .is_some_and(|tray| tray.taskbar_created != 0 && message == tray.taskbar_created) =>
        {
            // Explorer restarted, or the taskbar appeared after the service at sign-in.
            let shown = current_view().map(|view| show_icon(&view, true));
            // The batteries were in the taskbar that is gone.
            if let Some(Err(error)) = with_taskbar(|taskbar| if taskbar.is_on() { taskbar.start() } else { Ok(()) }) {
                log::line(format_args!("Batteries not written in the taskbar: {error}."));
            }
            show_battery_icons(true);
            match shown {
                Some(Ok(())) => log::line("Taskbar (re)created: tray icon shown."),
                Some(Err(error)) => log::line(format_args!("Taskbar (re)created, but the tray icon failed: {error}")),
                None => {}
            }
            0
        }
        // SAFETY: the arguments are those Windows passed to this window procedure.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// A WM_DEVICECHANGE reports a serial port.
///
/// # Safety
///
/// `lparam` comes with a WM_DEVICECHANGE whose `wparam` is DBT_DEVICEARRIVAL or
/// DBT_DEVICEREMOVECOMPLETE: null, or a DEV_BROADCAST_HDR of `dbch_size` bytes, valid during the
/// window procedure's call.
unsafe fn is_port(lparam: LPARAM) -> bool {
    let header = lparam as *const DEV_BROADCAST_HDR;
    // SAFETY: null, or a valid header (see below); read without assuming its alignment.
    !header.is_null() && unsafe { header.read_unaligned() }.dbch_devicetype == DBT_DEVTYP_PORT
}

/// The path of the device interface a WM_DEVICECHANGE reports, if it reports one.
///
/// # Safety
///
/// As [`is_port`].
unsafe fn interface_path(lparam: LPARAM) -> Option<String> {
    let header = lparam as *const DEV_BROADCAST_HDR;
    if header.is_null() {
        return None;
    }
    // SAFETY: a valid header (see above); read without assuming its alignment.
    let fixed = unsafe { header.read_unaligned() };
    if fixed.dbch_devicetype != DBT_DEVTYP_DEVICEINTERFACE {
        return None;
    }
    let name_offset = std::mem::offset_of!(DEV_BROADCAST_DEVICEINTERFACE_W, dbcc_name);
    let size = fixed.dbch_size as usize;
    if size <= name_offset {
        return None;
    }
    // SAFETY: a device interface report of `size` bytes, allocated by Windows (aligned for its
    // fields): after the fixed fields, its UTF-16 name fills the rest, up to a NUL.
    let name = unsafe {
        std::slice::from_raw_parts(
            header.cast::<u8>().add(name_offset).cast::<u16>(),
            (size - name_offset) / 2,
        )
    };
    let end = name.iter().position(|&unit| unit == 0).unwrap_or(name.len());
    Some(String::from_utf16_lossy(&name[..end]))
}

/// A HID device was plugged in: a keyboard gets its profile colours back once it has settled,
/// and a Logitech or HyperX device may bring wireless devices along (a receiver, a headset's
/// dongle).
fn device_arrived(window: HWND, path: &str) {
    let Some((vendor_id, product_id)) = usb_ids(path) else {
        return;
    };
    with_tuned(|tuned| tuned.arrived(vendor_id, product_id));
    if with_profiles(|profiles| profiles.device_arrived(vendor_id, product_id)).unwrap_or(false) {
        // SAFETY: our own window, no callback (WM_TIMER comes to the window); setting a timer
        // that runs already restarts it.
        unsafe { SetTimer(window, REPLUG_TIMER, REPLUG_DELAY_MS, None) };
    }
    if with_batteries(|batteries| batteries.usb_arrived(vendor_id)).unwrap_or(false) {
        schedule_battery_scan(
            window,
            "a device with a battery or settings was plugged in",
            BATTERY_SCAN_DELAY_MS,
        );
    }
}

/// Coalesce all interface arrivals, even unknown models and paths without USB IDs.
fn schedule_inventory(window: HWND) {
    // SAFETY: our own window; a repeated change restarts the same timer.
    unsafe { SetTimer(window, PLUGGED_TIMER, PLUGGED_DELAY_MS, None) };
}

/// The devices plugged in were listed or read: replies to the clients waiting for them, and the
/// state to the subscribers.
fn plugged_finished() {
    let Some(replies) = with_plugged(Plugged::take_finished) else {
        return;
    };
    for reply in replies {
        with_channel(|channel| channel.reply(reply.client, reply.id, reply.body));
    }
    let devices = with_plugged(|plugged| plugged.devices()).unwrap_or_default();
    with_mice(|mice| mice.plugged(&devices));
    with_keyboards(|keyboards| keyboards.plugged(&devices));
    with_tuned(|tuned| tuned.plugged(&devices));
    let shortcuts = with_keyboards(|keyboards| keyboards.play_by_themselves()).unwrap_or(false);
    with_actions(|actions| actions.set_shortcuts(shortcuts));
    follow_front();
    refresh();
}

/// A mouse was read, changed or written, or said something: replies to the clients waiting
/// for it, what the user should know, and the state to the subscribers.
fn mice_finished() {
    let Some((replies, notices)) = with_mice(Mice::take_finished) else {
        return;
    };
    for reply in replies {
        with_channel(|channel| channel.reply(reply.client, reply.id, reply.body));
    }
    notify(&notices);
    refresh();
}

/// A keyboard was read, shown or stored: replies to the clients waiting for it, what the user
/// should know, and the state to the subscribers.
fn keyboards_finished() {
    let Some((replies, notices)) = with_keyboards(Keyboards::take_finished) else {
        return;
    };
    for reply in replies {
        with_channel(|channel| channel.reply(reply.client, reply.id, reply.body));
    }
    notify(&notices);
    refresh();
}

/// A profile of a keyboard's own memory was read or written: replies to the clients waiting for
/// it, and what Rigsapp shows on that keyboard is shown again.
fn onboard_finished() {
    let Some((replies, touched)) = with_onboard(OnboardProfiles::take_finished) else {
        return;
    };
    for reply in replies {
        with_channel(|channel| channel.reply(reply.client, reply.id, reply.body));
    }
    for device in touched {
        with_keyboards(|keyboards| keyboards.show_again(&device));
    }
}

/// The wireless headset's settings were read or changed: replies to the clients waiting for
/// them, and the state to the subscribers.
fn wireless_headset_finished() {
    let Some(replies) = with_wireless_headset(WirelessHeadset::take_finished) else {
        return;
    };
    for reply in replies {
        with_channel(|channel| channel.reply(reply.client, reply.id, reply.body));
    }
    refresh();
}

/// Logitech devices were looked for, read or changed: as for the headset, and the buttons to
/// listen to may be others.
fn logitech_finished() {
    let Some((replies, followed, asked, only_presses)) = with_logitech(|logitech| {
        let replies = logitech.take_finished();
        (
            replies,
            logitech.followed(),
            logitech.take_asked(),
            logitech.only_presses(),
        )
    }) else {
        return;
    };
    run_asked(asked);
    if only_presses {
        return;
    }
    with_batteries(|batteries| batteries.follow(followed));
    for reply in replies {
        with_channel(|channel| channel.reply(reply.client, reply.id, reply.body));
    }
    refresh();
}

/// Does the actions of the user's library that the buttons of Logitech devices asked for.
fn run_asked(names: Vec<String>) {
    for name in names {
        let trigger = with_actions(|actions| {
            let action = actions.library().actions.iter().find(|action| action.name == name)?;
            Some(action.trigger)
        });
        match trigger.flatten() {
            Some(trigger) => run_action(trigger),
            None => log::line(format_args!("Logitech: a button asks for \"{name}\", which is gone.")),
        }
    }
}

/// Looks for the wireless devices again in `delay_ms` (restarted if already planned).
fn schedule_battery_scan(window: HWND, why: &'static str, delay_ms: u32) {
    SCAN_REASON.set(why);
    // SAFETY: as in `device_arrived`.
    unsafe { SetTimer(window, BATTERY_SCAN_TIMER, delay_ms, None) };
}

/// Runs the slow reading's timer while a device is connected, and only then.
fn update_slow_timer(window: HWND) {
    let needed = with_batteries(|batteries| batteries.needs_slow_timer()).unwrap_or(false);
    if needed == SLOW_TIMER_ON.get() {
        return;
    }
    if needed {
        let period = u32::try_from(battery::SLOW_READ.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: as in `device_arrived`; the timer repeats until killed.
        if unsafe { SetTimer(window, BATTERY_SLOW_TIMER, period, None) } == 0 {
            log::line(format_args!(
                "Battery: no slow reading ({}).",
                io::Error::last_os_error()
            ));
            return;
        }
    } else {
        // SAFETY: our own window and timer.
        unsafe { KillTimer(window, BATTERY_SLOW_TIMER) };
    }
    SLOW_TIMER_ON.set(needed);
}

/// The batteries have news: replies to the clients waiting for them, the icons, and what the
/// user should know.
fn batteries_changed(window: HWND) {
    let Some((notices, replies)) = with_batteries(Batteries::take_inbox) else {
        return;
    };
    let (news, nothing_else) = with_batteries(Batteries::take_logitech_news).unwrap_or_default();
    if !news.is_empty() {
        let asked = with_logitech(|logitech| {
            logitech.heard(news);
            logitech.take_asked()
        });
        run_asked(asked.unwrap_or_default());
        if nothing_else {
            return;
        }
    }
    if with_batteries(Batteries::take_headset_spoke).unwrap_or(false) {
        schedule_battery_scan(window, "a headset spoke", HEADSET_SETTLE_MS);
    }
    if with_batteries(Batteries::take_linked).unwrap_or(false) {
        // Perhaps a mouse of the base, asleep until now: listed, then listened to.
        with_mice(Mice::listen_again);
        with_plugged(|plugged| plugged.list_hid());
    }
    let levels = with_batteries(|batteries| batteries.states()).unwrap_or_default();
    with_tuned(|tuned| tuned.batteries(&levels));
    with_logitech(|logitech| logitech.batteries(&battery_facts(&levels)));
    if with_batteries(Batteries::take_headset_changed).unwrap_or(false) {
        with_wireless_headset(WirelessHeadset::changed);
    }
    for reply in replies {
        with_channel(|channel| channel.reply(reply.client, reply.id, reply.body));
    }
    refresh();
    update_slow_timer(window);
    if HABITS.get().battery_warnings {
        notify(&notices);
    }
}

/// The devices' thread finished: replies to the clients waiting for them, and what the user
/// should know.
fn profiles_finished() {
    let mut room = Vec::new();
    let Some((replies, notices, shows)) = with_profiles(|profiles| profiles.take_finished(&mut room)) else {
        return;
    };
    follow_room(room);
    for reply in replies {
        with_channel(|channel| channel.reply(reply.client, reply.id, reply.body));
    }
    match shows {
        // The keyboards show the profile's colours now: the clients read them again.
        Shows::Profile => {
            with_keyboards(Keyboards::profile_applied);
            with_mice(Mice::light_again);
        }
        Shows::Again => {
            with_keyboards(Keyboards::shown_again);
        }
        Shows::AsBefore => {}
    }
    refresh();
    notify(&notices);
}

/// Stops the voice: taken out of its cell first, so that nothing is borrowed while it stops.
fn stop_app() {
    let app = APP.with(|app| app.try_borrow_mut().ok().and_then(|mut app| app.take()));
    if let Some(mut app) = app {
        app.shutdown();
    }
}

/// The point packed in `wparam` by the tray: x in the low word, y in the high word, both
/// signed (a screen left of or above the main one has negative coordinates).
fn anchor(wparam: WPARAM) -> (i32, i32) {
    let x = (wparam & 0xFFFF) as u16 as i16;
    let y = ((wparam >> 16) & 0xFFFF) as u16 as i16;
    (i32::from(x), i32::from(y))
}

/// What the tray shows now: the app's view, with the active profile.
fn current_view() -> Option<View> {
    with_app(|app| app.view()).map(with_profile_line)
}

fn with_profile_line(mut view: View) -> View {
    let game = with_games(|games| games.current().map(str::to_owned)).flatten();
    if let Some(profile) = game.or_else(profiles::active) {
        view.tooltip
            .push_str(&format!("\n{}{profile}", pick("Profile: ", "Profil\u{A0}: ")));
    }
    view
}

/// Shows what the app and the batteries say now, in the tray and to the local channel's
/// subscribers.
fn refresh() {
    if MENU_OPEN.get() {
        tray_menu::changed();
    }
    follow_lights();
    let muted = with_app(|app| app.is_muted()).unwrap_or_else(|| DECKS_MUTED.get());
    if DECKS_MUTED.replace(muted) != muted {
        with_decks(|decks| decks.send(DeckJob::Muted(muted)));
    }
    if let Some(view) = current_view() {
        if let Err(error) = show_icon(&view, false) {
            log::line(format_args!("Tray icon not updated: {error}"));
        }
    }
    show_battery_icons(false);
    if with_channel(|channel| channel.has_subscribers()).unwrap_or(false) {
        let state = current_state();
        with_channel(|channel| channel.publish(state));
    }
}

fn current_state() -> State {
    State {
        microphone: with_app(|app| app.microphone_state()).unwrap_or_else(|| MicrophoneState {
            on: false,
            bypass: false,
            chosen: None,
            preset: None,
            preset_revision: 0,
            status: Status::Problem {
                problem: "the service is stopping".to_owned(),
            },
            can_undo: false,
            muted: false,
            disguise: None,
            headset: None,
        }),
        autostart: autostart_on(),
        taskbar_battery: with_taskbar(|taskbar| taskbar.is_on()).unwrap_or_default(),
        profile: profiles::active(),
        game_profile: with_games(|games| games.current().map(str::to_owned)).flatten(),
        batteries: with_batteries(|batteries| batteries.states()).unwrap_or_default(),
        devices: with_plugged(|plugged| plugged.devices()).unwrap_or_default(),
        inventory: with_plugged(|plugged| plugged.inventory()).unwrap_or_default(),
        mouse_revision: with_mice(|mice| mice.revision()).unwrap_or_default(),
        keyboard_revision: with_keyboards(|keyboards| keyboards.revision()).unwrap_or_default(),
        headset_revision: with_wireless_headset(|headset| headset.revision()).unwrap_or_default(),
        setup_revision: with_tuned(|tuned| tuned.revision()).unwrap_or_default(),
        logitech: with_logitech(|logitech| logitech.devices()).unwrap_or_default(),
        logitech_revision: with_logitech(|logitech| logitech.revision()).unwrap_or_default(),
        cooling: with_cooling(Cooling::present).unwrap_or_default(),
        decks: with_decks(Decks::devices).unwrap_or_default(),
        deck_revision: with_decks(Decks::revision).unwrap_or_default(),
        sounds_revision: with_sounds(|sounds| sounds.revision()).unwrap_or_default(),
        sounds_playing: with_sounds(|sounds| sounds.playing()).unwrap_or_default(),
        lights: lights_state(),
        lamps: with_lamps(Lamps::state).unwrap_or_default(),
        equalizer: with_equalizer(|equalizer| equalizer.state()).unwrap_or_default(),
        mix_rules: with_mixing(|mixing| mixing.rules()).unwrap_or_default(),
        habits: HABITS.get(),
    }
}

fn autostart_on() -> bool {
    std::env::current_exe().as_deref().is_ok_and(autostart::is_enabled)
}

/// `None`: answered later, by its own thread.
fn ask_lamps(client: ClientId, id: u32, ask: Ask) -> Option<ReplyBody> {
    match with_lamps(|lamps| lamps.ask(client, id, ask)) {
        Some(()) => None,
        None => Some(no_devices()),
    }
}

/// Answers what the local channel received, with the same code as the menu.
fn answer_requests(window: HWND) {
    let Some(requests) = with_channel(Channel::take_requests) else {
        return;
    };
    // The window the headset played for closed: the headset stops, and the take is freed.
    let user_gone = with_channel(Channel::take_headset_user_gone).unwrap_or(false)
        && with_app(App::headset_user_left).unwrap_or(false);
    if requests.is_empty() {
        if user_gone {
            refresh();
        }
        return;
    }
    let mut quit = false;
    for (client, request) in requests {
        // `None`: answered later (a profile, once the devices are done).
        if let Some(body) = answer(window, client, request.id, request.body, &mut quit) {
            with_channel(|channel| channel.reply(client, request.id, body));
        }
    }
    refresh();
    if quit {
        log::line("Quit asked through the local channel.");
        // SAFETY: our own window, destroyed once: WM_DESTROY then sends the replies still
        // queued, removes the icon, stops the voice and ends the message loop.
        unsafe { DestroyWindow(window) };
    }
}

fn answer(window: HWND, client: ClientId, id: u32, request: RequestBody, quit: &mut bool) -> Option<ReplyBody> {
    let done = || ReplyBody::Done { warnings: Vec::new() };
    Some(match request {
        RequestBody::Hello { protocol, client: name } => {
            let who = with_channel(|channel| channel.who(client)).unwrap_or_default();
            log::line(format_args!("Local channel: {name} ({who}, protocol {protocol})."));
            ReplyBody::Welcome {
                protocol: PROTOCOL,
                service: env!("CARGO_PKG_VERSION").to_owned(),
            }
        }
        RequestBody::State => ReplyBody::State(current_state()),
        RequestBody::RefreshInventory => {
            with_plugged(|p| p.settled());
            done()
        }
        RequestBody::Gamepads => {
            GAMEPADS.with_borrow(|pads| pads.as_ref().map_or_else(busy, crate::gamepads::Gamepads::details))
        }
        RequestBody::GamepadStatus => GAMEPADS.with_borrow(|pads| {
            pads.as_ref().map_or_else(busy, |p| ReplyBody::GamepadStatus {
                status: p.watched_status(),
            })
        }),
        RequestBody::SetGamepads {
            settings,
            expected_revision,
        } => GAMEPADS.with_borrow_mut(|pads| {
            pads.as_mut()
                .map_or_else(busy, |p| p.apply(*settings, expected_revision))
        }),
        RequestBody::Microphones => match with_app(|app| app.microphones()) {
            Some(Ok(items)) => ReplyBody::Microphones {
                microphones: items.iter().map(MicrophoneItem::to_protocol).collect(),
            },
            Some(Err(message)) => ReplyBody::Error { message },
            None => busy(),
        },
        RequestBody::SetMicrophoneUsed { used } => changed(with_app(|app| app.set_used(used))),
        RequestBody::SetMicrophoneOn { on } => changed(with_app(|app| app.set_on(on))),
        RequestBody::SetBypass { on } => match with_app(|app| app.set_bypass(on)) {
            Some(()) => done(),
            None => busy(),
        },
        RequestBody::StartMicrophone { microphone_id } => changed(with_app(|app| app.start_selected(&microphone_id))),
        RequestBody::ChooseMicrophone { microphone_id } => {
            changed(with_app(|app| app.choose_microphone_by_id(&microphone_id)))
        }
        RequestBody::Presets => match with_app(|app| app.presets()) {
            Some(Ok((presets, chosen))) => ReplyBody::Presets { presets, chosen },
            Some(Err(message)) => ReplyBody::Error { message },
            None => busy(),
        },
        RequestBody::ChoosePreset { name } => changed(with_app(|app| app.choose_preset(&name))),
        RequestBody::Preset => match with_app(App::preset_details) {
            Some(Ok(details)) => ReplyBody::Preset(details),
            Some(Err(message)) => ReplyBody::Error { message },
            None => busy(),
        },
        RequestBody::EditPreset { edit } => match with_app(|app| app.edit_preset(&edit)) {
            Some(Ok((details, edited))) => {
                if edited {
                    // SAFETY: our own window, no callback (WM_TIMER comes to the window);
                    // setting the timer again restarts it.
                    unsafe { SetTimer(window, PRESET_SAVE_TIMER, PRESET_SAVE_DELAY_MS, None) };
                }
                ReplyBody::Preset(details)
            }
            Some(Err(message)) => ReplyBody::Error { message },
            None => busy(),
        },
        RequestBody::SavePresetAs { name } => changed(with_app(|app| app.save_preset_as(&name))),
        RequestBody::DeletePreset { name } => changed(with_app(|app| app.delete_preset(&name))),
        RequestBody::MarkPreset => set_to(with_app(App::mark_preset)),
        RequestBody::UndoPresetChanges => changed(with_app(App::undo_preset_changes)),
        RequestBody::Listen { to } => {
            let set = with_app(|app| app.listen(to));
            if matches!(set, Some(Ok(()))) && to != Listening::Off {
                with_channel(|channel| channel.set_headset_user(client));
            }
            set_to(set)
        }
        RequestBody::RecordTake { on } => {
            let set = with_app(|app| app.record_take(on));
            if matches!(set, Some(Ok(()))) && on {
                with_channel(|channel| channel.set_headset_user(client));
            }
            set_to(set)
        }
        RequestBody::ForgetTake => match with_app(App::forget_take) {
            Some(_) => done(),
            None => busy(),
        },
        RequestBody::SetHeadsetBypass { on } => set_to(with_app(|app| app.set_headset_bypass(on))),
        RequestBody::SetMicrophoneMuted { on } => set_to(with_app(|app| app.set_muted(on))),
        RequestBody::SetOwnVoice { on, volume } => changed(with_app(|app| app.set_own_voice(on, volume))),
        RequestBody::SetEqualizer {
            on,
            headphones,
            through,
            bands,
        } => set_to(with_equalizer(|equalizer| {
            equalizer.set(on, &headphones, &through, &bands)
        })),
        RequestBody::SetHabits { habits } => match crate::habits::save(habits) {
            Ok(()) => {
                HABITS.set(habits);
                follow_habits();
                refresh();
                done()
            }
            Err(error) => ReplyBody::Error {
                message: format!("what you chose could not be saved: {error}"),
            },
        },
        RequestBody::SetMixRules { rules } => {
            if with_mixing(|mixing| mixing.set(rules)).unwrap_or(false) {
                refresh();
            }
            done()
        }
        RequestBody::SetDisguise { disguise } => {
            let disguise = disguise.map(|worn| DisguiseSettings {
                voice: worn.voice,
                pitch: worn.pitch,
                timbre: worn.timbre,
                strength: worn.strength,
            });
            set_to(with_app(|app| app.set_disguise(disguise)))
        }
        RequestBody::Outputs => match with_app(|app| app.outputs()) {
            Some(Ok(outputs)) => ReplyBody::Outputs { outputs },
            Some(Err(message)) => ReplyBody::Error { message },
            None => busy(),
        },
        RequestBody::ChooseHeadsetOutput { output_id } => {
            let chosen = with_app(|app| app.choose_headset_output(&output_id));
            with_sounds(Soundboard::headset_changed);
            set_to(chosen)
        }
        RequestBody::SetAutostart { on } => match set_autostart(on) {
            Ok(message) => {
                log::line(message);
                done()
            }
            Err(error) => {
                log::line(format_args!("Start with Windows could not be changed: {error}"));
                ReplyBody::Error {
                    message: format!("\"Start with Windows\" could not be changed: {error}"),
                }
            }
        },
        RequestBody::SetTaskbarBattery { on } => match set_taskbar_battery(on) {
            Ok(()) => done(),
            Err(message) => ReplyBody::Error { message },
        },
        RequestBody::LanguageChanged => {
            // The menu is written each time it opens, the screens each time they are drawn.
            log::line(format_args!("Language: {:?}.", rigsapp_core::language::read_again()));
            refresh();
            done()
        }
        RequestBody::ApplyProfile { name, store } => {
            if apply_profile(&name, store, Asker::Client(client, id)) {
                return None;
            }
            no_devices()
        }
        RequestBody::Batteries => match with_batteries(|batteries| batteries.refresh_for_client(client, id)) {
            Some(Some(body)) => body,
            // Answered once the connected devices are read.
            Some(None) => return None,
            None => ReplyBody::Error {
                message: "the service cannot reach the devices (its log says why)".to_owned(),
            },
        },
        RequestBody::BatteryHistory { name } => {
            with_batteries(|batteries| batteries.history(&name)).unwrap_or_else(|| ReplyBody::Error {
                message: "the service cannot reach the devices (its log says why)".to_owned(),
            })
        }
        RequestBody::Devices => match with_plugged(|plugged| plugged.details_for_client(client, id)) {
            // Answered once the devices are read.
            Some(()) => return None,
            None => ReplyBody::Error {
                message: "the service cannot reach the devices (its log says why)".to_owned(),
            },
        },
        RequestBody::Mouse { device, profile } => {
            return mouse_answer(window, with_mice(|mice| mice.read(client, id, &device, profile)));
        }
        RequestBody::EditMouse {
            device,
            profile,
            ram,
            edit,
        } => {
            if matches!(edit, MouseEdit::Lighting { .. }) {
                leave_light_sync(&device);
            }
            return mouse_answer(
                window,
                with_mice(|mice| mice.edit(client, id, &device, profile, ram, edit)),
            );
        }
        RequestBody::MarkMouse { device } => match with_mice(|mice| mice.mark(&device)) {
            Some(Ok(())) => done(),
            Some(Err(message)) => ReplyBody::Error { message },
            None => no_devices(),
        },
        RequestBody::UndoMouseChanges { device, profile } => {
            return mouse_answer(window, with_mice(|mice| mice.undo(&device, profile)));
        }
        RequestBody::Keyboard { device } => {
            return keyboard_answer(window, with_keyboards(|keyboards| keyboards.read(client, id, &device)));
        }
        RequestBody::EditKeyboard { device, ram, edit } => {
            let of_match = matches!(edit, KeyboardEdit::Match { .. });
            if edit != KeyboardEdit::EndTrial && !of_match {
                leave_light_sync(&device);
            }
            let answer = with_keyboards(|keyboards| keyboards.edit(&device, ram, &edit));
            if of_match {
                follow_front();
            }
            return keyboard_answer(window, answer);
        }
        RequestBody::MarkKeyboard { device } => match with_keyboards(|keyboards| keyboards.mark(&device)) {
            Some(Ok(())) => done(),
            Some(Err(message)) => ReplyBody::Error { message },
            None => no_devices(),
        },
        RequestBody::UndoKeyboardChanges { device } => {
            return keyboard_answer(window, with_keyboards(|keyboards| keyboards.undo(&device)));
        }
        RequestBody::Onboard { device, profile } => {
            return onboard_answer(client, id, device, Wish::Read(profile));
        }
        RequestBody::StoreOnboard {
            device,
            profile,
            content,
        } => return onboard_answer(client, id, device, Wish::Store(profile, content)),
        RequestBody::RestoreOnboard { device, profile } => {
            return onboard_answer(client, id, device, Wish::Restore(profile));
        }
        RequestBody::ChooseOnboard { device, profile } => {
            return onboard_answer(client, id, device, Wish::Choose(profile));
        }
        RequestBody::KeyboardSetup { device, program } => {
            with_tuned(|tuned| tuned.read(&device, program.as_deref())).unwrap_or_else(busy)
        }
        RequestBody::EditKeyboardSetup {
            device,
            program,
            over,
            edit,
        } => {
            let (reply, save) = with_tuned(|tuned| tuned.edit(client, &device, program.as_deref(), over, edit))
                .unwrap_or_else(|| (busy(), false));
            if save {
                // SAFETY: as in `mouse_answer`.
                unsafe { SetTimer(window, SETUP_SAVE_TIMER, SETUP_SAVE_DELAY_MS, None) };
                // A page about the match may have come or gone.
                follow_front();
            }
            reply
        }
        RequestBody::HeadsetSettings => match with_wireless_headset(|headset| headset.read(client, id)) {
            // Answered once the headset is read.
            Some(()) => return None,
            None => no_devices(),
        },
        RequestBody::EditHeadsetSettings { edit } => {
            match with_wireless_headset(|headset| headset.edit(client, id, edit)) {
                Some(Ok(())) => return None,
                Some(Err(message)) => ReplyBody::Error { message },
                None => no_devices(),
            }
        }
        RequestBody::Logitech { key } => match with_logitech(|logitech| logitech.read(client, id, &key)) {
            Some(Ok(None)) => return None,
            Some(Ok(Some(body))) => body,
            Some(Err(message)) => ReplyBody::Error { message },
            None => no_devices(),
        },
        RequestBody::EditLogitech { key, edit } => {
            let is_light = match &edit {
                LogitechEdit::Lighting { .. } => true,
                LogitechEdit::Setting { value, .. } => matches!(value, SettingValue::Light(_)),
                _ => false,
            };
            if is_light {
                leave_light_sync(&key);
            }
            let library = with_actions(|actions| actions.library().clone()).unwrap_or_default();
            match with_logitech(|logitech| logitech.edit(client, id, &key, edit, &library)) {
                Some(Ok(None)) => return None,
                Some(Ok(Some(body))) => {
                    // SAFETY: as in `mouse_answer`.
                    unsafe { SetTimer(window, HELD_WRITE_TIMER, HELD_WRITE_DELAY_MS, None) };
                    body
                }
                Some(Err(message)) => ReplyBody::Error { message },
                None => no_devices(),
            }
        }
        RequestBody::SetLightSync { sync } => match with_light_sync(|light| light.set(sync)) {
            Some(Ok(changed)) => {
                if changed {
                    follow_light_sync();
                }
                done()
            }
            Some(Err(message)) => ReplyBody::Error { message },
            None => no_devices(),
        },
        RequestBody::SetOwnLights { lights } => match with_case_lights(|own| own.set(lights)) {
            Some(Ok(changed)) => {
                for part in &changed {
                    with_light_sync(|light| light.leave_out(part));
                }
                if !changed.is_empty() {
                    follow_light_sync();
                }
                done()
            }
            Some(Err(message)) => ReplyBody::Error { message },
            None => no_devices(),
        },
        RequestBody::Lamps => return ask_lamps(client, id, Ask::Read),
        RequestBody::SetLamps { lights } => return ask_lamps(client, id, Ask::Set(lights)),
        RequestBody::FollowLamps { on, left_out } => {
            // What they follow has to be on.
            let shared = on.then(|| {
                with_light_sync(|light| {
                    let sync = Sync {
                        on: true,
                        ..light.get().clone()
                    };
                    light.set(sync)
                })
            });
            match shared.flatten() {
                Some(Err(message)) => ReplyBody::Error { message },
                changed => {
                    if changed.is_some() {
                        follow_light_sync();
                    }
                    return ask_lamps(client, id, Ask::Follow { on, left_out });
                }
            }
        }
        RequestBody::SearchLamps { at, ask_maker } => {
            return ask_lamps(client, id, Ask::Search { at, ask_maker });
        }
        RequestBody::LinkLamps { found } => return ask_lamps(client, id, Ask::Link(found)),
        RequestBody::StopLinkingLamps => return ask_lamps(client, id, Ask::StopLinking),
        RequestBody::UnlinkLamps { linked } => return ask_lamps(client, id, Ask::Unlink(linked)),
        RequestBody::PlayLampScene { scene } => return ask_lamps(client, id, Ask::Scene(scene)),
        RequestBody::Cooling => match with_cooling(|cooling| cooling.read(client, id)) {
            Some(()) => return None,
            None => no_devices(),
        },
        RequestBody::SetCooling { unit, channel, choice } => {
            match with_cooling(|cooling| cooling.set(client, id, unit, channel, choice)) {
                Some(Ok(())) => return None,
                Some(Err(message)) => ReplyBody::Error { message },
                None => no_devices(),
            }
        }
        RequestBody::MarkCooling => match with_cooling(Cooling::mark) {
            Some(()) => done(),
            None => no_devices(),
        },
        RequestBody::UndoCoolingChanges => match with_cooling(|cooling| cooling.undo(client, id)) {
            Some(()) => return None,
            None => no_devices(),
        },
        RequestBody::Deck { deck, profile, page } => {
            let view = (profile, page);
            let client = (client, id);
            match with_decks(|decks| decks.send(DeckJob::Read { client, deck, view })) {
                Some(()) => return None,
                None => no_devices(),
            }
        }
        RequestBody::EditDeck {
            deck,
            profile,
            page,
            edit,
        } => {
            let view = (profile, page);
            let client = (client, id);
            match with_decks(|decks| {
                decks.send(DeckJob::Edit {
                    client,
                    deck,
                    view,
                    edit,
                })
            }) {
                Some(()) => return None,
                None => no_devices(),
            }
        }
        RequestBody::MarkDecks => match with_decks(|decks| decks.send(DeckJob::Mark)) {
            Some(()) => done(),
            None => no_devices(),
        },
        RequestBody::UndoDeckChanges { deck, profile, page } => {
            let view = (profile, page);
            let client = (client, id);
            match with_decks(|decks| decks.send(DeckJob::Undo { client, deck, view })) {
                Some(()) => return None,
                None => no_devices(),
            }
        }
        RequestBody::Sounds => with_sounds(|sounds| sounds.details()).unwrap_or_else(busy),
        // `None`: answered once the sound is made.
        RequestBody::AddSound { file } => {
            return with_sounds(|sounds| sounds.add((client, id), file)).unwrap_or_else(|| Some(busy()));
        }
        RequestBody::EditSound { edit } => match with_sounds(|sounds| sounds.edit(edit)) {
            Some((reply, commands)) => match follow_sounds(Ok(commands)) {
                Ok(()) => reply,
                Err(message) => ReplyBody::Error { message },
            },
            None => busy(),
        },
        RequestBody::PlaySound { sound, on, only_me } => {
            let commands = with_sounds(|sounds| match on {
                true => sounds.play(&sound, sound_listeners(only_me)),
                false => Ok(sounds.stop(&sound)),
            });
            set_to(commands.map(follow_sounds))
        }
        RequestBody::StopSounds => {
            set_to(with_sounds(Soundboard::stop_all).map(|commands| follow_sounds(Ok(commands))))
        }
        RequestBody::Profiles => {
            let menu = profiles::menu();
            match menu.error {
                Some(message) => ReplyBody::Error { message },
                None => ReplyBody::Profiles {
                    names: menu.names,
                    active: menu.active,
                },
            }
        }
        RequestBody::ProfilesChanged => {
            profiles_changed();
            done()
        }
        RequestBody::Library => with_actions(|actions| actions.details()).unwrap_or_else(busy),
        RequestBody::Macro { name } => with_actions(|actions| actions.one_macro(&name)).unwrap_or_else(busy),
        RequestBody::EditLibrary { edit } => {
            let (reply, changed) = with_actions(|actions| actions.edit(edit)).unwrap_or_else(|| (busy(), false));
            if changed && let Some(library) = with_actions(|actions| actions.library().clone()) {
                give_library(&library);
            }
            reply
        }
        RequestBody::Subscribe { meters } => {
            let state = current_state();
            with_channel(|channel| channel.subscribe(client, meters, state));
            done()
        }
        RequestBody::WatchLevels { on } => {
            with_channel(|channel| channel.watch_levels(client, on));
            done()
        }
        RequestBody::Quit => {
            *quit = true;
            done()
        }
        RequestBody::Unknown => ReplyBody::Error {
            message: format!(
                "unknown request: this service (version {}) speaks protocol {PROTOCOL}",
                env!("CARGO_PKG_VERSION")
            ),
        },
    })
}

/// The reply to a mouse request; a change kept to be written (re)starts the write timer.
/// `None`: answered once the devices' thread is done.
fn mouse_answer(window: HWND, answer: Option<Answer>) -> Option<ReplyBody> {
    match answer {
        Some(Answer::Now(body)) => Some(body),
        Some(Answer::NowAndWrite(body)) => {
            // SAFETY: our own window, no callback (WM_TIMER comes to the window); setting the
            // timer again restarts it.
            unsafe { SetTimer(window, MOUSE_WRITE_TIMER, MOUSE_WRITE_DELAY_MS, None) };
            Some(body)
        }
        Some(Answer::Later) => None,
        None => Some(no_devices()),
    }
}

/// The same for a keyboard request, with the keyboard's write timer.
fn keyboard_answer(window: HWND, answer: Option<Answer>) -> Option<ReplyBody> {
    match answer {
        Some(Answer::Now(body)) => Some(body),
        Some(Answer::NowAndWrite(body)) => {
            // SAFETY: as in `mouse_answer`.
            unsafe { SetTimer(window, KEYBOARD_WRITE_TIMER, KEYBOARD_WRITE_DELAY_MS, None) };
            Some(body)
        }
        Some(Answer::Later) => None,
        None => Some(no_devices()),
    }
}

/// `None`: answered once the devices' thread is done.
fn onboard_answer(client: ClientId, id: u32, device: String, wish: Wish) -> Option<ReplyBody> {
    match with_onboard(|onboard| onboard.ask(client, id, device, wish)) {
        Some(()) => None,
        None => Some(no_devices()),
    }
}

fn no_devices() -> ReplyBody {
    ReplyBody::Error {
        message: "the service cannot reach the devices (its log says why)".to_owned(),
    }
}

/// The reply to a change: what the user should still know comes back as warnings (not as
/// notifications: the client shows them).
fn changed(result: Option<Result<Vec<Notice>, String>>) -> ReplyBody {
    match result {
        Some(Ok(notices)) => ReplyBody::Done {
            warnings: notices
                .into_iter()
                .map(|notice| format!("{}: {}", notice.title, notice.text))
                .collect(),
        },
        Some(Err(message)) => ReplyBody::Error { message },
        None => busy(),
    }
}

/// The reply to a setting that has nothing more to say.
fn set_to(result: Option<Result<(), String>>) -> ReplyBody {
    match result {
        Some(Ok(())) => ReplyBody::Done { warnings: Vec::new() },
        Some(Err(message)) => ReplyBody::Error { message },
        None => busy(),
    }
}

fn busy() -> ReplyBody {
    ReplyBody::Error {
        message: "the service is busy: try again".to_owned(),
    }
}

/// Shows `view`: adds the icon to the tray (`fresh`, or never shown yet), or updates it. The
/// icon is drawn again at the current size of small icons when fresh or when its look changes.
fn show_icon(view: &View, fresh: bool) -> io::Result<()> {
    let Some(mut tray) = TRAY.get() else {
        return Ok(());
    };
    let add = fresh || tray.icon.is_null();
    let new_icon = if add || tray.look != Some(view.look) {
        Some(create_icon(&icon::rigsapp(small_icon_size(), view.look))?)
    } else {
        None
    };
    let old_icon = tray.icon;
    if let Some(icon) = new_icon {
        tray.icon = icon;
    }
    if !put_icon(tray.window, ICON_ID, tray.icon, &view.tooltip, add) {
        let error = io::Error::last_os_error();
        if let Some(icon) = new_icon {
            destroy_icon(icon);
        }
        return Err(error);
    }
    if new_icon.is_some() {
        destroy_icon(old_icon);
        tray.look = Some(view.look);
    }
    TRAY.set(Some(tray));
    Ok(())
}

/// Shows the batteries: in the taskbar when the user chose it and it works, otherwise a tray
/// icon each: added, updated (drawn again when its look changes, or
/// `fresh`: Explorer restarted) or removed. Not while Rigsapp's own icon is out of the tray
/// (no taskbar yet): "TaskbarCreated" brings them all.
fn show_battery_icons(fresh: bool) {
    let french = rigsapp_core::language::is_french();
    let Some((icons, items)) = with_batteries(|batteries| (batteries.icons(), batteries.taskbar_items(french))) else {
        return;
    };
    let in_taskbar = with_taskbar(|taskbar| {
        taskbar.set_items(items);
        (taskbar.replaces_icons(), taskbar.is_shown())
    });
    let (replaced, in_taskbar) = in_taskbar.unwrap_or_default();
    let wanted = if replaced { Vec::new() } else { icons };
    let Some(tray) = TRAY.get().filter(|tray| !tray.icon.is_null()) else {
        return;
    };
    BATTERY_ICONS.with(|shown| {
        let Ok(mut shown) = shown.try_borrow_mut() else {
            return;
        };
        // Once they are gone for good, not in the instant they are taken away: Windows may
        // still be writing what it remembers of them.
        if in_taskbar && shown.is_empty() && BATTERY_ICONS_REMEMBERED.replace(false) {
            forget_battery_icons();
        }
        shown.retain(|icon| {
            let keep = wanted.iter().any(|wanted| wanted.id == icon.id);
            if !keep {
                remove_icon(tray.window, u32::from(icon.id));
                destroy_icon(icon.icon);
            }
            keep
        });
        for wanted in &wanted {
            BATTERY_ICONS_REMEMBERED.set(true);
            if let Err(error) = show_battery_icon(tray.window, &mut shown, wanted, fresh) {
                log::line(format_args!("Battery icon not shown: {error}"));
            }
        }
    });
}

/// Takes out of Windows' list of icons those the batteries had before going in the taskbar.
fn forget_battery_icons() {
    let Ok(program) = std::env::current_exe() else {
        return;
    };
    let count = tray_memory::forget(&program, |number| number >= FIRST_BATTERY_ICON);
    if count > 0 {
        log::line(format_args!("Old battery icons taken out of Windows' list: {count}."));
    }
}

/// The same for the icon of the versions of Rigsapp before this one.
fn forget_other_versions() {
    let Ok(program) = std::env::current_exe() else {
        return;
    };
    let count = tray_memory::forget_other_versions(&program);
    if count > 0 {
        log::line(format_args!(
            "Icons of other versions taken out of Windows' list: {count}."
        ));
    }
}

fn show_battery_icon(window: HWND, shown: &mut Vec<ShownBattery>, wanted: &BatteryIcon, fresh: bool) -> io::Result<()> {
    let at = shown.iter().position(|icon| icon.id == wanted.id);
    let current = at.map(|at| &shown[at]);
    if !fresh && current.is_some_and(|icon| icon.look == wanted.look && icon.tooltip == wanted.tooltip) {
        return Ok(());
    }
    let add = fresh || current.is_none();
    let new_icon = if add || current.is_some_and(|icon| icon.look != wanted.look) {
        Some(create_icon(&icon::battery(small_icon_size(), wanted.look))?)
    } else {
        None
    };
    let handle = new_icon.or(current.map(|icon| icon.icon)).unwrap_or(ptr::null_mut());
    if !put_icon(window, u32::from(wanted.id), handle, &wanted.tooltip, add) {
        let error = io::Error::last_os_error();
        if let Some(icon) = new_icon {
            destroy_icon(icon);
        }
        return Err(error);
    }
    match at {
        Some(at) => {
            let icon = &mut shown[at];
            if let Some(new_icon) = new_icon {
                destroy_icon(icon.icon);
                icon.icon = new_icon;
            }
            icon.look = wanted.look;
            icon.tooltip.clone_from(&wanted.tooltip);
        }
        None => shown.push(ShownBattery {
            id: wanted.id,
            icon: handle,
            look: wanted.look,
            tooltip: wanted.tooltip.clone(),
        }),
    }
    Ok(())
}

/// Adds the icon `id` to the tray (`add`), or updates it; `false` if Explorer refused.
fn put_icon(window: HWND, id: u32, icon: HICON, tooltip: &str, add: bool) -> bool {
    let data = icon_data(window, id, icon, tooltip);
    // SAFETY: `data` is a fully initialised NOTIFYICONDATAW with its size in `cbSize`; its
    // window and icon are alive. Explorer copies what it needs.
    unsafe {
        if add {
            (Shell_NotifyIconW(NIM_ADD, &raw const data) != 0 || Shell_NotifyIconW(NIM_MODIFY, &raw const data) != 0)
                && Shell_NotifyIconW(NIM_SETVERSION, &raw const data) != 0
        } else {
            Shell_NotifyIconW(NIM_MODIFY, &raw const data) != 0
        }
    }
}

fn remove_icon(window: HWND, id: u32) {
    let data = icon_data(window, id, ptr::null_mut(), "");
    // SAFETY: as in `put_icon`; deleting an icon that is not there only fails.
    unsafe { Shell_NotifyIconW(NIM_DELETE, &raw const data) };
}

/// The size of small icons at the main screen's scale, where the tray is drawn.
fn small_icon_size() -> u32 {
    // SAFETY: no pointer.
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
    u32::try_from(size).unwrap_or(16).clamp(16, 256)
}

fn hide_icon() {
    let Some(mut tray) = TRAY.get() else {
        return;
    };
    let batteries = BATTERY_ICONS.with(|shown| shown.try_borrow_mut().map(|mut shown| std::mem::take(&mut *shown)));
    for icon in batteries.unwrap_or_default() {
        remove_icon(tray.window, u32::from(icon.id));
        destroy_icon(icon.icon);
    }
    remove_icon(tray.window, ICON_ID);
    NOTICE_ICONS.take().into_iter().for_each(destroy_icon);
    destroy_icon(tray.icon);
    tray.icon = ptr::null_mut();
    tray.look = None;
    TRAY.set(Some(tray));
}

/// Windows notifications ("toasts"), from the icon. Not shown while the icon is not in the
/// tray (the app has logged them anyway).
fn notify(notices: &[Notice]) {
    let Some(tray) = TRAY.get().filter(|tray| !tray.icon.is_null()) else {
        return;
    };
    for notice in notices {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: tray.window,
            uID: ICON_ID,
            uFlags: NIF_INFO,
            // Not during a full-screen game or presentation (Windows' quiet time).
            dwInfoFlags: NIIF_WARNING | NIIF_RESPECT_QUIET_TIME,
            ..Default::default()
        };
        copy_text(&mut data.szInfoTitle, &notice.title);
        copy_text(&mut data.szInfo, &notice.text);
        if let Some(icon) = notice.device.as_ref().and_then(notice_icon) {
            data.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON | NIIF_RESPECT_QUIET_TIME;
            data.hBalloonIcon = icon;
            // SAFETY: as in `put_icon`; the icon lives until NOTICE_ICONS lets it go.
            let shown = unsafe { Shell_NotifyIconW(NIM_MODIFY, &raw const data) } != 0;
            NOTICE_ICONS.with_borrow_mut(|icons| {
                icons.push_back(icon);
                while icons.len() > NOTICE_ICONS_KEPT {
                    icons.pop_front().into_iter().for_each(destroy_icon);
                }
            });
            if shown {
                continue;
            }
            log::line("Notification: the device's picture was refused, shown with the warning sign.");
            data.dwInfoFlags = NIIF_WARNING | NIIF_RESPECT_QUIET_TIME;
            data.hBalloonIcon = ptr::null_mut();
        }
        // SAFETY: as in `put_icon`.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &raw const data) };
    }
}

/// The picture of the device a notification is about. Windows shows it at one and a half times
/// the size of its large icons: drawn at twice that, it is only ever made smaller.
fn notice_icon(device: &NoticeDevice) -> Option<HICON> {
    // SAFETY: no pointer.
    let large = unsafe { GetSystemMetrics(SM_CXICON) };
    let drawing = device_pictures::load(&device.name).ok();
    let image = notice_picture::draw(drawing.as_ref(), kind_icon(device.kind), (large * 3).clamp(96, 256));
    create_icon(&image)
        .inspect_err(|error| {
            log::line(format_args!(
                "Notification: picture of {} not made: {error}",
                device.name
            ))
        })
        .ok()
}

/// The icon `id` of `window`, as Explorer takes it. Its clicks come to the window as
/// TRAY_MESSAGE, whatever the icon: each opens the menu.
fn icon_data(window: HWND, id: u32, icon: HICON, tooltip: &str) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: id,
        // NIF_SHOWTIP: with NOTIFYICON_VERSION_4, the tooltip is only shown on request.
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: TRAY_MESSAGE,
        hIcon: icon,
        ..Default::default()
    };
    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    copy_text(&mut data.szTip, tooltip);
    data
}

/// Copies `text` into a fixed UTF-16 field, cut to leave room for the terminating NUL (the
/// field starts zeroed).
fn copy_text(field: &mut [u16], text: &str) {
    let room = field.len().saturating_sub(1);
    for (slot, unit) in field[..room].iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
}

fn create_icon(image: &icon::Image) -> io::Result<HICON> {
    let size = i32::try_from(image.size).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mask = image.and_mask();
    let colour = image.bgra();
    // SAFETY: `mask` holds `size` rows of 1-bit pixels padded to 16 bits, and `colour` `size`
    // rows of 32-bit BGRA pixels, as CreateIcon expects for 1 plane at 32 bits per pixel; both
    // live until the end of the call, which copies them.
    let icon = unsafe { CreateIcon(ptr::null_mut(), size, size, 1, 32, mask.as_ptr(), colour.as_ptr()) };
    if icon.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(icon)
}

fn destroy_icon(icon: HICON) {
    if !icon.is_null() {
        // SAFETY: the icon came from CreateIcon and is no longer shown (or was never shown).
        unsafe { DestroyIcon(icon) };
    }
}

fn show_menu(window: HWND, x: i32, y: i32) {
    if MENU_OPEN.replace(true) {
        return;
    }
    // The user may be looking for a battery: those not heard for a while are read (the icons
    // follow, the menu does not wait).
    with_batteries(Batteries::refresh_for_menu);
    // Their files may have been changed by hand.
    follow_front();
    let mut parts = MenuParts::read();
    let mut choice = 0;
    if let Some(menu) = tray_menu::Menu::open(menu_entries(&parts), x, y) {
        show_levels_in_menu(&parts);
        choice = menu.choice();
        while stays(choice) {
            if choice != tray_menu::READ_AGAIN {
                choose(window, parts, choice);
            }
            parts = MenuParts::read();
            show_levels_in_menu(&parts);
            menu.show(menu_entries(&parts));
            choice = menu.choice();
        }
        with_channel(|channel| channel.show_levels_in_menu(false));
    }
    MENU_OPEN.set(false);
    choose(window, parts, choice);
}

/// The voice is measured for the menu only while there is one.
fn show_levels_in_menu(parts: &MenuParts) {
    let live = parts.app_menu.as_ref().is_some_and(|menu| menu.used && menu.on);
    with_channel(|channel| channel.show_levels_in_menu(live));
}

/// Whether the menu stays open after this choice, to show what it changed: all but what opens
/// something else, or quits.
fn stays(id: usize) -> bool {
    !matches!(
        id,
        0 | ID_TITLE | ID_OPEN_INTERFACE | ID_BATTERY | ID_OPEN_PROFILES | ID_QUIT
    )
}

/// Does what was chosen in a menu that showed `parts`.
fn choose(window: HWND, parts: MenuParts, choice: usize) {
    let MenuParts {
        app_menu: menu,
        profiles_menu,
        controls,
        autostart_on,
        taskbar_battery,
        ..
    } = parts;
    let notices = match choice {
        ID_OPEN_INTERFACE | ID_BATTERY => {
            if let Some(program) = interface_program() {
                start_interface(window, &program);
            }
            Vec::new()
        }
        ID_PADS..=ID_PADS_GAMES_ONLY => {
            if let Some(menu) = controls {
                change_controllers(window, menu, choice);
            }
            Vec::new()
        }
        ID_AUTOSTART => {
            toggle_autostart(window, autostart_on);
            Vec::new()
        }
        ID_TASKBAR_BATTERY => match set_taskbar_battery(!taskbar_battery) {
            Ok(()) => Vec::new(),
            Err(error) => vec![Notice::failed(
                pick("Batteries in the taskbar", "Batteries dans la barre des tâches"),
                &error,
            )],
        },
        ID_QUIT => {
            log::line("Quit chosen in the tray menu.");
            // SAFETY: our own window, destroyed once: WM_DESTROY then removes the icon, stops
            // the voice and ends the message loop.
            unsafe { DestroyWindow(window) };
            return;
        }
        ID_MICROPHONE_ON => with_app(App::toggle_on).unwrap_or_default(),
        ID_MICROPHONE_USED => with_app(|app| heard_as(app, false)).unwrap_or_default(),
        ID_MUTED => with_app(App::toggle_muted).unwrap_or_default(),
        ID_BYPASS => with_app(|app| heard_as(app, true)).unwrap_or_default(),
        ID_OPEN_PROFILES => {
            open_profiles_folder(window);
            Vec::new()
        }
        id if id >= ID_PROFILE_FIRST => {
            // The active one too: applied again (after a replug that failed…).
            if let Some(name) = profiles_menu.names.get(id - ID_PROFILE_FIRST) {
                apply_profile(name, false, Asker::Menu);
            }
            Vec::new()
        }
        ID_OWN_VOICE => {
            // The one worn, pressed again.
            let worn = menu.and_then(|menu| menu.disguise);
            worn.and_then(|worn| with_app(|app| app.toggle_disguise(&worn)))
                .unwrap_or_default()
        }
        id if id >= ID_DISGUISE_FIRST => {
            // The one worn is left as it is.
            let worn = menu.and_then(|menu| menu.disguise);
            DISGUISES
                .get(id - ID_DISGUISE_FIRST)
                .filter(|voice| worn.as_deref() != Some(**voice))
                .and_then(|voice| with_app(|app| app.toggle_disguise(voice)))
                .unwrap_or_default()
        }
        id if id >= ID_PRESET_FIRST => {
            // The one already in use is left as it is.
            let chosen = menu.and_then(|menu| {
                let chosen = menu.chosen_preset;
                menu.presets
                    .into_iter()
                    .nth(id - ID_PRESET_FIRST)
                    .filter(|name| chosen.as_deref() != Some(name.as_str()))
            });
            match chosen {
                Some(name) => match with_app(|app| app.choose_preset(&name)) {
                    Some(Ok(notices)) => notices,
                    Some(Err(error)) => {
                        log::line(format_args!("Preset {name} not chosen: {error}"));
                        vec![Notice::failed(
                            pick("Preset not chosen", "Préréglage non choisi"),
                            &error,
                        )]
                    }
                    None => Vec::new(),
                },
                None => Vec::new(),
            }
        }
        id if id >= ID_MICROPHONE_FIRST => {
            // The one already in use is left as it is.
            let chosen = menu
                .and_then(|menu| menu.microphones.into_iter().nth(id - ID_MICROPHONE_FIRST))
                .filter(|item| item.plugged && !item.chosen)
                .map(|item| item.device);
            match chosen {
                Some(device) => with_app(|app| app.choose_microphone(device)).unwrap_or_default(),
                None => Vec::new(),
            }
        }
        _ => Vec::new(),
    };
    refresh();
    notify(&notices);
}

/// Rigsapp's window, built next to the service: `Rigsapp.exe`, if it is there.
fn interface_program() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?.parent()?.join("Rigsapp.exe");
    program.is_file().then_some(program)
}

/// A click on an icon: opens Rigsapp's window, or the menu without one (as before the
/// interface existed).
fn open_interface(window: HWND, x: i32, y: i32) {
    match interface_program() {
        Some(program) => start_interface(window, &program),
        None => show_menu(window, x, y),
    }
}

/// Starts `Rigsapp.exe`; if its window is already open, the new one brings it forward and stops.
fn start_interface(window: HWND, program: &Path) {
    // The click lets this process bring a window forward: passed on to Rigsapp.exe, which is
    // not started by the program in the foreground (Windows would otherwise open its window
    // behind the others, or only flash it in the taskbar).
    // SAFETY: no pointer.
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    if let Err(error) = Command::new(program).spawn() {
        log::line(format_args!("{} not started: {error}", program.display()));
        error_box(
            window,
            &format!(
                "{}\n{}",
                pick(
                    "Rigsapp’s window could not be opened:",
                    "La fenêtre de Rigsapp n’a pas pu s’ouvrir\u{A0}:"
                ),
                reason(&error.to_string())
            ),
        );
    }
}

/// The others hear the user: with what Rigsapp does to the voice, or `raw`.
fn heard_as(app: &mut App, raw: bool) -> Vec<Notice> {
    let mut notices = Vec::new();
    if !app.is_on() {
        notices.extend(app.toggle_on());
    }
    if app.is_muted() {
        notices.extend(app.toggle_muted());
    }
    app.set_bypass(raw);
    notices
}

/// What the menu shows, read before it opens and after each change.
struct MenuParts {
    /// `Rigsapp.exe` is there: the first line opens it.
    interface: bool,
    autostart_on: bool,
    batteries: Vec<MenuDevice>,
    /// They are written in the taskbar.
    taskbar_battery: bool,
    app_menu: Option<Menu>,
    profiles_menu: ProfilesMenu,
    controls: Option<crate::gamepads::Menu>,
}

impl MenuParts {
    fn read() -> Self {
        // Without a controller, nothing to show; but handling left on can still be switched off.
        let plugged = with_plugged(|plugged| plugged.has_controller()).unwrap_or_default();
        Self {
            interface: interface_program().is_some(),
            autostart_on: autostart_on(),
            batteries: with_batteries(|batteries| batteries.menu_devices()).unwrap_or_default(),
            taskbar_battery: with_taskbar(|taskbar| taskbar.is_on()).unwrap_or_default(),
            app_menu: with_app(|app| app.menu()),
            profiles_menu: profiles::menu(),
            controls: GAMEPADS
                .with_borrow(|pads| pads.as_ref().map(crate::gamepads::Gamepads::menu))
                .filter(|pads| plugged || pads.enabled),
        }
    }
}

/// The whole menu, from top to bottom.
fn menu_entries(parts: &MenuParts) -> Vec<Entry> {
    let (id, text) = if parts.interface {
        (ID_OPEN_INTERFACE, pick("Open Rigsapp", "Ouvrir Rigsapp"))
    } else {
        (ID_TITLE, "Rigsapp")
    };
    let mut entries = vec![Entry::Head {
        id,
        text: text.to_owned(),
        detail: rigsapp_core::distribution::label(env!("CARGO_PKG_VERSION")),
    }];
    let batteries = &parts.batteries;
    entries.extend(batteries.iter().map(|device| {
        // Its kind is enough, when it is the only one of it.
        let alone = batteries.iter().filter(|other| other.kind == device.kind).count() == 1;
        device_entry(device, alone)
    }));
    // Nothing about a microphone while Rigsapp handles none: it may be used without one.
    if let Some(app_menu) = parts.app_menu.as_ref().filter(|app_menu| app_menu.used) {
        entries.push(Entry::Voice(match app_menu {
            Menu { muted: true, .. } => Voice::Muted,
            Menu { on: false, .. } => Voice::Off,
            Menu { bypass: true, .. } => Voice::Raw,
            _ => Voice::Clean,
        }));
        entries.extend(microphone_tiles(app_menu));
        entries.extend([
            microphone_entries(app_menu),
            preset_entries(app_menu),
            disguise_entries(app_menu),
            Entry::Line,
        ]);
    } else if !batteries.is_empty() {
        entries.push(Entry::Line);
    }
    entries.push(profile_entries(&parts.profiles_menu));
    entries.extend(parts.controls.map(controller_entries));
    entries.push(Entry::Line);
    let mut options = vec![item(
        ID_AUTOSTART,
        pick("Start with Windows", "Démarrer avec Windows"),
        Mark::Switch(parts.autostart_on),
    )];
    if let Some(app_menu) = parts.app_menu.as_ref().filter(|app_menu| app_menu.used) {
        options.push(item(
            ID_MICROPHONE_ON,
            pick("Microphone on", "Micro activé"),
            Mark::Switch(app_menu.on),
        ));
    }
    if !parts.batteries.is_empty() || parts.taskbar_battery {
        options.push(item(
            ID_TASKBAR_BATTERY,
            pick("Batteries in the taskbar", "Batteries dans la barre des tâches"),
            Mark::Switch(parts.taskbar_battery),
        ));
    }
    entries.push(Entry::Group(Group {
        half: true,
        chosen: String::new(),
        ..Group::choices(picture::GEAR, "Options", options)
    }));
    entries.push(item(
        ID_QUIT,
        pick("Quit Rigsapp", "Quitter Rigsapp"),
        Mark::Icon(picture::POWER),
    ));
    entries
}

fn item(id: usize, text: &str, mark: Mark) -> Entry {
    Entry::Item(Item {
        id,
        text: text.to_owned(),
        detail: String::new(),
        lights: Vec::new(),
        mark,
        enabled: true,
    })
}

/// Said, not chosen.
fn greyed(id: usize, text: &str) -> Entry {
    Entry::Item(Item {
        id,
        text: text.to_owned(),
        detail: String::new(),
        lights: Vec::new(),
        mark: Mark::Check(false),
        enabled: false,
    })
}

/// The icon of a kind of device (a character of `taskbar::glyph`), for one without a drawing.
fn kind_icon(kind: char) -> &'static str {
    match kind {
        glyph::MOUSE => picture::MOUSE,
        glyph::KEYBOARD => picture::KEYBOARD,
        glyph::HEADSET => picture::HEADSET,
        glyph::GAMEPAD => picture::CONTROLLER,
        glyph::BLUETOOTH => picture::BLUETOOTH,
        _ => picture::BATTERY,
    }
}

/// What a kind of device stands on, and what it is called.
fn kind_look(kind: char) -> (Colour, Option<&'static str>) {
    match kind {
        glyph::MOUSE => (hue::MOUSE, Some(pick("Mouse", "Souris"))),
        glyph::KEYBOARD => (hue::KEYBOARD, Some(pick("Keyboard", "Clavier"))),
        glyph::HEADSET => (hue::HEADSET, Some(pick("Headset", "Casque"))),
        glyph::GAMEPAD => (hue::CONTROLLER, Some(pick("Controller", "Manette"))),
        _ => (hue::OTHER, None),
    }
}

/// A wireless device: its drawing, its name (its kind, `alone` of it) and what is left of its
/// battery.
fn device_entry(device: &MenuDevice, alone: bool) -> Entry {
    let (level, written) = match device.look.shows {
        // French puts a (narrow, unbreakable) space before the sign.
        icon::Shows::Percent(percent) => (Some(percent), format!("{percent}{}", pick("%", "\u{202F}%"))),
        icon::Shows::Bars(bars) => {
            let bars = usize::from(bars.clamp(1, 4)) - 1;
            let words = [
                pick("Empty", "Vide"),
                pick("Low", "Faible"),
                pick("Good", "Bonne"),
                pick("Full", "Pleine"),
            ];
            (Some([6, 30, 70, 100][bars]), words[bars].to_owned())
        }
        icon::Shows::Unknown => (None, "\u{2013}".to_owned()),
    };
    let asleep = device.look.tone == Tone::Asleep;
    let (wall, kind) = kind_look(device.kind);
    Entry::Device(Device {
        id: ID_BATTERY,
        name: kind.filter(|_| alone).unwrap_or(&device.name).to_owned(),
        picture: device_pictures::load(&device.name).ok(),
        icon: kind_icon(device.kind),
        wall,
        level,
        written,
        state: if asleep { pick("Asleep", "En veille") } else { "" }.to_owned(),
        charging: device.look.tone == Tone::Charging,
        asleep,
    })
}

/// What the others hear of the user: one of three, none while the microphone is off.
fn microphone_tiles(app_menu: &Menu) -> [Entry; 3] {
    let tile = |id: usize, icon: &'static str, hue, text: &str, said: &str, on: bool| {
        Entry::Tile(Tile {
            id,
            icon,
            hue,
            text: text.to_owned(),
            said: said.to_owned(),
            on,
        })
    };
    let live = app_menu.on && !app_menu.muted;
    [
        tile(
            ID_MICROPHONE_USED,
            picture::MICROPHONE,
            hue::GREEN,
            pick("Mic", "Micro"),
            pick("Microphone on", "Micro activé"),
            live && !app_menu.bypass,
        ),
        tile(
            ID_MUTED,
            picture::MUTED,
            hue::RED,
            if app_menu.muted {
                pick("Muted", "Coupé")
            } else {
                pick("Mute", "Couper")
            },
            pick("Mute the microphone (every app)", "Couper le micro (toutes les applis)"),
            app_menu.muted,
        ),
        tile(
            ID_BYPASS,
            picture::WAVES,
            hue::CREAM,
            pick("Raw voice", "Voix brute"),
            pick("Raw voice (untouched)", "Voix brute (sans traitement)"),
            live && app_menu.bypass,
        ),
    ]
}

/// The microphones to choose from.
fn microphone_entries(app_menu: &Menu) -> Entry {
    let mut entries: Vec<Entry> = app_menu
        .microphones
        .iter()
        .enumerate()
        .map(|(index, microphone)| {
            let name = words::microphone(&microphone.device.name);
            Entry::Item(Item {
                id: ID_MICROPHONE_FIRST + index,
                text: if microphone.plugged {
                    name.to_owned()
                } else {
                    format!("{name} ({})", pick("unplugged", "débranché"))
                },
                detail: String::new(),
                lights: Vec::new(),
                mark: Mark::Check(microphone.chosen),
                enabled: microphone.plugged,
            })
        })
        .collect();
    if let Some(error) = &app_menu.list_error {
        entries.push(greyed(
            ID_NO_MICROPHONE,
            &format!("{} ({error})", pick("Not listed", "Liste illisible")),
        ));
    } else if entries.is_empty() {
        entries.push(greyed(
            ID_NO_MICROPHONE,
            pick("No microphone plugged in", "Aucun micro connecté"),
        ));
    }
    let title = pick("Microphone in use", "Micro utilisé");
    Entry::Group(Group::choices(picture::MICROPHONE, title, entries))
}

/// The voices (presets) the microphone can go through, its own checked.
fn preset_entries(app_menu: &Menu) -> Entry {
    let french = rigsapp_core::language::is_french();
    let mut entries: Vec<Entry> = app_menu
        .presets
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let chosen = app_menu.chosen_preset.as_deref() == Some(name.as_str());
            item(
                ID_PRESET_FIRST + index,
                &words::voice(name, &app_menu.presets, french),
                Mark::Check(chosen),
            )
        })
        .collect();
    if let Some(error) = &app_menu.presets_error {
        entries.push(greyed(
            ID_NO_PRESET,
            &format!("{} ({error})", pick("Not listed", "Liste illisible")),
        ));
    }
    let title = pick("My voice", "Ma voix");
    Entry::Group(Group::choices(picture::SLIDERS, title, entries))
}

/// The voice changer: the user's own voice, then those made for fun, the one worn checked.
fn disguise_entries(app_menu: &Menu) -> Entry {
    let own = item(
        ID_OWN_VOICE,
        pick("My own voice", "Ma vraie voix"),
        Mark::Check(app_menu.disguise.is_none()),
    );
    let voices = DISGUISES.iter().enumerate().map(|(index, voice)| {
        let worn = app_menu.disguise.as_deref() == Some(*voice);
        item(ID_DISGUISE_FIRST + index, disguise_name(voice), Mark::Check(worn))
    });
    let voices = std::iter::once(own).chain(voices).collect();
    let title = pick("Voice changer", "Transformer");
    Entry::Group(Group {
        columns: 2,
        ..Group::choices(picture::MASK, title, voices)
    })
}

fn disguise_name(voice: &str) -> &str {
    match voice {
        "squirrel" => pick("Squirrel", "Écureuil"),
        "helium" => pick("Helium", "Hélium"),
        "child" => pick("Child", "Enfant"),
        "high" => pick("Higher", "Plus aiguë"),
        "low" => pick("Deeper", "Plus grave"),
        "giant" => pick("Giant", "Géant"),
        "monster" => pick("Monster", "Monstre"),
        "demon" => pick("Demon", "Démon"),
        "ghost" => pick("Ghost", "Fantôme"),
        "alien" => pick("Alien", "Alien"),
        "robot" => pick("Robot", "Robot"),
        "tuned" => pick("Auto-tune", "Auto-tune"),
        "console" => pick("Old console", "Vieille console"),
        "crowd" => pick("Crowd", "Foule"),
        "radio" => pick("Walkie-talkie", "Talkie-walkie"),
        "phone" => pick("Phone", "Téléphone"),
        "megaphone" => pick("Megaphone", "Mégaphone"),
        "underwater" => pick("Underwater", "Sous l’eau"),
        "cave" => pick("Cave", "Grotte"),
        "cathedral" => pick("Cathedral", "Cathédrale"),
        other => other,
    }
}

/// Rigsapp's profiles, the active one checked, and their folder.
fn profile_entries(profiles_menu: &ProfilesMenu) -> Entry {
    let mut entries: Vec<Entry> = profiles_menu
        .names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            Entry::Item(Item {
                id: ID_PROFILE_FIRST + index,
                text: name.clone(),
                detail: profiles_menu
                    .games
                    .get(index)
                    .map_or_else(String::new, |games| played(games)),
                lights: profiles_menu.lights.get(index).cloned().unwrap_or_default(),
                mark: Mark::Check(profiles_menu.is_active(name)),
                enabled: true,
            })
        })
        .collect();
    if let Some(error) = &profiles_menu.error {
        entries.push(greyed(
            ID_NO_PROFILE,
            &format!("{} ({error})", pick("Not listed", "Liste illisible")),
        ));
    } else if entries.is_empty() {
        entries.push(greyed(
            ID_NO_PROFILE,
            pick("No profiles yet", "Aucun profil pour le moment"),
        ));
    }
    entries.push(Entry::Line);
    entries.push(item(
        ID_OPEN_PROFILES,
        pick("Open the profiles folder", "Ouvrir le dossier des profils"),
        Mark::Icon(picture::FOLDER),
    ));
    let mut group = Group::choices(picture::PROFILE, pick("Profile", "Profil"), entries);
    if group.chosen.is_empty() {
        pick("None", "Aucun").clone_into(&mut group.chosen);
    }
    Entry::Group(group)
}

/// When a profile is applied by itself: "Quand Fortnite est ouvert".
fn played(programs: &[String]) -> String {
    use rigsapp_core::program_names::game_name;
    match programs {
        [] => String::new(),
        [one] => pick("When {} is open", "Quand {} est ouvert").replace("{}", &game_name(one)),
        [one, others @ ..] => {
            let text = pick("When {} or {n} more are open", "Quand {} ou {n} autres sont ouverts");
            text.replace("{}", &game_name(one))
                .replace("{n}", &others.len().to_string())
        }
    }
}

fn controller_entries(pads: crate::gamepads::Menu) -> Entry {
    use rigsapp_core::gamepad::{Priority, State};
    let status = match pads.state {
        State::Active => pick("Controller active", "Manette active"),
        State::Shared => pick("Shared control", "Accès partagé"),
        State::Off => pick("Management off", "Gestion désactivée"),
        State::Learning => pick("Input test", "Test des commandes"),
        State::Conflict => pick("Another mapper is active", "Autre logiciel de manette actif"),
        State::Steam => pick("Steam has control", "Steam a la main"),
        State::WaitingGame => pick("Waiting for a game", "En attente d’un jeu"),
        State::WaitingDevice => pick("Waiting for a controller", "En attente d’une manette"),
        State::NoDriver => pick("ViGEmBus unavailable", "ViGEmBus indisponible"),
        State::Starting => pick("Starting…", "Démarrage…"),
        State::Locked => pick("Session locked", "Session verrouillée"),
        _ => pick("See the Controllers page", "Regarde la page Manettes"),
    };
    let choice = |id: usize, text: &str, mark: Mark| {
        Entry::Item(Item {
            id,
            text: text.to_owned(),
            detail: String::new(),
            lights: Vec::new(),
            mark,
            enabled: pads.state != State::InvalidSettings,
        })
    };
    let first = |priority: Priority| Mark::Check(pads.priority == priority);
    Entry::Group(Group {
        icon: picture::CONTROLLER,
        title: pick("Controllers", "Manettes").to_owned(),
        chosen: status.to_owned(),
        lights: Vec::new(),
        columns: 1,
        half: false,
        entries: vec![
            greyed(ID_PADS_STATE, status),
            choice(
                ID_PADS,
                pick("Enable controller support", "Gérer mes manettes"),
                Mark::Switch(pads.enabled),
            ),
            choice(
                ID_PADS_GAMES_ONLY,
                pick("Only in games with a profile", "Seulement dans les jeux avec un profil"),
                Mark::Switch(pads.games_only),
            ),
            Entry::Line,
            choice(
                ID_PADS_STEAM,
                pick("Steam first", "Steam en priorité"),
                first(Priority::Steam),
            ),
            choice(
                ID_PADS_STEAM_GAME,
                pick("Steam games only", "Steam en jeu uniquement"),
                first(Priority::SteamGame),
            ),
            choice(
                ID_PADS_RIGSAPP,
                pick("Keep Rigsapp active", "Garder Rigsapp actif"),
                first(Priority::Rigsapp),
            ),
        ],
    })
}

fn change_controllers(window: HWND, menu: crate::gamepads::Menu, command: usize) {
    use crate::gamepads::Quick;
    use rigsapp_core::gamepad::Priority;
    let action = match command {
        ID_PADS => Quick::Enable(!menu.enabled),
        ID_PADS_GAMES_ONLY => Quick::GamesOnly(!menu.games_only),
        ID_PADS_STEAM => Quick::Priority(Priority::Steam),
        ID_PADS_STEAM_GAME => Quick::Priority(Priority::SteamGame),
        ID_PADS_RIGSAPP => Quick::Priority(Priority::Rigsapp),
        _ => return,
    };
    let result = GAMEPADS.with_borrow_mut(|pads| pads.as_mut().map(|p| p.quick(menu, action)));
    if let Some(ReplyBody::Error { message }) = result {
        log::line(format_args!("Controller menu: {message}"));
        error_box(
            window,
            pick(
                "Could not save. Reopen the Controllers page to check your settings.",
                "Enregistrement impossible. Rouvre la page Manettes pour vérifier les réglages.",
            ),
        );
    }
}

/// Shows the profiles' folder in Explorer (created if needed).
fn open_profiles_folder(window: HWND) {
    let opened = profiles::folder().and_then(|folder| {
        Command::new("explorer.exe")
            .arg(&folder)
            .spawn()
            .map(drop)
            .map_err(|error| format!("cannot start Explorer: {error}"))
    });
    if let Err(error) = opened {
        log::line(format_args!("Profiles folder not opened: {error}"));
        error_box(
            window,
            &format!(
                "{}\n{}",
                pick(
                    "The profiles folder could not be opened:",
                    "Le dossier des profils n’a pas pu s’ouvrir\u{A0}:"
                ),
                reason(&error.to_string())
            ),
        );
    }
}

fn toggle_autostart(window: HWND, was_on: bool) {
    match set_autostart(!was_on) {
        Ok(message) => log::line(message),
        Err(error) => {
            log::line(format_args!("Start with Windows could not be changed: {error}"));
            error_box(
                window,
                &format!(
                    "{}\n{}",
                    pick(
                        "“Start with Windows” could not be changed:",
                        "«\u{A0}Démarrer avec Windows\u{A0}» n’a pas pu être changé\u{A0}:"
                    ),
                    reason(&error.to_string())
                ),
            );
        }
    }
}

/// Turns "Start with Windows" on or off; the line for the log.
fn set_autostart(on: bool) -> io::Result<String> {
    if !on {
        autostart::disable()?;
        return Ok("Start with Windows: off.".to_owned());
    }
    let program = std::env::current_exe()?;
    let previous = autostart::registered_command();
    autostart::enable(&program)?;
    let command = autostart::command_for(&program);
    Ok(match previous {
        Some(previous) if previous != command => format!("Start with Windows: on ({command}, was {previous})."),
        _ => format!("Start with Windows: on ({command})."),
    })
}

fn error_box(window: HWND, text: &str) {
    let text = wide(text);
    let caption = wide("Rigsapp");
    // SAFETY: the strings are NUL-terminated UTF-16 buffers that live until the box closes;
    // `window` is alive.
    unsafe { MessageBoxW(window, text.as_ptr(), caption.as_ptr(), MB_OK | MB_ICONERROR) };
}

/// The menu with made-up contents, for `tray_menu::win32::tests`: `shown` names what differs from
/// the usual one ("muted", "many", "bare").
#[cfg(test)]
pub fn made_up_menu(shown: &str) -> Vec<Entry> {
    use rigsapp_audio::{DeviceInfo, Direction};

    let device = |name: &str, kind: char, percent: u8, tone: Tone| MenuDevice {
        name: name.to_owned(),
        kind,
        look: BatteryLook {
            shows: icon::Shows::Percent(percent),
            tone,
        },
    };
    let mut batteries = vec![
        device("HyperX Cloud Alpha Wireless", glyph::HEADSET, 25, Tone::Normal),
        device("G502 X LIGHTSPEED", glyph::MOUSE, 59, Tone::Normal),
    ];
    if shown == "many" {
        batteries.extend([
            device("Keychron K2 HE", glyph::KEYBOARD, 4, Tone::Critical),
            device("Xbox Wireless Controller", glyph::GAMEPAD, 15, Tone::Low),
            device("Galaxy Buds2 Pro", glyph::BLUETOOTH, 72, Tone::Charging),
            device("MX Master 3S", glyph::MOUSE, 100, Tone::Asleep),
        ]);
    }
    let microphone = |name: &str, chosen: bool| MicrophoneItem {
        device: DeviceInfo::known(Direction::Capture, name, name),
        chosen,
        plugged: true,
    };
    let app_menu = Menu {
        used: shown != "bare",
        on: shown != "off",
        bypass: false,
        muted: shown == "muted",
        disguise: None,
        microphones: vec![
            microphone("Microphone (USB Advanced Audio Device)", true),
            microphone("Microphone (Logi Webcam)", false),
        ],
        list_error: None,
        presets: ["Auto-1700000000", "broadcast", "raw", "voice-clean"]
            .map(str::to_owned)
            .to_vec(),
        chosen_preset: Some("Auto-1700000000".to_owned()),
        presets_error: None,
    };
    menu_entries(&MenuParts {
        interface: true,
        autostart_on: true,
        batteries: if shown == "bare" { Vec::new() } else { batteries },
        taskbar_battery: false,
        app_menu: Some(app_menu),
        profiles_menu: ProfilesMenu {
            names: vec!["Bureau".to_owned(), "Jeu".to_owned()],
            lights: vec![
                vec![[0xFF, 0x9A, 0x5A], [0xFF, 0x5C, 0x8A], [0x7A, 0x5C, 0xFF]],
                vec![
                    [0xE8, 0xF0, 0x4A],
                    [0x5A, 0xF0, 0x6A],
                    [0x4A, 0xF0, 0xE0],
                    [0x5A, 0x7A, 0xFF],
                ],
            ],
            games: vec![Vec::new(), vec!["FortniteClient-Win64-Shipping.exe".to_owned()]],
            active: (shown != "bare").then(|| "Jeu".to_owned()),
            error: None,
        },
        controls: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_the_icon_position() {
        assert_eq!(anchor(0x0438_0780), (1920, 1080));
        // A screen left of the main one: x = -100 (0xFF9C), y = 50.
        assert_eq!(anchor(0x0032_FF9C), (-100, 50));
        assert_eq!(anchor(0xFFFF_FFFF), (-1, -1));
    }

    #[test]
    fn texts_fit_their_fields() {
        let data = icon_data(ptr::null_mut(), ICON_ID, ptr::null_mut(), "Rigsapp: microphone off");
        let expected: Vec<u16> = "Rigsapp: microphone off".encode_utf16().collect();
        assert!(data.szTip.starts_with(&expected));
        assert_eq!(data.szTip[expected.len()], 0, "NUL-terminated");

        // Too long: cut, and still NUL-terminated.
        let data = icon_data(ptr::null_mut(), ICON_ID, ptr::null_mut(), &"x".repeat(500));
        assert_eq!(data.szTip[126], u16::from(b'x'));
        assert_eq!(data.szTip[127], 0);
    }
}
