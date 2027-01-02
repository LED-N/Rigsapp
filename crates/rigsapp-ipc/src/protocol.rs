//! The messages between Rigsapp's service and its clients, as JSON: one JSON object per pipe
//! message.
//!
//! ```text
//! → {"id":2,"request":"set-microphone-on","on":false}
//! ← {"id":2,"reply":"done","warnings":[]}
//! ← {"event":"state","microphone":{"on":false,…},"autostart":false}
//! ```
//!
//! A client sends [`Request`]s, each with an `id` of its choice; the service answers each with
//! a [`Reply`] carrying the same `id`, and sends [`Event`]s (no `id`) to the clients that
//! subscribed. Commands set a value (`"on": false`) rather than toggle it: sending one twice
//! changes nothing more.
//!
//! Versions: [`PROTOCOL`] is checked by [`RequestBody::Hello`]. A request, reply, event or
//! status this side does not know is read as `Unknown` instead of failing, and fields it does
//! not know are ignored: a newer client gets an error reply, not a broken connection.
//!
//! In Rust, an `enum` whose variants carry data is a tagged union (like `std::variant`, with a
//! name per alternative); `#[serde(tag = "request")]` writes the variant's name in the field
//! `request`, next to its data. `#[derive(Serialize, Deserialize)]` generates the conversion
//! code when compiling: there is no reflection at run time.

use std::collections::BTreeMap;

use rigsapp_core::actions::{Action, Assigned};
use rigsapp_core::cooling::{Choice, Choices, Unit};
use rigsapp_core::decks::{self, Edit, Info, Rest, Shape};
use rigsapp_core::habits::Habits;
use rigsapp_core::keyboard_setup::{Part, PcKey, Setup};
use rigsapp_core::lamps::{Found, Lamp, LampLight, Linked, Linking, Scene};
use rigsapp_core::light_show::{Colour, Effect, Idle, Reaction, Show};
use rigsapp_core::light_sync::{Follower, LitPart, OwnLights, Sync};
use rigsapp_core::macros::{Macro, Play};
use rigsapp_core::matches::{Game, Look, Looks};
use rigsapp_core::mix_rules::MixRules;
use rigsapp_core::onboard_profile::OnboardContent;
use serde::{Deserialize, Serialize};

use crate::logitech::{DeviceSetting, LogitechDetails, LogitechDevice, LogitechEdit};

/// Version of these messages. Client and service are built together: a difference means a
/// service still running from an older build.
///
/// 2: Rigsapp's profiles (`apply-profile`, the active profile in the state).
/// 3: the battery of wireless devices (`batteries`, and in the state).
/// 4: the interface's home page (the devices plugged in, in the state and read in detail with
///    `devices`; `profiles`; the `stopping` event).
/// 5: the interface's microphone page: the microphone is optional (`unused` until
///    `set-microphone-used`), `presets` and `choose-preset`, the `levels` event 25 times a
///    second while a client watches them (`watch-levels`).
/// 6: the settings of each effect of the microphone's preset (`preset`, `edit-preset`,
///    `save-preset-as`, `delete-preset`; `preset_revision` in the state).
/// 7: the trial in the headset (`start-trial`, `end-trial`, `reset-trial`, `try-preset`,
///    `set-trial-listening`, `set-trial-source`, `set-trial-recording`, `set-trial-bypass`,
///    `outputs`, `choose-trial-output`; `trial` in `preset`, `edit-preset` and
///    `save-preset-as`; the trial in the state), and the `restore-original` change.
/// 8: no trial apart any more: the headset plays the microphone's own preset (`listen`,
///    `record-take`, `forget-take`, `set-headset-bypass`, `outputs`, `choose-headset-output`;
///    the headset in the state), "undo my changes" (`mark-preset`, `undo-preset-changes`,
///    `can_undo` in the state), and the main settings of each effect (`main`).
/// 9: the interface's mouse page: `mouse`, `edit-mouse`, `mark-mouse`, `undo-mouse-changes`;
///    `mouse_revision` in the state.
/// 10: the `remove-dpi-slot` change of a mouse (the default and shift slots keep their DPI),
///    and `not_written` in `mouse` (why the last changes did not reach the mouse's memory).
/// 11: the interface's keyboard page: `keyboard`, `edit-keyboard`, `mark-keyboard`,
///    `undo-keyboard-changes`; `keyboard_revision` in the state.
/// 12: passive HID and audio inventory with capabilities and local instance keys.
/// 13: isolated gamepad worker and studio features.
/// 14: first microphone selection and revision-checked controller edits.
/// 15: a wireless headset's own settings: `headset-settings`, `edit-headset-settings`;
///    `headset_revision` in the state.
/// 16: keyboards that store no colours: `stores` and `own_lighting` in `keyboard`, the
///    `own-lighting` change.
/// 17: what a keyboard with magnetic switches does besides its colours, every day and per
///    game: `keyboard-setup`, `edit-keyboard-setup`; `setup_revision` in the state.
/// 18: the batteries written in the taskbar (`set-taskbar-battery`; `taskbar_battery` in the state).
/// 19: the microphone muted for every program (`set-microphone-muted`, `muted` in the state),
///    and the user's own voice in their headphones (`set-own-voice`, `own_voice` in the
///    headset's state).
/// 21: what such a keyboard keeps in its own memory (`stored` in `keyboard-setup`), and the
///    changes `store` and `restore-stored`. (20 was only a merge of the two before.)
/// 22: lighting effects: `effects` and `show` in `keyboard`, the changes `effect`, `reaction`
///    and `idle` of a keyboard, and the `light` part of a game's setup.
/// 24: what a button or a key has the PC do, and the user's macros (`library`, `macro`,
///    `edit-library`; the `pc` action of a mouse button, macros given to one by name); a
///    mouse's sleep delays, angle snapping and profile names; a profile applied by itself while
///    a game is in front (`game_profile` in the state, `profiles-changed`); the names of a
///    keyboard's own profiles, and `import-stored`. (23: the webcam's.)
/// 26: a mouse that keeps all it is given, with settings of its own (`tuning` in `mouse`; the
///    changes `report-rate-hz`, `debounce`, `lift-off`, `ripple-control`, `motion-sync`,
///    `sleep-delay` and `dpi-colour`).
/// 27: the profiles a keyboard plays by itself (`onboard`, `store-onboard`, `restore-onboard`,
///    `choose-onboard`; `onboard` in `keyboard`: how many it has).
/// 28: Logitech devices set whatever their model (`logitech`, `edit-logitech`; `logitech` and
///    `logitech_revision` in the state); `settings` and `untested` in `mouse`, the change
///    `setting` of a mouse.
/// 29: the keys G1, G2… of Logitech's gaming keyboards, and their lights (`lighting` in
///    `logitech`, the change `lighting`).
/// 30: Razer's devices, among Logitech's (`maker` in `logitech`), how deep keys act (`depth`,
///    the change `depth`), the lights `reactive` and `starlight`, `paced`.
/// 31: Corsair's devices, among the same (`maker`; controls from 0x8000).
/// 32: the voice changer (`set-disguise`; `disguise` in the microphone's state; the action
///    `change-voice` of a button).
/// 33: the mice of the small makers, among the same (`maker`; controls from 0xA000; `keeps` and
///    `clicks_only` in `logitech`).
/// 34: the keyboards of Wooting and Keychron, among the same (`maker`; controls from 0xB000).
/// 35: the mice and headsets of SteelSeries, among the same (`maker`; controls from 0xC000;
///    `single_keys` and `guessed` in `logitech`).
/// 36: the headsets, mice, keyboards and microphones of HyperX, among the same (`maker`).
/// 37: fans, pumps and coolers (`cooling`, `set-cooling`, `mark-cooling`, `undo-cooling-changes`;
///    `cooling` in the state).
/// 38: decks of keys with pictures (`deck`, `edit-deck`, `mark-decks`, `undo-deck-changes`; `decks`
///    and `deck_revision` in the state).
/// 39: `lift-off` of a mouse in tenths of a millimetre (`lift_off_tenths`, `lift_offs_tenths`).
/// 40: the soundboard (`sounds`, `add-sound`, `edit-sound`, `play-sound`, `stop-sounds`;
///    `sounds_revision` and `sounds_playing` in the state; `play-sound` and `stop-sounds` of a button).
/// 41: the light every device shows together (`set-light-sync`, `lights` in the state).
/// 44: the language of the menu, the notifications and the screens (`language-changed`; 42 and 43
///    were never used).
/// 45: the lights inside the PC, each by itself (`set-own-lights`, `own` and `parts` of `lights`).
/// 46: the connected lamps of the room (`lamps`, `set-lamps`, `follow-lamps`, `search-lamps`,
///    `link-lamps`, `stop-linking-lamps`, `unlink-lamps`, `play-lamp-scene`; `lamps` in the state).
/// 47: how long a battery lasts (`battery-history`).
/// 48: a GIF or a short video on the keys (`clip` effects and their `film`).
/// 49: a League of Legends match on the keys (`league` of `edit-keyboard` and in `keyboard`).
/// 50: matches of other games on the keys (`match` of `edit-keyboard`, `matches` and `missing_games` in
///    `keyboard`, instead of `league`).
/// 51: which keys a keyboard's own memory plays without Rigsapp (`pc_keys` of `stored`, in
///    `keyboard-setup`).
/// 52: the equalizer of the headphones (`set-equalizer`, `equalizer` in the state).
/// 53: a part of the PC whose lights nothing changes (`no-way` of `needs`, in `parts`).
/// 54: whether the output the equalizer's sound goes through is silent (`alone` in `equalizer`).
/// 55: why a part of the PC does not take its light (`problem` of `parts`).
/// 56: a ready-made look on every device (`scene` of a `look`), and what it needs on a keyboard:
///    more `effect`s, and the `glow` of a pressed key.
/// 57: what Rigsapp does by itself in Windows' mixer (`set-mix-rules`, `mix_rules` in the state),
///    and everywhere else (`set-habits`, `habits`),
///    hours and more devices in a profile, more temperatures in `cooling`.
pub const PROTOCOL: u32 = 57;

/// The largest message either side accepts.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// Level of silence in a [`Meter`] or [`Levels`] (JSON has no -∞).
pub const SILENCE_DBFS: f32 = -200.0;

/// Client → service.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Chosen by the client; the reply carries it back.
    pub id: u32,
    /// `flatten`: the request's fields sit next to `id`, in the same JSON object (so no
    /// request may have a field named `id`).
    #[serde(flatten)]
    pub body: RequestBody,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "kebab-case")]
pub enum RequestBody {
    /// First request of a connection: which program connects, in which version. The service
    /// answers [`ReplyBody::Welcome`].
    Hello {
        protocol: u32,
        client: String,
    },
    /// Answered with [`ReplyBody::State`].
    State,
    Gamepads,
    GamepadStatus,
    /// Schedule a passive hardware rescan, e.g. after installing verified labels.
    RefreshInventory,
    SetGamepads {
        expected_revision: u64,
        settings: Box<rigsapp_core::gamepad::Settings>,
    },
    /// The microphones the service can use: [`ReplyBody::Microphones`].
    Microphones,
    /// Whether Rigsapp handles a microphone at all. Unused (the first time), it opens none and
    /// warns about nothing (VB-CABLE missing…): Rigsapp may be used for a mouse and a keyboard
    /// only. Used, the first time: the Windows default microphone, on. No longer used: the
    /// streams close and the microphone chosen is forgotten (each microphone's preset is kept).
    SetMicrophoneUsed {
        used: bool,
    },
    /// Off closes the streams: the microphone is released.
    SetMicrophoneOn {
        on: bool,
    },
    /// On: the microphone untouched (to compare).
    SetBypass {
        on: bool,
    },
    /// First use only. Never open a default or a different input while resolving this ID.
    StartMicrophone {
        microphone_id: String,
    },
    /// By its Windows endpoint ID, from [`RequestBody::Microphones`].
    ChooseMicrophone {
        microphone_id: String,
    },
    /// The presets to choose from: [`ReplyBody::Presets`].
    Presets,
    /// The preset of the service's microphone, kept for it in the settings (as
    /// `rigsapp-cli audio use`); the voice moves to it without a click.
    ChoosePreset {
        name: String,
    },
    /// The preset of the service's microphone, effect by effect: [`ReplyBody::Preset`].
    Preset,
    /// Changes the preset of the service's microphone: heard at once (by the headset too),
    /// saved a second after the last change (one of Rigsapp's own becomes the user's own
    /// version of it, which replaces it). Answered with [`ReplyBody::Preset`], as it is now.
    EditPreset {
        edit: PresetEdit,
    },
    /// Saves the preset of the service's microphone, as it is now, as a new preset `name`
    /// (letters, digits, spaces, - and _), and chooses it.
    SavePresetAs {
        name: String,
    },
    /// Deletes the user's preset `name`. Their own version of one of Rigsapp's: Rigsapp's is
    /// back. A microphone that went through it goes through the default one.
    DeletePreset {
        name: String,
    },
    /// What "undo my changes" goes back to, from now on: each preset as it is before its
    /// first change from here (the microphone page opens).
    MarkPreset,
    /// The microphone's preset back to how it was before its first change since
    /// [`RequestBody::MarkPreset`]: heard at once, saved. Nothing to do if it is so already.
    UndoPresetChanges,

    Listen {
        to: Listening,
    },
    /// On: records a take of the microphone (10 s at most; the headset stops meanwhile), kept
    /// in memory only, replacing the one before. Off: stops sooner.
    RecordTake {
        on: bool,
    },
    /// The take is freed (the user is done with it: the microphone page closed); the headset
    /// stops if it played it.
    ForgetTake,
    /// On: the headset plays the microphone (or the take) untouched, to compare. What goes out
    /// to the other programs does not change.
    SetHeadsetBypass {
        on: bool,
    },
    /// On: Windows mutes the microphone for every program, whether it listens to it directly or
    /// to Rigsapp's voice. Off: heard again.
    SetMicrophoneMuted {
        on: bool,
    },
    /// On: the user hears their microphone, untouched and with little delay, in the headset's
    /// output until turned off. `volume`: 5 to 100, 50 being the microphone as it is.
    SetOwnVoice {
        on: bool,
        volume: u8,
    },
    /// The equalizer of the headphones `headphones`: Windows plays into `through`, another output,
    /// where Rigsapp takes the sound, and gives its own output back once off. Both by their
    /// endpoint IDs; empty: as they were.
    SetEqualizer {
        on: bool,
        #[serde(default)]
        headphones: String,
        #[serde(default)]
        through: String,
        /// In dB, ten of them, the lowest sounds first.
        bands: Vec<i8>,
    },
    /// What Rigsapp does by itself in Windows' mixer, from now on ([`State::mix_rules`]).
    SetMixRules {
        rules: MixRules,
    },
    /// What Rigsapp does by itself, from now on ([`State::habits`]).
    SetHabits {
        habits: Habits,
    },
    /// The voice changer: a voice put on over the microphone's preset, whatever the preset,
    /// until taken off (`None`) or the service stops.
    SetDisguise {
        #[serde(default)]
        disguise: Option<Disguise>,
    },
    /// The outputs the headset can play to: [`ReplyBody::Outputs`].
    Outputs,
    /// The headset plays to this output from now on (by its endpoint ID, from
    /// [`RequestBody::Outputs`]).
    ChooseHeadsetOutput {
        output_id: String,
    },
    /// "Start with Windows".
    SetAutostart {
        on: bool,
    },
    /// The wireless devices' batteries written in the taskbar, instead of an icon each.
    SetTaskbarBattery {
        on: bool,
    },
    /// The user chose the language Rigsapp speaks (`rigsapp_core::language`, kept by whoever asks).
    LanguageChanged,
    /// Applies Rigsapp's profile `name` and makes it the active one; `store` also stores it in
    /// the devices (a keyboard's colours). Answered with [`ReplyBody::ProfileApplied`] once the
    /// devices are done: seconds, not milliseconds.
    ApplyProfile {
        name: String,
        store: bool,
    },
    /// Reads again the battery of the wireless devices connected now. Answered with
    /// [`ReplyBody::Batteries`] once read: a second or two.
    Batteries,
    /// What the service remembers of the battery of the device named `name` (as in
    /// [`State::batteries`]), and what it makes of it ([`ReplyBody::BatteryHistory`]). No device
    /// is asked anything.
    BatteryHistory {
        name: String,
    },
    /// Reads what the devices plugged in say now (a mouse's profile and DPI…). Answered with
    /// [`ReplyBody::Devices`] once read: a second or two.
    Devices,
    /// What mouse `device` (its id in the device base) has in its onboard profiles, with
    /// profile `profile` (1-based; none: the active one) in detail ([`ReplyBody::Mouse`]).
    /// Answered once the mouse is read.
    Mouse {
        device: String,
        #[serde(default)]
        profile: Option<u8>,
    },
    /// Changes mouse `device` (read with `mouse` first). Permanent: checked and answered at
    /// once ([`ReplyBody::Mouse`], showing the change), applied at once where the mouse allows
    /// it (the DPI and lighting of the active profile), and written to the mouse's memory a
    /// second after the last change. With `ram`: live only, until a replug or a profile switch
    /// (the DPI, the lighting and the DPI slot in use), answered once done. `profile` as in
    /// `mouse`.
    EditMouse {
        device: String,
        #[serde(default)]
        profile: Option<u8>,
        #[serde(default)]
        ram: bool,
        edit: MouseEdit,
    },
    /// Remembers the profiles of mouse `device` as they are now (the interface sends it when
    /// the mouse page opens), for `undo-mouse-changes`.
    MarkMouse {
        device: String,
    },
    /// Puts the profiles of mouse `device` back as they were at `mark-mouse` (written a second
    /// later, as any change). Enabling, disabling and choosing profiles are not undone.
    /// Answered with [`ReplyBody::Mouse`], showing `profile` as in `mouse`.
    UndoMouseChanges {
        device: String,
        #[serde(default)]
        profile: Option<u8>,
    },
    /// What keyboard `device` (its id in the device base) shows: its keys, where they are and
    /// their colours ([`ReplyBody::Keyboard`]). Answered once the keyboard is read.
    Keyboard {
        device: String,
    },
    /// Changes keyboard `device` (read with `keyboard` first). Checked and answered at once
    /// ([`ReplyBody::Keyboard`], showing the change) and shown by the keyboard at once.
    /// Permanent: the colours are stored in the keyboard's memory a second after the last
    /// change (and in the active profile when it sets this keyboard's colours); the
    /// brightness, which the keyboard cannot store, is remembered by Rigsapp. With `ram`:
    /// shown only, until `end-trial`, a replug or the keyboard page closing.
    EditKeyboard {
        device: String,
        #[serde(default)]
        ram: bool,
        edit: KeyboardEdit,
    },
    /// Remembers the colours and brightness of keyboard `device` as they are now (the
    /// interface sends it when the keyboard page opens), for `undo-keyboard-changes`.
    MarkKeyboard {
        device: String,
    },
    /// Puts the colours and brightness of keyboard `device` back as they were at
    /// `mark-keyboard` (stored a second later, as any change). Answered with
    /// [`ReplyBody::Keyboard`].
    UndoKeyboardChanges {
        device: String,
    },
    /// What keyboard `device` does besides its colours (depths, actions, screen), every day or
    /// (`program`: "cs2.exe") while a game is in front: [`ReplyBody::KeyboardSetup`].
    KeyboardSetup {
        device: String,
        #[serde(default)]
        program: Option<String>,
    },
    /// Changes it: the keyboard does it at once, and Rigsapp's file keeps it. Answered like
    /// `keyboard-setup`, for the same `program` (for the game added, once one is).
    EditKeyboardSetup {
        device: String,
        #[serde(default)]
        program: Option<String>,
        /// The [`SetupDetails::version`] the change was made on. A part is sent whole: `set` is
        /// refused when another client changed the setups since. `None`: whatever they are.
        #[serde(default)]
        over: Option<u64>,
        edit: SetupEdit,
    },
    /// One of the profiles in keyboard `device`'s own memory ([`KeyboardDetails::onboard`]):
    /// its lighting, what its keys do, its competition mode. `profile`: from 1; absent, the one
    /// in use. Answered, as the three below, with [`ReplyBody::Onboard`] once the keyboard is
    /// read.
    Onboard {
        device: String,
        #[serde(default)]
        profile: Option<u8>,
    },
    /// **Writes** `content` in that profile, after a backup of all of them. What `content` says
    /// is unknown stays as it is.
    StoreOnboard {
        device: String,
        profile: u8,
        content: Box<OnboardContent>,
    },
    /// **Writes** that profile as it was before Rigsapp first wrote in the keyboard.
    RestoreOnboard {
        device: String,
        profile: u8,
    },
    /// The keyboard uses that profile from now on, as with its own keys.
    ChooseOnboard {
        device: String,
        profile: u8,
    },
    /// The own settings of the wireless headset plugged in (its dongle):
    /// [`ReplyBody::HeadsetSettings`], once it is read. (`listen` and the like are about what
    /// the headset plays; this is about the headset itself.)
    HeadsetSettings,
    /// Changes one of them, at once and in the headset itself. Answered with
    /// [`ReplyBody::HeadsetSettings`], read back from it.
    EditHeadsetSettings {
        edit: HeadsetEdit,
    },
    /// What Logitech device `key` ([`State::logitech`]) lets Rigsapp set:
    /// [`ReplyBody::Logitech`], as last read, or read again when it is there.
    Logitech {
        key: String,
    },
    /// Changes it: in the device at once, and remembered, to be given back when it comes back.
    /// Answered with [`ReplyBody::Logitech`], read back from it.
    EditLogitech {
        key: String,
        edit: LogitechEdit,
    },
    /// How everything that cools the PC turns: [`ReplyBody::Cooling`]. A client that shows it
    /// asks again every 2 s or so: nothing is measured for it otherwise.
    Cooling,
    /// What a fan or a pump must do from now on. Answered with [`ReplyBody::Cooling`].
    SetCooling {
        /// [`Unit::key`].
        unit: String,
        /// `rigsapp_core::cooling::Channel::id`.
        channel: String,
        choice: Choice,
    },
    /// Remembers what every fan does, for [`RequestBody::UndoCoolingChanges`].
    MarkCooling,
    /// Answered with [`ReplyBody::Cooling`].
    UndoCoolingChanges,
    /// The light every device shows together, from now on ([`State::lights`]). Nothing is
    /// written in a device.
    SetLightSync {
        sync: Sync,
    },
    /// The light of each part of the PC ([`LightsState::parts`]), all of them: one that is not named
    /// gets the light it came with. One that changes no longer follows the light of all the devices.
    SetOwnLights {
        lights: OwnLights,
    },
    /// The connected lamps of the room: [`ReplyBody::Lamps`], as each request below. A client that
    /// shows them asks again every 3 s or so: nothing is asked of them for it otherwise.
    Lamps,
    /// The light of these lamps, by [`Lamp::id`]. One that moves lasts as long as the service runs.
    SetLamps {
        lights: BTreeMap<String, LampLight>,
    },
    /// The lamps show the light of all the devices ([`State::lights`]), but for some. Turning it
    /// on turns that light on.
    FollowLamps {
        on: bool,
        #[serde(default)]
        left_out: Vec<String>,
    },
    /// Looks for lamps on the home network, for about 5 s; or for a bridge `at` this address, or
    /// where its maker's site says there is one.
    SearchLamps {
        #[serde(default)]
        at: Option<String>,
        #[serde(default)]
        ask_maker: bool,
    },
    /// Waits up to a minute for the user to press the button of one that was found, then uses it.
    LinkLamps {
        found: String,
    },
    StopLinkingLamps,
    /// Forgets a bridge or a lamp ([`Linked::id`]).
    UnlinkLamps {
        linked: String,
    },
    PlayLampScene {
        scene: String,
    },
    /// What is on a deck ([`DeckInfo::deck`]), and one of its pages: the one it shows if the client
    /// names none. Answered with [`ReplyBody::Deck`].
    Deck {
        deck: String,
        #[serde(default)]
        profile: Option<usize>,
        #[serde(default)]
        page: Option<u16>,
    },
    /// Changes it, at once and in the user's file. Answered with [`ReplyBody::Deck`], with the page
    /// named.
    EditDeck {
        deck: String,
        #[serde(default)]
        profile: Option<usize>,
        #[serde(default)]
        page: Option<u16>,
        edit: Box<Edit>,
    },
    /// Remembers what is on every deck, for [`RequestBody::UndoDeckChanges`].
    MarkDecks,
    /// Answered with [`ReplyBody::Deck`].
    UndoDeckChanges {
        deck: String,
        #[serde(default)]
        profile: Option<usize>,
        #[serde(default)]
        page: Option<u16>,
    },
    /// The soundboard: [`ReplyBody::Sounds`].
    Sounds,
    /// Makes a sound of an audio file (a full path). Answered with [`ReplyBody::Sounds`] once done:
    /// seconds, for a long file.
    AddSound {
        file: String,
    },
    /// Changes the soundboard, at once and in the user's file. Answered with [`ReplyBody::Sounds`].
    EditSound {
        edit: rigsapp_core::soundboard::Edit,
    },
    /// Plays a sound from its start, or stops it.
    PlaySound {
        sound: String,
        on: bool,
        /// In the user's headset only, to try it.
        #[serde(default)]
        only_me: bool,
    },
    /// Stops every sound.
    StopSounds,
    /// Rigsapp's profiles: [`ReplyBody::Profiles`].
    Profiles,
    /// The client wrote or deleted a profile's file: the games they are for are looked at again.
    ProfilesChanged,
    /// The user's actions and macros: [`ReplyBody::Library`].
    Library,
    /// One macro, step by step: [`ReplyBody::Macro`].
    Macro {
        name: String,
    },
    /// Changes them, at once and in the user's file. Answered with [`ReplyBody::Library`].
    EditLibrary {
        edit: LibraryEdit,
    },
    /// From now on, [`Event::State`] at each change (the first one right away) and, with
    /// `meters`, [`Event::Meter`] every second while the microphone runs.
    Subscribe {
        meters: bool,
    },
    /// On: [`Event::Levels`] every 40 ms while the microphone runs, to a subscribed client;
    /// off: none. Only while a level meter is on screen: nothing is measured while no client
    /// watches. Forgotten when the client leaves.
    WatchLevels {
        on: bool,
    },
    /// Stops the service.
    Quit,
    /// A request this version does not know.
    #[serde(other)]
    Unknown,
}

/// Service → client: a reply or an event. `untagged`: told apart by their fields (a reply has
/// an `id` and a `reply`, an event an `event`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Message {
    Reply(Box<Reply>),
    Event(Event),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    /// The request's.
    pub id: u32,
    /// As in [`Request`]: no reply may have a field named `id`.
    #[serde(flatten)]
    pub body: ReplyBody,
}

// One at a time, read and dropped: a box would only add an allocation.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "kebab-case")]
pub enum ReplyBody {
    Welcome {
        protocol: u32,
        /// The service's version.
        service: String,
    },
    State(State),
    Gamepads {
        settings: Box<rigsapp_core::gamepad::Settings>,
        status: rigsapp_core::gamepad::Status,
    },
    GamepadStatus {
        status: rigsapp_core::gamepad::Status,
    },
    Microphones {
        microphones: Vec<Microphone>,
    },
    /// The presets, sorted by name; `chosen`: the one kept for the service's microphone (none:
    /// the default one, or no microphone).
    Presets {
        presets: Vec<PresetInfo>,
        #[serde(default)]
        chosen: Option<String>,
    },
    /// The preset of the service's microphone, effect by effect.
    Preset(PresetDetails),
    /// The outputs the headset can play to (not the virtual cables, which carry sound to other
    /// programs).
    Outputs {
        outputs: Vec<Output>,
    },
    /// The wireless devices and their battery, as [`State::batteries`].
    Batteries {
        batteries: Vec<Battery>,
    },
    BatteryHistory(BatteryHistory),
    /// The devices plugged in, as [`State::devices`], with what each one says now.
    Devices {
        devices: Vec<DeviceDetails>,
    },
    /// A mouse's onboard profiles, one in detail.
    Mouse(MouseDetails),
    /// A keyboard's keys and their colours.
    Keyboard(KeyboardDetails),
    /// What a keyboard does besides its colours. Boxed: a screen's pictures are large.
    KeyboardSetup(Box<SetupDetails>),
    /// A profile in a keyboard's own memory.
    Onboard(Box<OnboardDetails>),
    /// A wireless headset's own settings.
    HeadsetSettings(HeadsetSettings),
    /// What a Logitech device lets Rigsapp set.
    Logitech(LogitechDetails),
    /// Fans, pumps, and the temperatures they follow.
    Cooling(Box<CoolingDetails>),
    /// The connected lamps of the room.
    Lamps(Box<LampsDetails>),
    /// What is on a deck of keys.
    Deck(Box<DeckDetails>),
    /// The soundboard.
    Sounds(Box<SoundsDetails>),
    /// What a button or a key can have the PC do, and the user's macros.
    Library(Library),
    Macro(Macro),
    /// Rigsapp's profiles, sorted by name, and the active one.
    Profiles {
        names: Vec<String>,
        #[serde(default)]
        active: Option<String>,
    },
    /// What [`RequestBody::ApplyProfile`] did, part by part.
    ProfileApplied {
        /// The profile's name, as its file has it.
        profile: String,
        parts: Vec<PartResult>,
    },
    /// Done. `warnings`: what the user should still know (a setting that could not be saved…).
    Done {
        #[serde(default)]
        warnings: Vec<String>,
    },
    /// Not done: why.
    Error {
        message: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Event {
    State(Box<State>),
    Meter(Meter),
    Levels(Levels),
    /// The service stops (Quit, end of the session): the pipe closes next. A client that sees
    /// the pipe close without it may offer to start the service again.
    Stopping,
    #[serde(other)]
    Unknown,
}

/// What the service does now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub microphone: MicrophoneState,
    /// "Start with Windows".
    pub autostart: bool,
    /// The batteries are written in the taskbar, instead of an icon each.
    #[serde(default)]
    pub taskbar_battery: bool,
    /// The active profile: the one applied last.
    #[serde(default)]
    pub profile: Option<String>,
    /// The profile applied meanwhile because a game of its own is in front.
    #[serde(default)]
    pub game_profile: Option<String>,
    /// The wireless devices the service follows, and their battery.
    #[serde(default)]
    pub batteries: Vec<Battery>,
    /// The devices of Rigsapp's device base that are plugged in, in the base's order.
    #[serde(default)]
    pub devices: Vec<Device>,
    /// All detected interfaces, including unsupported devices. No hardware paths or serial numbers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inventory: Vec<rigsapp_core::inventory::Entry>,
    /// Changes each time a mouse's profiles may have changed (written, undone, a profile
    /// enabled or chosen, a button of the mouse pressed): a client showing a mouse reads it
    /// again when this differs from the value it read it with.
    #[serde(default)]
    pub mouse_revision: u64,
    /// Changes each time what a keyboard shows may have changed without the client asking
    /// (colours stored, a profile applied, the keyboard replugged): a client showing a
    /// keyboard reads it again when this differs from the value it read it with.
    #[serde(default)]
    pub keyboard_revision: u64,
    /// Changes each time the wireless headset's own settings may have changed (set by a client,
    /// its mute button, the headset switched on or off): a client showing them reads them again.
    #[serde(default)]
    pub headset_revision: u64,
    /// The same for what a keyboard does besides its colours (`keyboard-setup`).
    #[serde(default)]
    pub setup_revision: u64,
    /// The Logitech devices whose settings can be read ([`RequestBody::Logitech`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logitech: Vec<LogitechDevice>,
    /// Changes each time one of them may be set otherwise: a client showing one reads it again.
    #[serde(default)]
    pub logitech_revision: u64,
    /// There is a cooler or a fan hub on USB, or the user turned the PC's own fans on.
    #[serde(default)]
    pub cooling: bool,
    /// The decks of keys plugged in.
    #[serde(default)]
    pub decks: Vec<DeckInfo>,
    /// Changes each time what [`RequestBody::Deck`] answers may have.
    #[serde(default)]
    pub deck_revision: u64,
    /// Changes each time what [`RequestBody::Sounds`] answers may have.
    #[serde(default)]
    pub sounds_revision: u64,
    /// The sounds playing now, by ID.
    #[serde(default)]
    pub sounds_playing: Vec<String>,
    #[serde(default)]
    pub lights: LightsState,
    #[serde(default)]
    pub lamps: LampsState,
    #[serde(default)]
    pub equalizer: EqualizerState,
    #[serde(default)]
    pub mix_rules: MixRules,
    #[serde(default)]
    pub habits: Habits,
}

/// The equalizer of the headphones ([`RequestBody::SetEqualizer`]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EqualizerState {
    pub on: bool,
    /// Heard now.
    #[serde(default)]
    pub playing: bool,
    /// Playing, `through` is kept muted: otherwise what is plugged into it plays along.
    #[serde(default)]
    pub alone: bool,
    /// Empty until the user first turns it on.
    #[serde(default)]
    pub bands: Vec<i8>,
    #[serde(default)]
    pub headphones: Option<SoundOutput>,
    #[serde(default)]
    pub through: Option<SoundOutput>,
    /// The output it waits for, unplugged.
    #[serde(default)]
    pub waiting: Option<String>,
    /// It turned itself off: the user chose another output in Windows.
    #[serde(default)]
    pub left: bool,
    #[serde(default)]
    pub problem: Option<String>,
}

/// An output of Windows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundOutput {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LampsState {
    /// The bridges and lamps the user linked.
    pub linked: usize,
    /// Changes each time what [`RequestBody::Lamps`] answers may have, but for what the lamps do
    /// by themselves.
    #[serde(default)]
    pub revision: u64,
}

/// The connected lamps, and what the user linked them by.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LampsDetails {
    pub linked: Vec<Linked>,
    pub lamps: Vec<Lamp>,
    #[serde(default)]
    pub scenes: Vec<Scene>,
    /// They show the light of all the devices, but for those left out.
    #[serde(default)]
    pub follow: bool,
    #[serde(default)]
    pub left_out: Vec<String>,
    #[serde(default)]
    pub searching: bool,
    /// What the last search found, not linked yet.
    #[serde(default)]
    pub found: Vec<Found>,
    #[serde(default)]
    pub linking: Option<Linking>,
    /// Why the last link was not made.
    #[serde(default)]
    pub problem: Option<String>,
}

/// The user's own sounds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoundsDetails {
    pub board: rigsapp_core::soundboard::Board,
    /// The sounds whose shortcut another program keeps for itself.
    #[serde(default)]
    pub taken: Vec<String>,
    /// So is the shortcut that stops them all.
    #[serde(default)]
    pub stop_taken: bool,
    /// Why the user's sounds cannot be changed: their file is damaged.
    #[serde(default)]
    pub problem: Option<String>,
    /// Why what was just asked was not done.
    #[serde(default)]
    pub refused: Option<rigsapp_core::soundboard::Refused>,
    /// The name of the file refused.
    #[serde(default)]
    pub what: String,
    /// How long each sound playing has played, by ID, in milliseconds.
    #[serde(default)]
    pub played_ms: Vec<(String, u64)>,
}

/// The light every device shows together, and the devices with lights.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LightsState {
    pub sync: Sync,
    pub devices: Vec<Follower>,
    /// What the user chose for each light inside the PC.
    #[serde(default)]
    pub own: OwnLights,
    /// Those there are: also in `devices`.
    #[serde(default)]
    pub parts: Vec<LitPart>,
}

/// Rigsapp's helper, which drives the fans that need an administrator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FanHelper {
    /// The user did not turn it on.
    #[default]
    Absent,
    /// The graphics card's fans only.
    GraphicsOnly,
    /// It does not know this motherboard's chip.
    UnknownBoard,
    Ready,
    /// Of another version: to install again.
    Outdated,
}

/// A deck of keys, and what this model has.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeckInfo {
    /// What it is called in the requests.
    pub deck: String,
    pub name: String,
    pub model: String,
    pub shape: Shape,
    /// The size of the picture of a key.
    pub key: Option<(u16, u16)>,
    /// Keys that are only looked at: small screens that cannot be pressed.
    #[serde(default)]
    pub silent: Vec<u8>,
    /// The first dials have a screen of this size.
    pub dial_screens: u8,
    pub dial_screen: Option<(u16, u16)>,
    /// A separate screen.
    pub info: Option<(u16, u16)>,
    pub button_lights: bool,
    pub dial_lights: bool,
    pub glow: bool,
    pub touch: bool,
    /// Only some of what has this model number has the plain buttons and the dials.
    pub may_lack_dials: bool,
}

/// What is on a deck ([`RequestBody::Deck`]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeckDetails {
    pub deck: String,
    /// The user set it: Rigsapp drives it, or tries to. The rest is then theirs.
    pub driven: bool,
    pub works: bool,
    pub problem: Option<String>,
    /// The maker's program that runs, and has the deck.
    pub vendor_app: Option<String>,
    pub brightness: u8,
    pub rest_after: Option<u16>,
    pub rest: Rest,
    pub glow: Option<Colour>,
    pub info: Info,
    pub profiles: Vec<DeckProfile>,
    /// The profile and the page asked for.
    pub profile: usize,
    pub page: decks::Page,
    /// What the deck shows now.
    pub shown: Option<DeckPlace>,
    /// Dark, until something is pressed.
    #[serde(default)]
    pub asleep: bool,
    pub can_undo: bool,
}

impl DeckDetails {
    /// What `layout` says, and the page asked for (`view`): else the one the deck shows, else the
    /// first. How the deck itself is, is left to say.
    pub fn of(layout: &decks::Layout, view: (Option<usize>, Option<u16>), shown: Option<DeckPlace>) -> Self {
        let there = |&index: &usize| index < layout.profiles.len();
        let profile = view.0.or(shown.map(|shown| shown.profile)).filter(there).unwrap_or(0);
        let known = layout.profiles.get(profile);
        let shown_here = shown.filter(|shown| shown.profile == profile).map(|shown| shown.page);
        let page = known.and_then(|known| {
            let asked = view.1.or(shown_here).and_then(|id| known.page(id));
            asked.or(known.pages.first())
        });
        let pages = |known: &decks::Profile| {
            let pages = known.pages.iter().map(|page| DeckPage {
                id: page.id,
                name: page.name.clone(),
                parent: page.parent,
                faces: page
                    .keys
                    .iter()
                    .map(|(&key, set)| {
                        let text = String::new();
                        let face = decks::Face {
                            text,
                            ..set.face.clone()
                        };
                        (key, face)
                    })
                    .collect(),
            });
            pages.collect()
        };
        Self {
            brightness: layout.brightness,
            rest_after: layout.rest_after,
            rest: layout.rest,
            glow: layout.glow,
            info: layout.info.clone(),
            profiles: layout
                .profiles
                .iter()
                .map(|known| DeckProfile {
                    name: known.name.clone(),
                    programs: known.programs.clone(),
                    pages: pages(known),
                })
                .collect(),
            profile,
            page: page.cloned().unwrap_or_default(),
            shown,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeckProfile {
    /// Empty: the everyday one.
    pub name: String,
    pub programs: Vec<String>,
    pub pages: Vec<DeckPage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeckPage {
    pub id: u16,
    pub name: String,
    pub parent: Option<u16>,
    /// The keys set there, without what is written on them: for its picture in small.
    #[serde(default)]
    pub faces: Vec<(u8, decks::Face)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeckPlace {
    pub profile: usize,
    pub page: u16,
}

/// What cools the PC ([`RequestBody::Cooling`]).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CoolingDetails {
    pub processor_c: Option<f32>,
    /// What the processor draws, in watts.
    #[serde(default)]
    pub processor_w: Option<f32>,
    /// The motherboard's own temperature, and the hottest memory module's.
    #[serde(default)]
    pub board_c: Option<f32>,
    #[serde(default)]
    pub memory_c: Option<f32>,
    pub graphics_c: Option<f32>,
    pub helper: FanHelper,
    pub units: Vec<Unit>,
    /// Those of the user, by unit then channel: the others do what they did before Rigsapp.
    pub choices: Choices,
    /// There is something for [`RequestBody::UndoCoolingChanges`] to undo.
    pub can_undo: bool,
}

/// A device of Rigsapp's device base, plugged in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    /// Its id in the base ("g502"): what the CLI's `--device` takes.
    pub id: String,
    pub name: String,
    /// "mouse", "keyboard"…
    pub kind: String,
}

/// A device plugged in, and what it says now. Each value is absent when the device has no
/// such thing, or when it could not be read (`error` then says why).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceDetails {
    #[serde(flatten)]
    pub device: Device,
    /// A mouse's active onboard profile (1-based); none when it is driven by a program (host
    /// mode: G HUB…).
    #[serde(default)]
    pub onboard_profile: Option<u8>,
    /// A mouse's current DPI.
    #[serde(default)]
    pub dpi: Option<u32>,
    /// "3.08".
    #[serde(default)]
    pub firmware: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// A change to a mouse ([`RequestBody::EditMouse`]). DPI slots count from 0; buttons and
/// lighting zones are named by their id in the device base.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum MouseEdit {
    /// The DPI of one slot (in use, or the first unused one, which it puts in use). With
    /// `ram`: the live DPI only, `slot` ignored.
    Dpi {
        slot: u8,
        dpi: u16,
    },
    /// All the DPI slots: 1 to 5 values, the others become unused.
    DpiSlots {
        values: Vec<u16>,
    },
    /// One slot less: the following ones move down, and the default and shift slots keep
    /// their DPI value (theirs removed: the value that follows). On the active profile, the
    /// slot in use keeps its DPI too.
    RemoveDpiSlot {
        slot: u8,
    },
    /// The slot the profile starts with.
    DefaultDpiSlot {
        slot: u8,
    },
    /// The slot used while the DPI shift ("sniper") button is held.
    ShiftDpiSlot {
        slot: u8,
    },
    /// The slot in use now, as the DPI buttons choose it (active profile; nothing is written,
    /// with or without `ram`). Answered once done.
    SelectDpiSlot {
        slot: u8,
    },
    /// Interval between two reports (1 ms = 1000 Hz).
    ReportRate {
        interval_ms: u8,
    },
    Lighting {
        zone: String,
        effect: LightingEffect,
    },
    /// What a button does; `g_shift`: while the G-shift button is held.
    Button {
        button: String,
        #[serde(default)]
        g_shift: bool,
        action: ButtonAction,
    },
    /// What the button does in the mouse's factory profile.
    ButtonFactory {
        button: String,
        #[serde(default)]
        g_shift: bool,
    },
    /// Lets the profile button reach the profile, or not. Written at once, answered once
    /// done; the active profile and the last enabled one cannot be disabled.
    ProfileEnabled {
        enabled: bool,
    },
    /// Makes the (enabled) profile the active one, as the profile button does; answered once
    /// done.
    ActivateProfile,
    /// Small sideways moves are straightened ([`MouseDetails::angle_snapping`]).
    AngleSnapping {
        on: bool,
    },
    /// What a wireless mouse left alone does ([`MouseDetails::sleep`]).
    Sleep(MouseSleep),
    /// The profile's name, in the mouse: 24 characters at most, empty for none.
    ProfileName {
        name: String,
    },
    /// The changes below: only for a mouse that has them ([`MouseDetails::tuning`]).
    ReportRateHz {
        hertz: u16,
    },
    /// How long a click is ignored after another.
    Debounce {
        ms: u8,
    },
    /// How high the mouse still reads its move, in tenths of a millimetre.
    LiftOff {
        tenths: u8,
    },
    RippleControl {
        on: bool,
    },
    MotionSync {
        on: bool,
    },
    SleepDelay(SleepDelay),
    /// The colour ("RRGGBB") the mouse shows for a DPI slot.
    DpiColour {
        slot: u8,
        color: String,
    },
    /// One of [`MouseDetails::settings`]. A value between two the mouse takes becomes the
    /// nearest one.
    Setting {
        setting: String,
        value: i32,
    },
    #[serde(other)]
    Unknown,
}

/// What a button does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ButtonAction {
    /// Mouse buttons, one bit each: 1 left, 2 right, 4 middle, 8 back, 16 forward, then
    /// buttons 6 to 16.
    Mouse {
        buttons: u16,
    },
    /// A key: its HID usage (a position on a US QWERTY keyboard), and modifiers held with it
    /// (HID bits: 1 Ctrl, 2 Shift, 4 Alt, 8 Windows; the right-hand ones 16 to 128).
    Key {
        usage: u8,
        modifiers: u8,
    },
    /// A media key: its HID consumer usage.
    Media {
        usage: u16,
    },
    /// A function of the mouse, by the CLI's name ("dpi-up", "dpi-down", "dpi-cycle",
    /// "dpi-shift", "profile-next", "g-shift"…: `rigsapp-cli button actions`).
    Special {
        name: String,
    },
    /// A macro in the mouse's own memory: it plays without Rigsapp. To give one to a button,
    /// its name in the user's library (written at once, answered once done). Read: that name
    /// when the button plays one of them as it is now, none otherwise.
    Macro {
        #[serde(default)]
        name: Option<String>,
    },
    /// Something the PC does while Rigsapp runs: an action of the user's library, by name. The
    /// button sends the key that stands for it.
    Pc {
        name: String,
    },
    Disabled,
    /// Not understood by this side: kept as it is in the mouse.
    #[serde(other)]
    Unknown,
}

/// What a wireless mouse left alone does, in seconds without moving it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MouseSleep {
    pub save_power_s: u16,
    pub switch_off_s: u16,
}

/// When a mouse left alone rests, on one of its connections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleepDelay {
    /// "radio" (its receiver), "bluetooth"; "radio-deep", "bluetooth-deep": the deeper sleep
    /// that follows.
    pub delay: String,
    /// 0: never.
    pub seconds: u16,
}

/// Settings of some mice only ([`MouseDetails::tuning`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MouseTuning {
    pub report_rate_hz: u16,
    pub report_rates_hz: Vec<u16>,
    pub debounce_ms: u8,
    pub min_debounce_ms: u8,
    pub max_debounce_ms: u8,
    /// In tenths of a millimetre; 0: the mouse gives a height Rigsapp does not know.
    pub lift_off_tenths: u8,
    pub lift_offs_tenths: Vec<u8>,
    pub ripple_control: bool,
    /// None: this version of the mouse does not have it.
    #[serde(default)]
    pub motion_sync: Option<bool>,
    pub delays: Vec<SleepDelay>,
    pub max_delay_s: u16,
    /// "RRGGBB", one for each DPI slot in use.
    pub dpi_colours: Vec<String>,
    /// The functions a button can have ([`ButtonAction::Special`]).
    pub functions: Vec<String>,
}

/// A change to the user's actions and macros ([`RequestBody::EditLibrary`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum LibraryEdit {
    /// Adds an action, or changes what the one of this name does.
    SetAction {
        name: String,
        action: Action,
    },
    RenameAction {
        name: String,
        new: String,
    },
    /// The buttons and keys set to it then do nothing.
    RemoveAction {
        name: String,
    },
    /// Adds a macro, or replaces the one of this name. A copy in a mouse's memory stays as it
    /// was until it is given to the button again.
    SetMacro {
        #[serde(rename = "macro")]
        one: Macro,
    },
    RenameMacro {
        name: String,
        new: String,
    },
    RemoveMacro {
        name: String,
    },
    /// A change this version does not know.
    #[serde(other)]
    Unknown,
}

/// The user's actions and macros.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Library {
    /// Each with the key that stands for it: what a keyboard's key is set to send.
    pub actions: Vec<Assigned>,
    pub macros: Vec<MacroInfo>,
    /// The actions whose key another program took: they do nothing meanwhile.
    #[serde(default)]
    pub taken: Vec<String>,
    /// Why the user's file is not followed, if so.
    #[serde(default)]
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroInfo {
    pub name: String,
    pub play: Play,
    pub steps: usize,
    /// Its pauses together.
    pub duration_ms: u32,
}

/// A lighting effect. Colours are "RRGGBB"; brightness in % (1 to 100).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum LightingEffect {
    Off,
    Fixed {
        color: String,
    },
    Breathing {
        color: String,
        period_ms: u16,
        brightness: u8,
    },
    /// Through every colour.
    Cycle {
        period_ms: u16,
        brightness: u8,
    },
    /// Not understood by this side: kept as it is in the mouse.
    #[serde(other)]
    Unknown,
}

/// A mouse's onboard profiles, one in detail ([`RequestBody::Mouse`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MouseDetails {
    /// Its id in the device base ("g502").
    pub device: String,
    pub name: String,
    /// The mouse runs on its onboard profiles; `false`: a program drives it (host mode: G HUB
    /// runs), and the profiles are not used.
    pub onboard: bool,
    pub profiles: Vec<OnboardProfile>,
    /// The profile detailed below (1-based).
    pub profile: u8,
    /// The DPI the sensor accepts.
    pub dpi_ranges: Vec<DpiRange>,
    /// The profile's DPI slots; `null`: unused.
    pub dpi_slots: Vec<Option<u16>>,
    pub default_dpi_slot: u8,
    /// None: the mouse has no DPI shift button.
    #[serde(default)]
    pub shift_dpi_slot: Option<u8>,
    /// The slot in use now and the live DPI, when this profile is the active one.
    #[serde(default)]
    pub dpi_slot_in_use: Option<u8>,
    #[serde(default)]
    pub dpi_in_use: Option<u16>,
    pub report_interval_ms: u8,
    /// The intervals the mouse accepts (empty: no adjustable report rate).
    pub report_intervals_ms: Vec<u8>,
    /// The mouse has a G-shift layer (a second action for each button).
    pub g_shift: bool,
    /// The mouse's memory can hold the user's macros.
    #[serde(default)]
    pub macros: bool,
    /// None: this mouse does not have it.
    #[serde(default)]
    pub angle_snapping: Option<bool>,
    /// None: a wired mouse, or one that does not say it.
    #[serde(default)]
    pub sleep: Option<MouseSleep>,
    /// A mouse set in its own way: it keeps every change at once (nothing in RAM only), and
    /// only the profile in use is shown and changed (`activate-profile` puts another in use).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tuning: Option<MouseTuning>,
    /// What only some mice keep in their profiles: a report rate for each connection, how deep
    /// a click is, a vertical DPI…
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<DeviceSetting>,
    /// Nobody has tried this model with Rigsapp yet.
    #[serde(default)]
    pub untested: bool,
    pub zones: Vec<MouseZone>,
    pub buttons: Vec<MouseButton>,
    /// Changes wait to be written to the mouse's memory (a second after the last one).
    pub pending: bool,
    /// The profiles differ from what `mark-mouse` remembered.
    pub can_undo: bool,
    /// Why the last changes were not written to the mouse's memory; until the next change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_written: Option<String>,
}

/// A change to a wireless headset's own settings ([`RequestBody::EditHeadsetSettings`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum HeadsetEdit {
    /// The user's own voice in the headset.
    Sidetone {
        on: bool,
    },
    /// Off by itself after this many minutes without sound; 0: never.
    AutoOff {
        minutes: u8,
    },
    /// The voice that says "power on", "battery low"…
    VoicePrompts {
        on: bool,
    },
    MicrophoneMuted {
        muted: bool,
    },
    /// A change this version does not know.
    #[serde(other)]
    Unknown,
}

/// A wireless headset's own settings ([`RequestBody::HeadsetSettings`]). A setting is absent
/// when the headset is off, or does not say it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadsetSettings {
    pub name: String,
    /// Switched on and in range: otherwise nothing can be read or changed.
    pub on: bool,
    #[serde(default)]
    pub sidetone: Option<bool>,
    /// As the headset gives it: its range is not known, and Rigsapp does not change it.
    #[serde(default)]
    pub sidetone_volume: Option<u8>,
    /// In minutes; 0: never.
    #[serde(default)]
    pub auto_off: Option<u8>,
    #[serde(default)]
    pub voice_prompts: Option<bool>,
    #[serde(default)]
    pub microphone_muted: Option<bool>,
    /// The removable microphone is plugged into the headset.
    #[serde(default)]
    pub microphone_plugged: Option<bool>,
}

/// A change to a keyboard ([`RequestBody::EditKeyboard`]). Keys are named by their id in the
/// device base.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum KeyboardEdit {
    /// These keys in one colour ("RRGGBB").
    Colour { keys: Vec<String>, color: String },
    /// 0 (off) to [`KeyboardDetails::max_brightness`].
    Brightness { level: u8 },
    /// These keys do an effect, or (`null`) keep their still colour. Only for a keyboard that
    /// can ([`KeyboardDetails::effects`]), as the two below.
    Effect { keys: Vec<String>, effect: Option<Effect> },
    /// What the keyboard does when a key is pressed. The service reads the key presses only
    /// while there is one.
    Reaction { reaction: Option<Reaction> },
    /// The lighting shown when nobody uses the PC.
    Idle { idle: Option<Idle> },
    /// How the matches of a game are shown ([`KeyboardDetails::matches`]), whatever the profile. Kept at
    /// once, `ram` or not. Turned on, the game is asked to tell them (a file of its own folder).
    Match { game: Game, look: Look },
    /// Forgets what was tried with `ram`: the keyboard shows its colours and brightness again.
    EndTrial,
    /// The keyboard shows its own lighting again: only for one that stores no colours
    /// ([`KeyboardDetails::stores`]), and no active profile sets.
    OwnLighting,
    /// A change this version does not know.
    #[serde(other)]
    Unknown,
}

/// A change to what a keyboard does ([`RequestBody::EditKeyboardSetup`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum SetupEdit {
    /// A whole part, or `null`: no longer set here.
    Set {
        #[serde(flatten)]
        part: Part,
    },
    /// Adds a game with nothing set yet, or renames it.
    AddGame {
        name: String,
        program: String,
    },
    RemoveGame {
        program: String,
    },
    /// Has the game say what happens in it, for the screen's `game` page: writes a file in its
    /// folder, which it reads when it starts.
    ConnectGame {
        program: String,
    },
    /// Writes the setup shown, over what applies under it, in one of the profiles of the
    /// keyboard's own memory (1 to 5), after a backup. Done a moment later: see
    /// [`StoredSetups`].
    Store {
        profile: u8,
        /// Its new name (23 letters without accents at most); none: the game's, or Rigsapp's.
        #[serde(default)]
        name: Option<String>,
    },
    /// The setup shown becomes what one of these profiles holds: depths, Rapid Tap, shortcuts
    /// and picture. Nothing is written in the keyboard. Done a moment later.
    ImportStored {
        profile: u8,
    },
    /// Puts one of these profiles back as it was before Rigsapp first wrote in the keyboard.
    RestoreStored {
        profile: u8,
    },
    /// A change this version does not know.
    #[serde(other)]
    Unknown,
}

/// The profiles in a keyboard's own memory: what it does without Rigsapp.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSetups {
    /// Their names, once read; the first is profile 1.
    #[serde(default)]
    pub names: Vec<String>,
    /// There is a backup from before Rigsapp first wrote: `restore-stored` can be asked.
    #[serde(default)]
    pub restorable: bool,
    /// The profile being written now.
    #[serde(default)]
    pub writing: Option<u8>,
    /// How the last write since the service started ended.
    #[serde(default)]
    pub last: Option<StoreResult>,
    /// The keys that have the PC do something, in the setup shown and what applies under it:
    /// those a profile plays without Rigsapp, and those that still need it.
    #[serde(default)]
    pub pc_keys: Vec<PcKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreResult {
    pub profile: u8,
    /// `restore-stored`, not `store`.
    pub restored: bool,
    /// Why it was not done.
    #[serde(default)]
    pub error: Option<String>,
}

/// A game with a setup of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupGame {
    pub name: String,
    pub program: String,
}

/// What a keyboard does besides its colours ([`RequestBody::KeyboardSetup`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupDetails {
    /// Its id in the device base ("apex").
    pub device: String,
    pub name: String,
    /// The game this is about; `None`: every day.
    #[serde(default)]
    pub program: Option<String>,
    /// What is set here.
    pub setup: Setup,
    /// What applies to the parts `setup` leaves out: the everyday ones for a game, what the
    /// keyboard does by itself every day (its depths and its Fn key, once read).
    pub under: Setup,
    /// The keys whose depth is set, and those that can do something else than their own, by
    /// their ids in the device base.
    pub depth_keys: Vec<String>,
    pub keys: Vec<String>,
    /// Every game with a setup, by name.
    pub games: Vec<SetupGame>,
    /// The game whose setup is in use now.
    #[serde(default)]
    pub in_use: Option<String>,
    /// `program` can say what happens in it (the screen's `game` page): whether it was asked
    /// to (`connect-game`). `None`: it cannot, or is not installed.
    #[serde(default)]
    pub live: Option<bool>,
    /// The programs that were in front lately, the last one first: to choose a game.
    #[serde(default)]
    pub recent: Vec<String>,
    /// Why the keyboard or the user's file does not follow, if so.
    #[serde(default)]
    pub problem: Option<String>,
    #[serde(default)]
    pub stored: StoredSetups,
    /// Grows with each change of these setups, by any client.
    #[serde(default)]
    pub version: u64,
}

/// A profile in a keyboard's own memory ([`RequestBody::Onboard`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnboardDetails {
    /// Its id in the device base ("ministreak").
    pub device: String,
    /// The profile read, from 1.
    pub profile: u8,
    /// How many there are.
    pub profiles: u8,
    /// The one in use.
    pub active: u8,
    pub content: OnboardContent,
    /// The keys that can do something else: their ids in the device base, and the HID usage
    /// each one types (a position on a US keyboard).
    pub can_change: BTreeMap<String, u8>,
    /// There is a backup from before Rigsapp first wrote: `restore-onboard` can be asked.
    pub restorable: bool,
    /// The maker's program that runs: nothing can be written meanwhile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_app: Option<String>,
}

/// What `keyboard-setup` sets on a keyboard, besides its colours.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyboardAbilities {
    /// How deep the keys act, and Rapid Trigger.
    pub depth: bool,
    /// A second action, deeper.
    pub second: bool,
    /// Rapid Tap.
    pub tap: bool,
    /// What the keys do, alone and with Fn.
    pub actions: bool,
    /// Its small screen.
    pub screen: bool,
    /// The profiles of its own memory (`store`, `import-stored`, `restore-stored`).
    pub memory: bool,
    /// It takes its own lighting back when asked; if not, only a replug does.
    pub own_lighting: bool,
}

/// A keyboard's keys and their colours ([`RequestBody::Keyboard`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyboardDetails {
    /// Its id in the device base ("k70").
    pub device: String,
    pub name: String,
    /// "3.08".
    pub firmware: String,
    /// Size of the drawing the keys are placed on, in key units (1 = an ordinary key); none
    /// when the device base places no key.
    #[serde(default)]
    pub width: Option<f32>,
    #[serde(default)]
    pub height: Option<f32>,
    pub keys: Vec<KeyboardKey>,
    /// Changes are stored in the keyboard's memory. If not, Rigsapp only shows them, remembers
    /// them itself, and shows them again when the keyboard is plugged in.
    pub stores: bool,
    /// The keyboard shows its own lighting, which Rigsapp cannot read: the keys' colours are
    /// all black here. Only when it stores none.
    pub own_lighting: bool,
    /// What its keys do (depths, actions) and its screen are set too: `keyboard-setup`.
    #[serde(default)]
    pub tuned: bool,
    /// Which of these, when `tuned`.
    #[serde(default)]
    pub can: KeyboardAbilities,
    /// Written from documentation: nobody tried this model with Rigsapp yet.
    #[serde(default)]
    pub untested: bool,
    /// How many profiles it plays by itself that can be read and written ([`RequestBody::Onboard`]).
    #[serde(default)]
    pub onboard: u8,
    /// It can show effects: the service sends it the pictures one after the other.
    #[serde(default)]
    pub effects: bool,
    /// It plays its effects by itself, on every key at once: only those of
    /// [`rigsapp_core::light_show::alone`] are as shown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plays_alone: bool,
    /// What is over the keys' still colours.
    #[serde(default)]
    pub show: Show,
    /// What the matches of each game look like on its keys; none: it cannot show any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matches: Option<Looks>,
    /// The games not found on this PC, which cannot be turned on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_games: Vec<Game>,
    /// 0 (off) to `max_brightness`; none: Rigsapp never set it (the keyboard's own brightness
    /// key did, or nothing). The keyboard's brightness key changes it without Rigsapp knowing.
    #[serde(default)]
    pub brightness: Option<u8>,
    pub max_brightness: u8,
    /// The active profile, when it sets this keyboard's colours: changes go to it as well.
    #[serde(default)]
    pub profile: Option<String>,
    /// The colours and brightness shown were tried with `ram`: neither stored nor remembered.
    pub trial: bool,
    /// Changes wait to be stored in the keyboard's memory (a second after the last one).
    pub pending: bool,
    /// The colours or the brightness differ from what `mark-keyboard` remembered.
    pub can_undo: bool,
    /// Why the last changes were not stored in the keyboard's memory; until the next change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_written: Option<String>,
    /// The vendor's program that runs ("iCUE"): nothing can be stored meanwhile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_app: Option<String>,
}

/// A key of a keyboard and its colour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyboardKey {
    /// Its id in the device base ("esc").
    pub key: String,
    pub name: String,
    /// Its French name, if the device base has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fr: Option<String>,
    /// What is printed on the key ("Esc", "A", "←").
    pub label: String,
    /// The group the key belongs to in the device base ("letters", "numpad"…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Where the key is on the drawing; none: listed beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<KeyPlace>,
    /// "RRGGBB".
    pub color: String,
}

/// A key's rectangle on the drawing, in key units from its top left corner.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct KeyPlace {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// One of a mouse's onboard profiles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnboardProfile {
    /// 1-based.
    pub number: u8,
    pub enabled: bool,
    pub active: bool,
    /// The name stored in the profile, if any.
    #[serde(default)]
    pub name: Option<String>,
    /// `false`: its check fails (an empty or damaged profile): it cannot be enabled.
    pub valid: bool,
}

/// DPI from `min` to `max` in steps of `step` (a single value: `min` = `max`, `step` 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DpiRange {
    pub min: u16,
    pub max: u16,
    pub step: u16,
}

/// Where something is on a drawing of the device: `view` "top" (seen from above, front up) or
/// "left" (the left side, front to the left); `x`, `y` from 0 to 1 across the drawing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawingPosition {
    pub view: String,
    pub x: f32,
    pub y: f32,
}

/// A lighting zone of a mouse, as the profile sets it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MouseZone {
    /// Its id in the device base ("logo").
    pub zone: String,
    pub name: String,
    /// Its French name, if the device base has one.
    #[serde(default)]
    pub fr: Option<String>,
    #[serde(default)]
    pub position: Option<DrawingPosition>,
    pub effect: LightingEffect,
    /// The kinds of effect the zone accepts ("off", "fixed", "breathing", "cycle").
    pub effects: Vec<String>,
}

/// A button of a mouse, as the profile sets it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MouseButton {
    /// Its id in the device base ("g7").
    pub button: String,
    pub name: String,
    #[serde(default)]
    pub fr: Option<String>,
    #[serde(default)]
    pub position: Option<DrawingPosition>,
    pub action: ButtonAction,
    /// While the G-shift button is held, if the mouse has that layer.
    #[serde(default)]
    pub g_shift_action: Option<ButtonAction>,
    /// What the factory profile has, if it could be read.
    #[serde(default)]
    pub factory: Option<ButtonAction>,
    #[serde(default)]
    pub factory_g_shift: Option<ButtonAction>,
}

/// The last days of a device's battery ([`RequestBody::BatteryHistory`]). Moments are minutes
/// since 1970, UTC; an estimate is absent as long as too little was seen to be honest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatteryHistory {
    pub name: String,
    /// The moment of this answer.
    pub now: i64,
    /// Oldest first, one each time the level or the charge changed.
    #[serde(default)]
    pub points: Vec<BatteryPoint>,
    /// Minutes of use left.
    #[serde(default)]
    pub use_left: Option<u32>,
    /// Minutes left as the user uses it, nights and days without it included.
    #[serde(default)]
    pub time_left: Option<u32>,
    /// Minutes of use a full charge gives.
    #[serde(default)]
    pub full_use: Option<u32>,
    /// It gave this many before, clearly more: the battery wears out.
    #[serde(default)]
    pub full_use_before: Option<u32>,
    /// Enough was seen to say whether it wears out.
    #[serde(default)]
    pub wear_known: bool,
}

/// A level a battery had, from `at` to the next point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatteryPoint {
    pub at: i64,
    pub percent: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub charging: bool,
    /// Nothing was seen between the point before and this one (the PC was off).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gap: bool,
}

/// A wireless device and its battery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Battery {
    pub name: String,
    /// "mouse", "headset"… when the device says.
    #[serde(default)]
    pub kind: Option<String>,
    /// How it is reached: "USB Receiver, slot 1", "plugged in (…)".
    pub via: String,
    /// Another unit of the same model comes before it: two devices, not one told twice.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub twin: bool,
    /// Linked and answering. Otherwise asleep, switched off or out of range: what follows is
    /// what it said last.
    pub connected: bool,
    /// The level in percent, when known.
    #[serde(default)]
    pub percent: Option<u8>,
    /// `percent` is estimated from the cell's voltage (a few percent off).
    #[serde(default)]
    pub estimated: bool,
    /// Only a coarse level: "critical", "low", "good" or "full".
    #[serde(default)]
    pub coarse: Option<String>,
    #[serde(default)]
    pub charging: Charge,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Charge {
    Discharging,
    Charging,
    ChargingSlowly,
    /// Plugged in, and full.
    Full,
    /// The device reports a charging problem.
    Error,
    /// Not known (never read), or a state this version does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

/// One part of a profile (a device, the microphone) and what became of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartResult {
    /// The device's name, or "Microphone".
    pub part: String,
    #[serde(flatten)]
    pub outcome: PartOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
pub enum PartOutcome {
    /// What was done, line by line.
    Applied {
        lines: Vec<String>,
    },
    /// Left as it is (not plugged in): why.
    Skipped {
        reason: String,
    },
    Failed {
        error: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MicrophoneState {
    /// Chosen to be on (it may still wait for its device: see `status`).
    pub on: bool,
    pub bypass: bool,
    /// The name of the chosen microphone; none before a first choice.
    #[serde(default)]
    pub chosen: Option<String>,
    /// The preset the voice goes through.
    #[serde(default)]
    pub preset: Option<String>,
    /// Changes each time the microphone's preset changes (edited, chosen, saved by hand…): a
    /// client showing an older one reads it again ([`RequestBody::Preset`]).
    #[serde(default)]
    pub preset_revision: u64,
    pub status: Status,
    /// The microphone's preset changed since [`RequestBody::MarkPreset`]: undoing it changes
    /// something.
    #[serde(default)]
    pub can_undo: bool,
    /// Muted in Windows: no program hears it.
    #[serde(default)]
    pub muted: bool,
    /// The voice put on; none: the user's own.
    #[serde(default)]
    pub disguise: Option<Disguise>,
    /// The headset, while Rigsapp handles a microphone (boxed: the state goes in every event,
    /// kept small without it).
    #[serde(default)]
    pub headset: Option<Box<Headset>>,
}

/// A voice of the voice changer, and how the user moved it ([`RequestBody::SetDisguise`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disguise {
    /// "squirrel", "robot"…: `rigsapp_audio::dsp::DISGUISES`.
    pub voice: String,
    /// In semitones, -12 to 12.
    #[serde(default)]
    pub pitch: i8,
    #[serde(default)]
    pub timbre: i8,
    /// In %, 20 to 150; 100: the voice as made.
    pub strength: u8,
}

/// The user's own voice in their headphones ([`RequestBody::SetOwnVoice`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnVoice {
    pub on: bool,
    pub volume: u8,
    /// It plays now (not while the microphone is off, or already heard live).
    pub playing: bool,
    /// What keeps it from playing.
    #[serde(default)]
    pub problem: Option<String>,
}

impl Default for OwnVoice {
    fn default() -> Self {
        Self {
            on: false,
            volume: 50,
            playing: false,
            problem: None,
        }
    }
}

/// What the headset plays ([`RequestBody::Listen`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Headset {
    pub listening: Listening,
    /// The headset plays its source untouched ([`RequestBody::SetHeadsetBypass`]).
    pub bypass: bool,
    /// The output it plays to, once it has played (or once chosen).
    #[serde(default)]
    pub output: Option<String>,
    /// The take's length in milliseconds, while there is one.
    #[serde(default)]
    pub take_ms: Option<u32>,
    /// A take is being recorded.
    pub recording: bool,
    /// The headset plays now.
    pub playing: bool,
    /// What keeps it from playing, or why the last take failed.
    #[serde(default)]
    pub problem: Option<String>,
    /// The user's own voice, apart from what `listening` plays.
    #[serde(default)]
    pub own_voice: OwnVoice,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Listening {
    /// Silent.
    #[default]
    Off,
    /// The microphone, live (with the delay of the processing and the headset).
    Live,
    /// The take, again and again.
    Take,
    #[serde(other)]
    Unknown,
}

/// An output the headset can play to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    /// Windows endpoint ID.
    pub id: String,
    pub name: String,
    /// The headset's output (the Windows default one, before a choice).
    pub chosen: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Status {
    /// Rigsapp handles no microphone ([`RequestBody::SetMicrophoneUsed`]).
    Unused,
    Off,
    /// The streams are opening.
    Starting,
    Running {
        input: String,
        output: String,
    },
    /// Something keeps the voice from running (a device unplugged…): what.
    Problem {
        problem: String,
    },
    #[serde(other)]
    Unknown,
}

/// A microphone the service can use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Microphone {
    /// Windows endpoint ID.
    pub id: String,
    pub name: String,
    /// The service's microphone.
    pub chosen: bool,
    /// The chosen microphone is listed even while unplugged.
    pub plugged: bool,
}

/// A preset the voice can go through.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// One of Rigsapp's own (never overwritten); otherwise the user's (which may replace one
    /// of Rigsapp's under the same name).
    pub builtin: bool,
}

/// A change to the microphone's preset ([`RequestBody::EditPreset`]). Effects and bands are
/// numbered by their position, from 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum PresetEdit {
    /// Switches an effect on or off.
    EffectOn {
        effect: usize,
        on: bool,
    },
    /// One setting of an effect ([`Setting::key`]), rounded to its step.
    Setting {
        effect: usize,
        key: String,
        value: f32,
    },
    /// Every setting of an effect back to its default (on or off, it stays so).
    ResetEffect {
        effect: usize,
    },
    /// An equalizer's band on or off.
    BandOn {
        effect: usize,
        band: usize,
        on: bool,
    },
    /// An equalizer's band shape: "peak", "low-shelf", "high-shelf", "low-pass", "high-pass",
    /// "notch", "band-pass".
    BandKind {
        effect: usize,
        band: usize,
        kind: String,
    },
    BandSetting {
        effect: usize,
        band: usize,
        key: String,
        value: f32,
    },
    /// A band that changes nothing yet (a bell of 0 dB at 1 kHz), at the end.
    AddBand {
        effect: usize,
    },
    RemoveBand {
        effect: usize,
        band: usize,
    },
    /// Every setting back to Rigsapp's preset of the same name (refused for a preset of the
    /// user's own).
    RestoreOriginal,
    #[serde(other)]
    Unknown,
}

/// A preset, effect by effect, with what an interface needs to show each setting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresetDetails {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// One of Rigsapp's own, as Rigsapp has it.
    pub builtin: bool,
    /// The user's own version of one of Rigsapp's: deleting it brings Rigsapp's back.
    pub replaces_builtin: bool,
    /// In processing order.
    pub effects: Vec<EffectDetails>,
    /// As [`MicrophoneState::preset_revision`] when it was read.
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EffectDetails {
    /// Its type, as in the preset file: "high-pass", "isolate", "denoise", "leveler", "auto-tone", "gate",
    /// "eq", "compressor", "de-esser", "limiter", "gain", "low-pass".
    pub kind: String,
    pub on: bool,
    pub settings: Vec<Setting>,
    /// An equalizer's bands.
    #[serde(default)]
    pub bands: Vec<Band>,
}

/// One setting, and how to show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Setting {
    /// Its key in the preset file ("threshold_db").
    pub key: String,
    pub value: f32,
    pub default: f32,
    pub min: f32,
    pub max: f32,
    /// Values are rounded to it (and shown with as many decimals).
    pub step: f32,
    /// "db", "dbfs", "hz", "ms", "seconds", "ratio", "probability", "db-per-octave", "q".
    pub unit: String,
    /// A slider for it moves evenly in ratios (frequencies, times).
    pub log: bool,
    /// One of the effect's main settings, always shown (the others wait behind "more
    /// settings").
    #[serde(default)]
    pub main: bool,
}

/// A band of an equalizer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Band {
    /// As [`PresetEdit::BandKind`].
    pub kind: String,
    pub on: bool,
    /// Those that mean something for its shape (a pass filter has no gain).
    pub settings: Vec<Setting>,
}

/// The peaks of the last 40 ms, while a client watches them ([`RequestBody::WatchLevels`]).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Levels {
    /// The microphone, before processing, in dBFS ([`SILENCE_DBFS`] for silence).
    pub input_dbfs: f32,
    /// What goes out: the processed voice, or the microphone untouched when nothing processes
    /// it (bypass, a preset without effects).
    pub output_dbfs: f32,
}

/// Levels, once a second while the microphone runs.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Meter {
    /// Peak of the microphone, before processing, in dBFS ([`SILENCE_DBFS`] for silence).
    pub input_dbfs: f32,
    /// Peak of the processed voice.
    pub output_dbfs: f32,
    /// Audio waiting between the microphone and the output.
    pub buffer_ms: f32,
    /// Share of one processor core spent processing (0.01 = 1 %).
    pub load: f32,
}

impl Meter {
    /// A level as JSON can carry it: silence (-∞) and anything not a number become
    /// [`SILENCE_DBFS`].
    pub fn level(dbfs: f32) -> f32 {
        if dbfs.is_finite() {
            dbfs.max(SILENCE_DBFS)
        } else {
            SILENCE_DBFS
        }
    }
}

/// A request the service could not read, and the `id` to answer it with when it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadRequest {
    pub id: Option<u32>,
    pub error: String,
}

pub fn encode_request(request: &Request) -> Vec<u8> {
    encode(request)
}

impl Message {
    pub fn reply(reply: Reply) -> Self {
        Self::Reply(Box::new(reply))
    }
}

pub fn encode_message(message: &Message) -> Vec<u8> {
    let bytes = encode(message);
    if bytes.len() <= MAX_MESSAGE_BYTES {
        return bytes;
    }
    // A very large inventory must not break the pipe for unrelated commands.
    // Keep the first rows (configurable models first). The direct CLI has no limit.
    let mut smaller = message.clone();
    let state = match &mut smaller {
        Message::Event(Event::State(state)) => state.as_mut(),
        Message::Reply(reply) => match &mut reply.body {
            ReplyBody::State(state) => state,
            _ => return bytes,
        },
        _ => return bytes,
    };
    let mut size = bytes.len();
    while size > MAX_MESSAGE_BYTES {
        let Some(entry) = state.inventory.pop() else { break };
        size = size.saturating_sub(encode(&entry).len() + 1);
    }
    encode(&smaller)
}

/// These types only hold strings, numbers, booleans and lists: turning them into JSON cannot
/// fail (serde_json only fails on map keys that are not strings, or on a `Serialize` that
/// reports an error itself). Floats that are not finite become `null`: [`Meter::level`]
/// keeps them out.
fn encode<T: Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_default()
}

pub fn decode_request(bytes: &[u8]) -> Result<Request, BadRequest> {
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(BadRequest {
            id: None,
            error: format!("request too big ({} bytes, at most {MAX_MESSAGE_BYTES})", bytes.len()),
        });
    }
    serde_json::from_slice(bytes).map_err(|error| {
        // Its `id`, if that much can be read, to answer it.
        #[derive(Deserialize)]
        struct IdOnly {
            id: Option<u32>,
        }
        let id = serde_json::from_slice::<IdOnly>(bytes).ok().and_then(|only| only.id);
        BadRequest {
            id,
            error: format!("unreadable request: {error}"),
        }
    })
}

pub fn decode_message(bytes: &[u8]) -> Result<Message, String> {
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(format!(
            "message too big ({} bytes, at most {MAX_MESSAGE_BYTES})",
            bytes.len()
        ));
    }
    serde_json::from_slice(bytes).map_err(|error| format!("unreadable message from the service: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(bytes: &[u8]) -> String {
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    fn running() -> State {
        State {
            microphone: MicrophoneState {
                on: true,
                bypass: false,
                chosen: Some("Microphone (Yeti Classic)".to_owned()),
                preset: Some("voice-clean".to_owned()),
                preset_revision: 3,
                status: Status::Running {
                    input: "Microphone (Yeti Classic)".to_owned(),
                    output: "CABLE Input (VB-Audio Virtual Cable)".to_owned(),
                },
                can_undo: true,
                muted: false,
                disguise: Some(Disguise {
                    voice: "robot".to_owned(),
                    pitch: -3,
                    timbre: 0,
                    strength: 120,
                }),
                headset: Some(Box::new(Headset {
                    listening: Listening::Take,
                    bypass: false,
                    output: Some("Headset Earphone (HyperX 7.1 Audio)".to_owned()),
                    take_ms: Some(8000),
                    recording: false,
                    playing: true,
                    problem: None,
                    own_voice: OwnVoice {
                        on: true,
                        volume: 40,
                        playing: true,
                        problem: None,
                    },
                })),
            },
            autostart: false,
            taskbar_battery: false,
            game_profile: None,
            profile: Some("jeu".to_owned()),
            batteries: vec![Battery {
                name: "G502 X LIGHTSPEED".to_owned(),
                kind: Some("mouse".to_owned()),
                via: "USB Receiver, slot 1".to_owned(),
                twin: false,
                connected: true,
                percent: Some(87),
                estimated: false,
                coarse: None,
                charging: Charge::Discharging,
            }],
            devices: vec![g502()],
            inventory: Vec::new(),
            mouse_revision: 7,
            keyboard_revision: 3,
            headset_revision: 2,
            setup_revision: 0,
            logitech: Vec::new(),
            logitech_revision: 0,
            cooling: false,
            decks: Vec::new(),
            deck_revision: 0,
            sounds_revision: 0,
            sounds_playing: Vec::new(),
            lights: LightsState::default(),
            lamps: LampsState::default(),
            mix_rules: MixRules {
                talk_first: true,
                even: false,
            },
            habits: Habits::default(),
            equalizer: EqualizerState {
                on: true,
                playing: true,
                alone: true,
                bands: vec![6, 4, 2, 0, 0, 0, 0, 0, 0, -3],
                headphones: Some(SoundOutput {
                    id: "{a}".to_owned(),
                    name: "Speakers (HyperX Cloud Alpha Wireless)".to_owned(),
                }),
                through: None,
                waiting: None,
                left: false,
                problem: None,
            },
        }
    }

    fn g502() -> Device {
        Device {
            id: "g502".to_owned(),
            name: "Logitech G502 HERO".to_owned(),
            kind: "mouse".to_owned(),
        }
    }

    #[test]
    fn requests_read_as_documented() {
        let request = Request {
            id: 2,
            body: RequestBody::SetMicrophoneOn { on: false },
        };
        let bytes = encode_request(&request);
        assert_eq!(json(&bytes), r#"{"id":2,"request":"set-microphone-on","on":false}"#);
        assert_eq!(decode_request(&bytes), Ok(request));

        let hello = decode_request(br#"{"request":"hello","id":1,"client":"rigsapp-cli 0.1.0","protocol":1}"#);
        assert_eq!(
            hello.unwrap().body,
            RequestBody::Hello {
                protocol: 1,
                client: "rigsapp-cli 0.1.0".to_owned()
            }
        );
        for body in [
            RequestBody::State,
            RequestBody::Microphones,
            RequestBody::SetBypass { on: true },
            RequestBody::ChooseMicrophone {
                microphone_id: "{0.0.1.00000000}.{a}".to_owned(),
            },
            RequestBody::SetAutostart { on: true },
            RequestBody::SetTaskbarBattery { on: true },
            RequestBody::LanguageChanged,
            RequestBody::ApplyProfile {
                name: "jeu".to_owned(),
                store: false,
            },
            RequestBody::Subscribe { meters: true },
            RequestBody::WatchLevels { on: true },
            RequestBody::SetMicrophoneUsed { used: false },
            RequestBody::StartMicrophone {
                microphone_id: "{source}".into(),
            },
            RequestBody::Presets,
            RequestBody::ChoosePreset {
                name: "voice-clean".to_owned(),
            },
            RequestBody::Batteries,
            RequestBody::BatteryHistory {
                name: "G502 X LIGHTSPEED".to_owned(),
            },
            RequestBody::Devices,
            RequestBody::Profiles,
            RequestBody::Quit,
            RequestBody::Sounds,
            RequestBody::AddSound {
                file: r"C:\Sounds\horn.mp3".to_owned(),
            },
            RequestBody::EditSound {
                edit: rigsapp_core::soundboard::Edit::HearVolume { percent: 40 },
            },
            RequestBody::PlaySound {
                sound: "00000000000000ab".to_owned(),
                on: true,
                only_me: false,
            },
            RequestBody::StopSounds,
            RequestBody::Preset,
            RequestBody::SavePresetAs {
                name: "Ma voix".to_owned(),
            },
            RequestBody::MarkPreset,
            RequestBody::UndoPresetChanges,
            RequestBody::Listen { to: Listening::Take },
            RequestBody::Listen { to: Listening::Off },
            RequestBody::RecordTake { on: true },
            RequestBody::ForgetTake,
            RequestBody::SetHeadsetBypass { on: false },
            RequestBody::SetMicrophoneMuted { on: true },
            RequestBody::SetOwnVoice { on: true, volume: 40 },
            RequestBody::SetEqualizer {
                on: true,
                headphones: "{a}".to_owned(),
                through: "{b}".to_owned(),
                bands: vec![6, 4, 2, 0, 0, 0, 0, 0, 0, -3],
            },
            RequestBody::SetHabits {
                habits: Habits {
                    lamps_off: true,
                    ..Habits::default()
                },
            },
            RequestBody::SetMixRules {
                rules: MixRules {
                    talk_first: true,
                    even: false,
                },
            },
            RequestBody::SetDisguise {
                disguise: Some(Disguise {
                    voice: "monster".to_owned(),
                    pitch: 2,
                    timbre: -1,
                    strength: 100,
                }),
            },
            RequestBody::SetDisguise { disguise: None },
            RequestBody::Outputs,
            RequestBody::ChooseHeadsetOutput {
                output_id: "{0.0.0.00000000}.{b}".to_owned(),
            },
            RequestBody::DeletePreset {
                name: "Ma voix".to_owned(),
            },
            RequestBody::EditPreset {
                edit: PresetEdit::BandSetting {
                    effect: 4,
                    band: 1,
                    key: "q".to_owned(),
                    value: 0.7,
                },
            },
            RequestBody::EditPreset {
                edit: PresetEdit::AddBand { effect: 4 },
            },
            RequestBody::EditPreset {
                edit: PresetEdit::RestoreOriginal,
            },
        ] {
            let request = Request { id: 7, body };
            assert_eq!(decode_request(&encode_request(&request)), Ok(request));
        }
    }

    #[test]
    fn preset_edits_read_as_documented() {
        let edit = decode_request(
            br#"{"id":3,"request":"edit-preset","edit":{"change":"setting","effect":2,"key":"threshold_db","value":-20.5}}"#,
        )
        .unwrap();
        assert_eq!(
            edit.body,
            RequestBody::EditPreset {
                edit: PresetEdit::Setting {
                    effect: 2,
                    key: "threshold_db".to_owned(),
                    value: -20.5
                },
            }
        );
        let newer = decode_request(br#"{"id":3,"request":"edit-preset","edit":{"change":"move-effect","effect":2}}"#);
        assert_eq!(
            newer.unwrap().body,
            RequestBody::EditPreset {
                edit: PresetEdit::Unknown,
            }
        );
        let listen = decode_request(br#"{"id":4,"request":"listen","to":"take"}"#).unwrap();
        assert_eq!(listen.body, RequestBody::Listen { to: Listening::Take });
        let newer = decode_request(br#"{"id":4,"request":"listen","to":"file"}"#).unwrap();
        assert_eq!(newer.body, RequestBody::Listen { to: Listening::Unknown });
    }

    #[test]
    fn a_newer_client_gets_an_answer() {
        // An unknown request, and a field this version does not know: still readable.
        let request = decode_request(br#"{"id":5,"request":"set-volume","volume":0.5}"#).unwrap();
        assert_eq!(request.id, 5);
        assert_eq!(request.body, RequestBody::Unknown);
        let request = decode_request(br#"{"id":6,"request":"set-bypass","on":true,"fade_ms":20}"#).unwrap();
        assert_eq!(request.body, RequestBody::SetBypass { on: true });
    }

    #[test]
    fn a_broken_request_is_answered_when_its_id_can_be_read() {
        let bad = decode_request(br#"{"id":9,"request":"set-bypass"}"#).unwrap_err();
        assert_eq!(bad.id, Some(9), "{bad:?}");
        assert!(bad.error.contains("on"), "the missing field is named: {bad:?}");
        let bad = decode_request(b"not json").unwrap_err();
        assert_eq!(bad.id, None);
        let big = vec![b' '; MAX_MESSAGE_BYTES + 1];
        assert!(decode_request(&big).unwrap_err().error.contains("too big"));
    }

    #[test]
    fn replies_and_events_are_told_apart() {
        let reply = Message::reply(Reply {
            id: 3,
            body: ReplyBody::State(running()),
        });
        let bytes = encode_message(&reply);
        assert!(
            json(&bytes).starts_with(r#"{"id":3,"reply":"state","microphone":{"on":true,"#),
            "{}",
            json(&bytes)
        );
        assert!(json(&bytes).contains(r#""status":{"kind":"running","input":"Microphone (Yeti Classic)","#));
        assert!(
            json(&bytes).contains(r#""batteries":[{"name":"G502 X LIGHTSPEED","kind":"mouse","#),
            "{}",
            json(&bytes)
        );
        assert!(json(&bytes).contains(r#""charging":"discharging"}]"#));
        assert!(
            json(&bytes).contains(r#""devices":[{"id":"g502","name":"Logitech G502 HERO","kind":"mouse"}]"#),
            "{}",
            json(&bytes)
        );
        assert_eq!(decode_message(&bytes), Ok(reply));

        let details = Message::reply(Reply {
            id: 8,
            body: ReplyBody::Devices {
                devices: vec![
                    DeviceDetails {
                        device: g502(),
                        onboard_profile: Some(2),
                        dpi: Some(1600),
                        firmware: None,
                        error: None,
                    },
                    DeviceDetails {
                        device: Device {
                            id: "k70".to_owned(),
                            name: "Corsair K70 LUX RGB".to_owned(),
                            kind: "keyboard".to_owned(),
                        },
                        onboard_profile: None,
                        dpi: None,
                        firmware: None,
                        error: Some("no answer".to_owned()),
                    },
                ],
            },
        });
        let bytes = encode_message(&details);
        assert!(
            json(&bytes).contains(r#"{"id":"g502","name":"Logitech G502 HERO","kind":"mouse","onboard_profile":2,"#),
            "a device's fields sit next to its details: {}",
            json(&bytes)
        );
        assert_eq!(decode_message(&bytes), Ok(details));

        let event = Message::Event(Event::State(Box::new(running())));
        let bytes = encode_message(&event);
        assert!(json(&bytes).starts_with(r#"{"event":"state","#), "{}", json(&bytes));
        assert_eq!(decode_message(&bytes), Ok(event));

        for message in [
            Message::reply(Reply {
                id: 1,
                body: ReplyBody::Welcome {
                    protocol: PROTOCOL,
                    service: "0.1.0".to_owned(),
                },
            }),
            Message::reply(Reply {
                id: 2,
                body: ReplyBody::Microphones {
                    microphones: vec![Microphone {
                        id: "{a}".to_owned(),
                        name: "Microphone (Yeti Classic)".to_owned(),
                        chosen: true,
                        plugged: false,
                    }],
                },
            }),
            Message::reply(Reply {
                id: 3,
                body: ReplyBody::ProfileApplied {
                    profile: "jeu".to_owned(),
                    parts: vec![
                        PartResult {
                            part: "Logitech G502 HERO".to_owned(),
                            outcome: PartOutcome::Applied {
                                lines: vec!["onboard profile 3 active (was 2)".to_owned()],
                            },
                        },
                        PartResult {
                            part: "Corsair K70 LUX RGB".to_owned(),
                            outcome: PartOutcome::Skipped {
                                reason: "not plugged in".to_owned(),
                            },
                        },
                        PartResult {
                            part: "Microphone".to_owned(),
                            outcome: PartOutcome::Failed {
                                error: "no preset".to_owned(),
                            },
                        },
                    ],
                },
            }),
            Message::reply(Reply {
                id: 6,
                body: ReplyBody::BatteryHistory(BatteryHistory {
                    name: "G502 X LIGHTSPEED".to_owned(),
                    now: 29_000_000,
                    points: vec![BatteryPoint {
                        at: 28_999_000,
                        percent: 87,
                        charging: false,
                        gap: true,
                    }],
                    use_left: Some(1800),
                    ..BatteryHistory::default()
                }),
            }),
            Message::reply(Reply {
                id: 5,
                body: ReplyBody::Batteries {
                    batteries: running().batteries,
                },
            }),
            Message::reply(Reply {
                id: 7,
                body: ReplyBody::Profiles {
                    names: vec!["jeu".to_owned(), "normal".to_owned()],
                    active: Some("jeu".to_owned()),
                },
            }),
            Message::reply(Reply {
                id: 4,
                body: ReplyBody::Done {
                    warnings: vec!["settings not saved".to_owned()],
                },
            }),
            Message::Event(Event::Stopping),
            Message::reply(Reply {
                id: 5,
                body: ReplyBody::Error {
                    message: "no microphone".to_owned(),
                },
            }),
            Message::Event(Event::Meter(Meter {
                input_dbfs: -25.5,
                output_dbfs: SILENCE_DBFS,
                buffer_ms: 25.0,
                load: 0.015,
            })),
            Message::Event(Event::Levels(Levels {
                input_dbfs: -18.0,
                output_dbfs: -3.5,
            })),
            Message::reply(Reply {
                id: 9,
                body: ReplyBody::Presets {
                    presets: vec![
                        PresetInfo {
                            name: "voice-clean".to_owned(),
                            description: "Clean, natural voice".to_owned(),
                            builtin: true,
                        },
                        PresetInfo {
                            name: "ma-voix".to_owned(),
                            description: String::new(),
                            builtin: false,
                        },
                    ],
                    chosen: Some("ma-voix".to_owned()),
                },
            }),
            Message::reply(Reply {
                id: 10,
                body: ReplyBody::Preset(PresetDetails {
                    name: "voice-clean".to_owned(),
                    description: "Clean".to_owned(),
                    builtin: false,
                    replaces_builtin: true,
                    effects: vec![EffectDetails {
                        kind: "eq".to_owned(),
                        on: true,
                        settings: Vec::new(),
                        bands: vec![Band {
                            kind: "peak".to_owned(),
                            on: true,
                            settings: vec![Setting {
                                key: "gain_db".to_owned(),
                                value: 3.0,
                                default: 0.0,
                                min: -30.0,
                                max: 30.0,
                                step: 0.1,
                                unit: "db".to_owned(),
                                log: false,
                                main: true,
                            }],
                        }],
                    }],
                    revision: 4,
                }),
            }),
        ] {
            assert_eq!(decode_message(&encode_message(&message)), Ok(message));
        }
    }

    #[test]
    fn the_inventory_cannot_crowd_the_state_out_of_the_pipe() {
        use rigsapp_core::inventory::{Access, Entry, Feature, Support};
        let mut state = running();
        let entry = Entry {
            instance: "test".into(),
            name: "USB".into(),
            kind: "hid".into(),
            model: None,
            usb_id: None,
            collections: 1,
            support: Support::Detected,
            verified: false,
            capabilities: vec![(Feature::LampArray, Access::Detected)],
        };
        state.inventory.push(entry.clone());
        let reply = Message::reply(Reply {
            id: 42,
            body: ReplyBody::State(state.clone()),
        });
        assert_eq!(decode_message(&encode_message(&reply)), Ok(reply));
        state.inventory = vec![entry; 1000];
        let event = Message::Event(Event::State(Box::new(state)));
        let Message::Event(Event::State(received)) = decode_message(&encode_message(&event)).unwrap() else {
            panic!("state")
        };
        assert!((1..1000).contains(&received.inventory.len()));
        assert_eq!(received.devices, running().devices);
    }

    #[test]
    fn what_a_newer_service_sends_is_still_read() {
        let message = decode_message(br#"{"id":4,"reply":"effects","effects":[]}"#).unwrap();
        assert_eq!(
            message,
            Message::reply(Reply {
                id: 4,
                body: ReplyBody::Unknown
            })
        );
        assert_eq!(
            decode_message(br#"{"event":"battery","percent":80}"#).unwrap(),
            Message::Event(Event::Unknown)
        );
        let state = br#"{"event":"state","autostart":true,"keyboard":{},
            "microphone":{"on":true,"bypass":false,"status":{"kind":"sleeping"}}}"#;
        let Message::Event(Event::State(state)) = decode_message(state).unwrap() else {
            panic!("a state");
        };
        assert_eq!(state.microphone.status, Status::Unknown);
        assert_eq!(state.microphone.chosen, None, "missing: none");
        assert_eq!(state.profile, None, "missing (protocol 1): none");
        assert!(state.batteries.is_empty(), "missing (protocol 2): none");
        assert!(state.devices.is_empty(), "missing (protocol 3): none");
        assert_eq!(state.mouse_revision, 0, "missing (protocol 8): 0");
        assert_eq!(state.keyboard_revision, 0, "missing (protocol 10): 0");
        let unused: MicrophoneState =
            serde_json::from_str(r#"{"on":false,"bypass":false,"status":{"kind":"unused"}}"#).unwrap();
        assert_eq!(unused.status, Status::Unused);
        assert!(
            !unused.can_undo && unused.headset.is_none(),
            "missing (protocol 7): none"
        );
        let setting: Setting = serde_json::from_str(
            r#"{"key":"ratio","value":3,"default":3,"min":1,"max":20,"step":0.1,"unit":"ratio","log":true}"#,
        )
        .unwrap();
        assert!(!setting.main, "missing (protocol 7): not a main one");
        let battery: Battery =
            serde_json::from_str(r#"{"name":"Mouse","via":"plugged in","connected":false,"charging":"wireless"}"#)
                .unwrap();
        assert_eq!((battery.charging, battery.percent), (Charge::Unknown, None));
        assert!(state.autostart);
        let part: PartResult = serde_json::from_str(r#"{"part":"Mouse","outcome":"half-done"}"#).unwrap();
        assert_eq!(part.outcome, PartOutcome::Unknown);
    }

    #[test]
    fn mouse_messages_read_as_documented() {
        let request = decode_request(
            br#"{"id":5,"request":"edit-mouse","device":"g502","edit":{"change":"button","button":"g7","action":{"kind":"key","usage":4,"modifiers":1}}}"#,
        )
        .unwrap();
        assert_eq!(
            request.body,
            RequestBody::EditMouse {
                device: "g502".to_owned(),
                profile: None,
                ram: false,
                edit: MouseEdit::Button {
                    button: "g7".to_owned(),
                    g_shift: false,
                    action: ButtonAction::Key { usage: 4, modifiers: 1 },
                },
            }
        );
        let lighting = RequestBody::EditMouse {
            device: "g502".to_owned(),
            profile: Some(3),
            ram: true,
            edit: MouseEdit::Lighting {
                zone: "logo".to_owned(),
                effect: LightingEffect::Breathing {
                    color: "00DCFF".to_owned(),
                    period_ms: 4000,
                    brightness: 100,
                },
            },
        };
        let bytes = encode_request(&Request { id: 6, body: lighting });
        assert_eq!(
            json(&bytes),
            r#"{"id":6,"request":"edit-mouse","device":"g502","profile":3,"ram":true,"edit":{"change":"lighting","zone":"logo","effect":{"kind":"breathing","color":"00DCFF","period_ms":4000,"brightness":100}}}"#
        );
        for body in [
            RequestBody::Mouse {
                device: "g502".to_owned(),
                profile: None,
            },
            RequestBody::MarkMouse {
                device: "g502".to_owned(),
            },
            RequestBody::UndoMouseChanges {
                device: "g502".to_owned(),
                profile: Some(3),
            },
        ] {
            let request = Request { id: 9, body };
            assert_eq!(decode_request(&encode_request(&request)), Ok(request));
        }
        for edit in [
            MouseEdit::Dpi { slot: 1, dpi: 1600 },
            MouseEdit::DpiSlots {
                values: vec![800, 1600],
            },
            MouseEdit::RemoveDpiSlot { slot: 1 },
            MouseEdit::DefaultDpiSlot { slot: 0 },
            MouseEdit::ShiftDpiSlot { slot: 4 },
            MouseEdit::SelectDpiSlot { slot: 2 },
            MouseEdit::ReportRate { interval_ms: 2 },
            MouseEdit::ButtonFactory {
                button: "g9".to_owned(),
                g_shift: true,
            },
            MouseEdit::ProfileEnabled { enabled: true },
            MouseEdit::ActivateProfile,
            MouseEdit::Lighting {
                zone: "dpi".to_owned(),
                effect: LightingEffect::Off,
            },
        ] {
            let request = Request {
                id: 10,
                body: RequestBody::EditMouse {
                    device: "g502".to_owned(),
                    profile: None,
                    ram: false,
                    edit,
                },
            };
            assert_eq!(decode_request(&encode_request(&request)), Ok(request));
        }
        let newer = decode_request(
            br#"{"id":7,"request":"edit-mouse","device":"g502","edit":{"change":"macro","button":"g4"}}"#,
        )
        .unwrap();
        assert!(matches!(
            newer.body,
            RequestBody::EditMouse {
                edit: MouseEdit::Unknown,
                ..
            }
        ));

        let details = MouseDetails {
            device: "g502".to_owned(),
            name: "G502 HERO".to_owned(),
            onboard: true,
            profiles: vec![OnboardProfile {
                number: 2,
                enabled: true,
                active: true,
                name: None,
                valid: true,
            }],
            profile: 2,
            dpi_ranges: vec![DpiRange {
                min: 100,
                max: 25600,
                step: 50,
            }],
            dpi_slots: vec![Some(400), Some(800), Some(1600), None, None],
            default_dpi_slot: 2,
            shift_dpi_slot: Some(0),
            dpi_slot_in_use: Some(2),
            dpi_in_use: Some(1600),
            report_interval_ms: 1,
            report_intervals_ms: vec![1, 2, 4, 8],
            g_shift: true,
            macros: true,
            angle_snapping: Some(false),
            sleep: Some(MouseSleep {
                save_power_s: 60,
                switch_off_s: 300,
            }),
            tuning: None,
            settings: Vec::new(),
            untested: false,
            zones: vec![MouseZone {
                zone: "logo".to_owned(),
                name: "Logo".to_owned(),
                fr: None,
                position: Some(DrawingPosition {
                    view: "top".to_owned(),
                    x: 0.5,
                    y: 0.75,
                }),
                effect: LightingEffect::Fixed {
                    color: "00DCFF".to_owned(),
                },
                effects: vec!["off".to_owned(), "fixed".to_owned()],
            }],
            buttons: vec![MouseButton {
                button: "g9".to_owned(),
                name: "G9 (profile)".to_owned(),
                fr: Some("G9 (profil)".to_owned()),
                position: None,
                action: ButtonAction::Special {
                    name: "profile-cycle".to_owned(),
                },
                g_shift_action: Some(ButtonAction::Disabled),
                factory: Some(ButtonAction::Mouse { buttons: 1 }),
                factory_g_shift: None,
            }],
            pending: true,
            can_undo: false,
            not_written: Some("G HUB is running".to_owned()),
        };
        let reply = Message::reply(Reply {
            id: 9,
            body: ReplyBody::Mouse(details),
        });
        let bytes = encode_message(&reply);
        assert!(json(&bytes).starts_with(r#"{"id":9,"reply":"mouse","device":"g502","#));
        assert_eq!(decode_message(&bytes), Ok(reply));
        let action: ButtonAction = serde_json::from_str(r#"{"kind":"sequence"}"#).unwrap();
        assert_eq!(action, ButtonAction::Unknown);
        let effect: LightingEffect = serde_json::from_str(r#"{"kind":"wave","speed":3}"#).unwrap();
        assert_eq!(effect, LightingEffect::Unknown);
    }

    #[test]
    fn headset_messages_read_as_documented() {
        let request = Request {
            id: 4,
            body: RequestBody::EditHeadsetSettings {
                edit: HeadsetEdit::AutoOff { minutes: 30 },
            },
        };
        let bytes = encode_request(&request);
        assert_eq!(
            json(&bytes),
            r#"{"id":4,"request":"edit-headset-settings","edit":{"change":"auto-off","minutes":30}}"#
        );
        assert_eq!(decode_request(&bytes), Ok(request));
        let newer =
            decode_request(br#"{"id":5,"request":"edit-headset-settings","edit":{"change":"surround","on":true}}"#)
                .unwrap();
        assert_eq!(
            newer.body,
            RequestBody::EditHeadsetSettings {
                edit: HeadsetEdit::Unknown
            }
        );
        let reply = Message::reply(Reply {
            id: 4,
            body: ReplyBody::HeadsetSettings(HeadsetSettings {
                name: "HyperX Cloud Alpha Wireless".to_owned(),
                on: true,
                auto_off: Some(30),
                ..HeadsetSettings::default()
            }),
        });
        assert_eq!(decode_message(&encode_message(&reply)), Ok(reply));
    }

    #[test]
    fn keyboard_messages_read_as_documented() {
        let request = decode_request(
            br#"{"id":5,"request":"edit-keyboard","device":"k70","edit":{"change":"colour","keys":["z","q","s","d"],"color":"FF0000"}}"#,
        )
        .unwrap();
        assert_eq!(
            request.body,
            RequestBody::EditKeyboard {
                device: "k70".to_owned(),
                ram: false,
                edit: KeyboardEdit::Colour {
                    keys: ["z", "q", "s", "d"].map(str::to_owned).to_vec(),
                    color: "FF0000".to_owned(),
                },
            }
        );
        let brightness = RequestBody::EditKeyboard {
            device: "k70".to_owned(),
            ram: true,
            edit: KeyboardEdit::Brightness { level: 2 },
        };
        let bytes = encode_request(&Request {
            id: 6,
            body: brightness,
        });
        assert_eq!(
            json(&bytes),
            r#"{"id":6,"request":"edit-keyboard","device":"k70","ram":true,"edit":{"change":"brightness","level":2}}"#
        );
        for body in [
            RequestBody::Keyboard {
                device: "k70".to_owned(),
            },
            RequestBody::EditKeyboard {
                device: "k70".to_owned(),
                ram: true,
                edit: KeyboardEdit::EndTrial,
            },
            RequestBody::MarkKeyboard {
                device: "k70".to_owned(),
            },
            RequestBody::UndoKeyboardChanges {
                device: "k70".to_owned(),
            },
        ] {
            let request = Request { id: 9, body };
            assert_eq!(decode_request(&encode_request(&request)), Ok(request));
        }
        // A change of a later version: the request is read, the change is not.
        let newer = decode_request(
            br#"{"id":7,"request":"edit-keyboard","device":"k70","edit":{"change":"reverb","kind":"wave"}}"#,
        )
        .unwrap();
        assert!(matches!(
            newer.body,
            RequestBody::EditKeyboard {
                edit: KeyboardEdit::Unknown,
                ..
            }
        ));

        let details = KeyboardDetails {
            device: "k70".to_owned(),
            name: "Corsair K70 LUX RGB".to_owned(),
            firmware: "3.08".to_owned(),
            width: Some(22.5),
            height: Some(7.75),
            keys: vec![
                KeyboardKey {
                    key: "esc".to_owned(),
                    name: "Escape".to_owned(),
                    fr: Some("Échap".to_owned()),
                    label: "Échap".to_owned(),
                    group: Some("function".to_owned()),
                    place: Some(KeyPlace {
                        x: 0.0,
                        y: 1.25,
                        w: 1.0,
                        h: 1.0,
                    }),
                    color: "202020".to_owned(),
                },
                KeyboardKey {
                    key: "a".to_owned(),
                    name: "A".to_owned(),
                    fr: None,
                    label: "A".to_owned(),
                    group: None,
                    place: None,
                    color: "FF0000".to_owned(),
                },
            ],
            stores: true,
            own_lighting: false,
            tuned: false,
            can: KeyboardAbilities::default(),
            untested: false,
            onboard: 0,
            effects: false,
            plays_alone: false,
            show: Show::default(),
            matches: None,
            missing_games: Vec::new(),
            brightness: Some(2),
            max_brightness: 3,
            profile: Some("jeu".to_owned()),
            trial: false,
            pending: true,
            can_undo: true,
            not_written: Some("iCUE is running".to_owned()),
            vendor_app: None,
        };
        let reply = Message::reply(Reply {
            id: 9,
            body: ReplyBody::Keyboard(details),
        });
        let bytes = encode_message(&reply);
        assert!(json(&bytes).starts_with(
            r#"{"id":9,"reply":"keyboard","device":"k70","name":"Corsair K70 LUX RGB","firmware":"3.08","width":22.5,"height":7.75,"keys":[{"key":"esc","name":"Escape","fr":"Échap","label":"Échap","group":"function","place":{"x":0.0,"y":1.25,"w":1.0,"h":1.0},"color":"202020"},{"key":"a","name":"A","label":"A","color":"FF0000"}],"#
        ));
        assert_eq!(decode_message(&bytes), Ok(reply));
    }

    #[test]
    fn levels_fit_in_json() {
        assert_eq!(Meter::level(-12.5), -12.5);
        assert_eq!(Meter::level(f32::NEG_INFINITY), SILENCE_DBFS);
        assert_eq!(Meter::level(f32::NAN), SILENCE_DBFS);
        assert_eq!(Meter::level(-500.0), SILENCE_DBFS);
    }

    #[test]
    fn a_keyboard_s_setup_goes_both_ways() {
        use rigsapp_core::keyboard_setup::Touch;
        use rigsapp_core::screen::{Page, Screen};
        let set = RequestBody::EditKeyboardSetup {
            device: "apex".to_owned(),
            program: Some("cs2.exe".to_owned()),
            over: Some(4),
            edit: SetupEdit::Set {
                part: Part::Screen {
                    screen: Some(Screen {
                        pages: vec![Page::System],
                        stay: 6,
                    }),
                },
            },
        };
        let bytes = encode_request(&Request {
            id: 4,
            body: set.clone(),
        });
        assert_eq!(
            json(&bytes),
            r#"{"id":4,"request":"edit-keyboard-setup","device":"apex","program":"cs2.exe","over":4,"edit":{"change":"set","part":"screen","screen":{"pages":[{"show":"system"}],"stay":6}}}"#
        );
        assert_eq!(decode_request(&bytes).unwrap().body, set);
        for edit in [
            SetupEdit::Set {
                part: Part::Touch {
                    touch: Some(Touch::default()),
                },
            },
            SetupEdit::Set {
                part: Part::Shortcuts { shortcuts: None },
            },
            SetupEdit::RemoveGame {
                program: "cs2.exe".to_owned(),
            },
            SetupEdit::Store {
                profile: 5,
                name: Some("Jeu".to_owned()),
            },
            SetupEdit::ImportStored { profile: 1 },
        ] {
            let body = RequestBody::EditKeyboardSetup {
                device: "apex".to_owned(),
                program: None,
                over: None,
                edit,
            };
            let bytes = encode_request(&Request {
                id: 5,
                body: body.clone(),
            });
            assert_eq!(decode_request(&bytes).unwrap().body, body);
        }
    }

    #[test]
    fn a_keyboard_s_own_profile_crosses_the_channel() {
        use rigsapp_core::onboard_profile::{OnboardAction, OnboardLight};
        let mut content = OnboardContent {
            light: Some(OnboardLight::default()),
            ..OnboardContent::default()
        };
        let copy = OnboardAction::Macro {
            strokes: "+E0 +06 -06 -E0".parse().unwrap(),
        };
        content.function.insert("c".to_owned(), copy);
        content.normal.insert("a".to_owned(), OnboardAction::Unknown);
        let body = RequestBody::StoreOnboard {
            device: "ministreak".to_owned(),
            profile: 2,
            content: Box::new(content.clone()),
        };
        let bytes = encode_request(&Request {
            id: 3,
            body: body.clone(),
        });
        assert!(
            json(&bytes).contains(r#""fn":{"c":{"does":"macro","strokes":"+E0 +06 -06 -E0"}}"#),
            "{}",
            json(&bytes)
        );
        assert_eq!(decode_request(&bytes).unwrap().body, body);
        let read = decode_request(br#"{"id":4,"request":"onboard","device":"ministreak"}"#).unwrap();
        assert!(matches!(read.body, RequestBody::Onboard { profile: None, .. }));
        let reply = Message::Reply(Box::new(Reply {
            id: 3,
            body: ReplyBody::Onboard(Box::new(OnboardDetails {
                device: "ministreak".to_owned(),
                profile: 2,
                profiles: 4,
                active: 1,
                content,
                can_change: BTreeMap::from([("a".to_owned(), 0x14), ("c".to_owned(), 0x06)]),
                restorable: true,
                vendor_app: None,
            })),
        }));
        assert_eq!(decode_message(&encode_message(&reply)).unwrap(), reply);
    }

    #[test]
    fn the_library_crosses_the_channel() {
        use rigsapp_core::actions::MAX_ACTIONS;
        use rigsapp_core::macros::{MAX_STEPS, Step};

        let one = Macro {
            name: "Copie".to_owned(),
            steps: vec![
                Step::Key {
                    usage: 0xE7,
                    down: true
                };
                MAX_STEPS
            ],
            ..Macro::default()
        };
        for body in [
            RequestBody::Library,
            RequestBody::ProfilesChanged,
            RequestBody::Macro {
                name: "Copie".to_owned(),
            },
            RequestBody::EditLibrary {
                edit: LibraryEdit::SetMacro { one: one.clone() },
            },
            RequestBody::EditLibrary {
                edit: LibraryEdit::SetAction {
                    name: "Site".to_owned(),
                    action: Action::ToggleMicrophone,
                },
            },
            RequestBody::EditMouse {
                device: "g502x".to_owned(),
                profile: None,
                ram: false,
                edit: MouseEdit::Sleep(MouseSleep {
                    save_power_s: 60,
                    switch_off_s: 300,
                }),
            },
        ] {
            let bytes = encode_request(&Request {
                id: 5,
                body: body.clone(),
            });
            assert!(bytes.len() < MAX_MESSAGE_BYTES);
            assert_eq!(decode_request(&bytes).unwrap().body, body);
        }
        // An older client's word for a macro.
        let action: ButtonAction = serde_json::from_str(r#"{"kind":"macro"}"#).unwrap();
        assert_eq!(action, ButtonAction::Macro { name: None });

        // Every action as long as it can be: still one message.
        let mut library = rigsapp_core::actions::Library::default();
        for index in 0..MAX_ACTIONS {
            let action = if index % 2 == 0 {
                Action::Text {
                    text: "\n".repeat(rigsapp_core::actions::MAX_TEXT),
                }
            } else {
                Action::Open {
                    target: "\\".repeat(400),
                    arguments: "\"".repeat(400),
                }
            };
            library.set_action(&format!("{index:040}"), action).unwrap();
        }
        let info = MacroInfo {
            name: "é".repeat(40),
            play: Play::UntilPressedAgain,
            steps: MAX_STEPS,
            duration_ms: u32::MAX,
        };
        let reply = Message::reply(Reply {
            id: u32::MAX,
            body: ReplyBody::Library(Library {
                actions: library.actions,
                macros: vec![info; rigsapp_core::actions::MAX_MACROS],
                ..Library::default()
            }),
        });
        let bytes = encode_message(&reply);
        assert!(bytes.len() < MAX_MESSAGE_BYTES, "{}", bytes.len());
        assert_eq!(decode_message(&bytes), Ok(reply));
    }
}
