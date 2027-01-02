//! `rigsapp-cli`: development and diagnostic tool for Rigsapp.
//!
//! Arguments are matched by hand on slices of `&str` (see `args.rs`): a handful of commands
//! does not justify an argument-parsing crate. Each command group lives in its own module.

mod apex;
mod args;
mod audio;
mod battery;
mod buttons;
mod controllers;
mod corsair_live;
mod device;
mod dpi;
mod drivers;
mod fnatic;
mod friend_test;
mod headset;
mod info;
mod kept_keyboards;
mod keyboard;
mod lighting;
mod memory;
mod mice;
mod pointer;
mod profiles;
mod rongyuan;
mod service;
mod tuning;
mod webcam;
mod writes;

use std::error::Error;
use std::process::ExitCode;

use device::{Family, Opened, with_device, with_hidpp};

type CliResult = Result<(), Box<dyn Error>>;

const USAGE: &str = "\
Rigsapp development tool

Usage:
  rigsapp-cli catalog [import <file>]  Show or upgrade the device catalog
  rigsapp-cli diagnostic [file.json]    Local report without names, paths, instance IDs or serials
  rigsapp-cli lights                    List Windows LampArray lighting devices
  rigsapp-cli lights openrgb            Read the optional local SDK on port 6742
  rigsapp-cli mixer [summary]           Windows application volumes and available output count
  rigsapp-cli sensors                   Read CPU, memory, GPUs and optional local sensors
  rigsapp-cli tuning [<power supply's watts>] [watch <seconds>]
                                        What could be tuned in this PC, and the dangers; nothing is
                                        changed. watch: look at it first while a game runs
  rigsapp-cli tuning examples           The same for simulated PCs
  rigsapp-cli cooling                   Read connected H100i Platinum sensors
  rigsapp-cli adaptive [dpi <key> <n>]  Detect generic HID++ mice, set supported live DPI
  rigsapp-cli controllers [status|on|off|steamless-preview|priority steam|priority rigsapp|priority steam-game]
  rigsapp-cli controllers export <file> | import <file> | check <file> | defaults
  rigsapp-cli inventory                 Grouped HID and audio devices, status and adapter capabilities (passive)
  rigsapp-cli list [--all]              Supported devices plugged in, with their id (--all: every HID collection)
  rigsapp-cli info                      Name, firmware and protocol version of the device
  rigsapp-cli battery [--report]        Battery of the wireless devices (Logitech: paired to a
                                        receiver, by cable or on a headset's dongle), asked to the
                                        service when it runs; --report: everything found, raw, to
                                        send when one is not read right

Windows drivers (read only; the window installs them):
  rigsapp-cli drivers                   The driver of each USB, HID and sound device plugged in
  rigsapp-cli drivers check             Also ask Windows Update for newer ones (about ten seconds)

Webcams (any Windows drives by itself; what is set is kept and given back after a replug):
  rigsapp-cli webcam                    Settings of the webcams plugged in, with their ranges
  rigsapp-cli webcam set <setting> <value|auto> [<setting> <value|auto>…]
  rigsapp-cli webcam look natural|warm|cool|vivid|soft|black-and-white
  rigsapp-cli webcam adjust [<name> <value>…]  Zoom, framing, mirror, colours done by Rigsapp
  rigsapp-cli webcam preset [save|use|delete <name>]   Your own presets
  rigsapp-cli webcam reset              Factory settings, nothing kept
  rigsapp-cli webcam restore            Give back what is kept, as the service does
  rigsapp-cli webcam background         What is behind the person, and whether programs receive it
  rigsapp-cli webcam background off|blur <1-100>|charcoal|grey|blue|sand|green|picture

Pointer and typing (Windows' own settings: any mouse and any keyboard):
  rigsapp-cli pointer                   As they are now
  rigsapp-cli pointer set <setting> <value> [<setting> <value>...]
                                        speed 1-20 | acceleration on|off | wheel-lines 0-100|page
                                        wheel-characters 0-100 | double-click 100-900 (ms)
                                        swap-buttons on|off | repeat-delay 0-3 | repeat-speed 0-31

Headsets (HyperX Cloud Alpha Wireless, by its dongle):
  rigsapp-cli headset                   Its own settings (read only)
  rigsapp-cli headset sidetone on|off   Hear your own voice in it
  rigsapp-cli headset auto-off <1-60|never>
                                        Switch itself off after this many minutes without sound
  rigsapp-cli headset voice on|off      Its voice prompts
  rigsapp-cli headset mute on|off       Mute its microphone

Reports for a device Rigsapp was never tried on, to send to whoever works on it:
  rigsapp-cli mouse-report [<file>]     Read all it can of an Attack Shark X3 Pro, to send it: nothing
                                        is written to the mouse
  rigsapp-cli keyboard-report [<file>]  The same for a Fnatic miniSTREAK
  rigsapp-cli friend-test [<file>]      The same for all that is plugged in, whatever its maker, with
                                        questions in French; what it tries for a moment is asked for
                                        first, and put back

Mice, headsets and lights of the other makers (Lamzu, Pulsar, ATK, ASUS, ROCCAT, Cooler Master, MSI,
Sony INZONE, Audeze, EPOS…):
  rigsapp-cli mice                      What Rigsapp reads in them; nothing is written
  rigsapp-cli mice restore <file> [--yes]
                                        What a backup made before Rigsapp's first change would change, then
                                        put it back with --yes; its profile must be the one in use

Game controllers that keep settings (GameSir, Flydigi, 8BitDo Ultimate 2, DualSense Edge):
  rigsapp-cli pads                      What Rigsapp reads in them; nothing is written
  rigsapp-cli pads restore <file> [--yes]
                                        What such a backup would change, then put it back with --yes

Keyboards that keep their settings (Wooting, Keychron, AULA, Redragon, Glorious, ASUS, Akko, MonsGeek,
Epomaker, ATK, Ajazz, and those VIA can set):
  rigsapp-cli keyboards                 What Rigsapp reads in them; nothing is written
  rigsapp-cli keyboards backup          Save on this PC what they keep; nothing is written in them
  rigsapp-cli keyboards restore <file> [--yes]
                                        What such a backup would change, then put it back with --yes

Every command takes --device <id> (g502, k70…: see `rigsapp-cli list`). It is only needed
when several plugged devices can do the command.

Mice (Logitech HID++: G502 HERO):
  rigsapp-cli features                  Full HID++ feature table (diagnostic report)
  rigsapp-cli memory                    Overview of the profiles in the mouse's internal memory
  rigsapp-cli memory show [<n>]         Everything in onboard profile n (default: the active one)
  rigsapp-cli memory dump [<n>|all]     Raw bytes of profile n, or of the whole memory
  rigsapp-cli memory backup             Save the whole internal memory to a file
  rigsapp-cli memory restore <file> [--yes]
                                        Show what a backup would change; --yes writes it back
  rigsapp-cli memory switch <n>         Make enabled profile n the active one, like the profile button
  rigsapp-cli memory enable|disable <n> Let the profile button (and `switch`) reach profile n, or not

  rigsapp-cli dpi get [--onboard <n>]   Live DPI and the DPI slots of a profile
  rigsapp-cli dpi set <value> [--slot <1-5>] [--onboard <n>]
                                        Store a DPI value in a slot (default: the slot in use)
  rigsapp-cli dpi set <v1> <v2> … [--onboard <n>]
                                        Replace all the DPI slots of a profile (1 to 5 values)
  rigsapp-cli dpi set <value> --ram     Change the live DPI only
  rigsapp-cli dpi slot <1-5>            Select a DPI slot of the active profile, like the DPI buttons
  rigsapp-cli dpi default <1-5> [--onboard <n>]
                                        Store the slot a profile starts with
  rigsapp-cli dpi shift <1-5> [--onboard <n>]
                                        Store the slot used while the DPI shift button is held
  rigsapp-cli rate get [--onboard <n>]  Report rate (polling rate)
  rigsapp-cli rate set <hz> [--onboard <n>]
                                        Store the report rate: 1000, 500, 250 or 125
  rigsapp-cli led get [--onboard <n>]   Lighting zones and effects
  rigsapp-cli led set <zone|all> <effect> [--onboard <n>] [--ram]
                                        Store (or, with --ram, only show) a lighting effect:
                                        off | fixed RRGGBB | breathing RRGGBB [ms] [%] | cycle [ms] [%]
  rigsapp-cli button list [--onboard <n>]
                                        What each button does
  rigsapp-cli button set <button> <action> [--shift] [--onboard <n>]
                                        Store what a button does (--shift: while G-shift is held)
  rigsapp-cli button actions            The actions `button set` accepts

  Onboard profiles are numbered from 1; without --onboard, commands use the active one.
  Settings are stored in the profile in the mouse's memory, so they stay without Rigsapp.
  Every such change first saves the whole memory to %LOCALAPPDATA%\\Rigsapp\\backups.
  --ram changes only the live setting: nothing is written to the mouse's memory, and the
  active profile's setting comes back on a profile switch or a replug.

Keyboards (Corsair NXP: K70 LUX RGB):
  rigsapp-cli info                      Firmware, physical layout and poll rate (set by the switch at the back)
  rigsapp-cli led get                   Colours stored in the keyboard
  rigsapp-cli led set <keys> <RRGGBB> [<keys> <RRGGBB>…] [--ram] [--brightness <0-3>]
                                        Store key colours in the keyboard and show them now
                                        (--ram: only show them, starting from the stored ones)
  rigsapp-cli led brightness <0-3>      Brightness of the colours shown, like the brightness key
  rigsapp-cli led keys                  Key ids and groups accepted in <keys> (a,z,letters,all,0x0A…)
  rigsapp-cli led test [<ms>]           Light the keys one by one, to check the key table
  rigsapp-cli led try-motion <1-4>      Fnatic STREAK only: 8 seconds of a motion no documentation promises:
                                        two halves, two colours that cross, embers, a moving line
  rigsapp-cli led release               SteelSeries Apex only: its own lighting again (its `led set` never
                                        stores anything)
  rigsapp-cli memory [show]             What the keyboard stores: profile and mode names, colours
  rigsapp-cli memory backup             Save what the keyboard stores to a file
  rigsapp-cli memory restore <file> [--yes]
                                        Show what a backup would change; --yes stores its colours
  rigsapp-cli memory show [<n>] --device apex
                                        SteelSeries Apex: its five profiles, or all of profile n
  rigsapp-cli memory dump [<n>] --device apex
                                        Raw bytes of profile n (default: the five)
  rigsapp-cli memory [show [<n>] | backup | switch <n>] --device ministreak
                                        Fnatic miniSTREAK: its four profiles, or all of profile n; save
                                        them to a file; use another one

  Stored colours stay without Rigsapp: the keyboard shows them on its own after a replug.
  Every such change first saves what the keyboard stores to %LOCALAPPDATA%\\Rigsapp\\backups.
  Colours shown by Rigsapp (and --ram) stay until a replug, which brings back the stored
  ones (no command does).

Profiles (Rigsapp's own: what to set on each device, applied together):
  rigsapp-cli profiles                  The profiles and what each one sets
  rigsapp-cli profiles show <name>      What a profile sets, and its file
  rigsapp-cli profiles apply <name> [--store]
                                        The mouse switches to its onboard profile (and keeps it after
                                        a replug), the keyboard shows the colours, the microphone takes
                                        the preset. --store also stores the colours in the keyboard
                                        (after a backup), which then shows them without Rigsapp.
                                        Through the service when it runs: it then shows the profile
                                        and gives the keyboard its colours back after a replug
  rigsapp-cli profiles set <name> <mouse> <n>
                                        The mouse's onboard profile to use (`rigsapp-cli memory`)
  rigsapp-cli profiles set <name> <keyboard> <keys> <RRGGBB>… [--brightness <0-3>]
                                        The keyboard's colours, over every key off
  rigsapp-cli profiles set <name> microphone <preset>
                                        The preset of the service's microphone
  rigsapp-cli profiles set <name> windows <setting> <value>...
                                        Windows' pointer and typing settings (see `pointer`)
  rigsapp-cli profiles programs <name> <program.exe>...|none
                                        Apply it by itself while one of these programs is in front, then
                                        put back what was there (service running)
  rigsapp-cli profiles unset <name> <device|microphone|windows>
                                        Leave a device (or the microphone) as it is
  rigsapp-cli profiles delete <name>    Delete a profile

  <mouse> and <keyboard> are device ids (g502, k70: see `rigsapp-cli list`). `set` creates the
  profile if needed; a device a profile leaves out stays as it is. Without --store, applying
  a profile changes no setting stored in the devices. Files: %APPDATA%\\Rigsapp\\profiles.

Audio (any microphone Windows knows):
  rigsapp-cli audio devices [--ids]     Microphones and outputs, their format, the Windows defaults,
                                        and whether the VB-CABLE virtual cable is installed
  rigsapp-cli audio record <seconds> <file.wav> [--input <name>]
                                        Record a microphone as is (default: the Windows default one)
  rigsapp-cli audio process <file.wav> [<output.wav>] [--preset <preset>] [--overwrite]
                                        Run a recording through a preset (default: voice-clean) and
                                        compare; without <output.wav>: <file>-<preset>.wav, replaced
  rigsapp-cli audio analyze <file.wav>  Levels, loudness, noise floor, spectrum and mains hum
  rigsapp-cli audio presets             Built-in presets and yours (%APPDATA%\\Rigsapp\\audio\\presets)
  rigsapp-cli audio presets show <preset>
                                        A preset's settings (voice-clean also documents the format)
  rigsapp-cli audio presets copy <preset> <new-name>
                                        Copy a preset into your folder, to edit it
  rigsapp-cli audio use [<preset>] [--input <name>]
                                        Choose the preset of a microphone (default: the Windows
                                        default one), used by monitor and run; alone: show them
  rigsapp-cli audio monitor [--preset <preset>] [--input <name>] [--output <name>]
                                        Hear your processed voice live (default output: the Windows
                                        default one; use headphones). Keys: b bypass, r reload, q quit;
                                        saving the preset file reloads it
  rigsapp-cli audio run [--preset <preset>] [--input <name>] [--output <name>]
                                        The same, for other programs: plays into VB-CABLE's
                                        \"CABLE Input\" (default); Discord, OBS… record \"CABLE Output\"
  rigsapp-cli audio clip [--seconds <1-10>] [--preset <preset>] [--input <name>] [--output <name>]
                                        Record a take (default: 5 s; in memory only), then hear it in
                                        a loop through the preset (default output: the Windows
                                        default one). Keys: b bypass, r reload, q quit; saving the
                                        preset file is heard at once on the take
  rigsapp-cli audio capture-check [--output <name>]
                                        Whether a program recording every program's sound (Discord
                                        sharing a whole screen, OBS) also gets what plays into the
                                        output (default: \"CABLE Input\"), in shared and exclusive
                                        mode: a quiet tone plays into it, twice 1.5 s

  rigsapp-cli audio surround [--output <name>] [off|sonic|dolby|dts]
                                        Sound all around in headphones, by Windows itself
  rigsapp-cli audio sidetone [--output <name>] [<0-100>|mute|unmute]
                                        The own voice of a USB headset, when Windows can set it
  rigsapp-cli audio volume [--input <name>|--output <name>] [<0-100>|mute|unmute]
                                        The volume of whole microphones and outputs, as Windows keeps
                                        it; changes it for every program (default: the default output)

  <name> is a part of a device name that only one device has (yeti), its full name or its ID.
  <preset> is a preset name, or the path of a .toml preset file.

Service (rigsapp-service.exe: Rigsapp in the background, with its tray icon):
  rigsapp-cli service [status]          Whether it runs, its microphone and settings
  rigsapp-cli service inventory         Inventory with live checks for known devices (read only)
  rigsapp-cli service mic               The microphones it can use, its own marked
  rigsapp-cli service mic enable|disable  Handle a microphone (the Windows default), or none at all
  rigsapp-cli service mic on|off        Turn its microphone on or off (off releases the microphone)
  rigsapp-cli service mic use <name>    Use another microphone
  rigsapp-cli service mic mute on|off   Mute it for every program, or let it be heard again
  rigsapp-cli service own-voice on [<5-100>]|off  Hear it in the headphones, at this volume
  rigsapp-cli service equalizer [on [<output to go through>]|off|bands <10 gains in dB>]
                                        The equalizer of the headphones (what is heard is about 40 ms late)
  rigsapp-cli service voice [<voice>|off [<pitch> <timbre> [<strength>]]]  Voice changer: a robot, a monster…
  rigsapp-cli service bypass on|off     Send the microphone untouched (on), or the processed voice
  rigsapp-cli service autostart on|off  Start it with Windows
  rigsapp-cli service taskbar on|off    Write the batteries in the taskbar (on), or an icon each
  rigsapp-cli service watch [--meters]  Show its changes as they come (and its levels); q quits
  rigsapp-cli service start|stop        Start it (from the folder of rigsapp-cli.exe), or stop it
  rigsapp-cli service actions           What buttons and keys can have the PC do (service running)
  rigsapp-cli service actions open <name> <program|file|site> [<arguments>] | text <name> <text>
                                    | macro <name> <macro> | profile <name> <profile> | mute <name>
                                    | voice <name> <voice> | sound <name> <id> | stop-sounds <name>
                                    | rename <name> <new> | remove <name>
  rigsapp-cli service sounds            The soundboard: the user's own sounds, played into the microphone
  rigsapp-cli service sounds add <file> | play <n> [me] | stop | remove <n>
                                        `me`: in the user's headset only
  rigsapp-cli service sounds name <n> <name> | volume <n> <0-200> | loop <n> on|off
                                    | icon <n> <horn|laugh|bell|...>
                                    | key <n>|stop <keys>|none | hear on|off|<0-100>
  rigsapp-cli service macros [show <name> | rename <name> <new> | remove <name>]
  rigsapp-cli service macros set <name> [held|toggle] <step>... [release <step>...]
                                        Played once, or again and again while held or until pressed again.
                                        Steps: ctrl+c | down:<key> | up:<key> | click:<1-5> |
                                        media:<name> | wheel:<n> | wait:<ms>
  rigsapp-cli service mouse [--onboard <n>]
                                        A mouse's onboard profiles as the service reads them for the
                                        interface (default: the active profile)
  rigsapp-cli service mouse dpi <slot> <dpi> [--onboard <n>]
                                        Change a DPI slot (1-5) through the service, which writes it a
                                        second later (backup first: one per mouse and per run)
  rigsapp-cli service mouse button <button> <action> [--shift] [--onboard <n>]
                                        The actions of `button set`, and: factory | macro <name> (copied
                                        in the mouse, plays without Rigsapp) | pc <name> (an action below)
  rigsapp-cli service mouse set <setting> <value> [--onboard <n>]
                                        A setting only some mice have, as `service mouse` lists them
  rigsapp-cli service mouse name <name> | snapping on|off | sleep <s> <s>
                                        The profile's name (24 characters), angle snapping, and after how
                                        many seconds a wireless mouse saves power, then switches off
  rigsapp-cli service mouse mark|undo   Remember the profiles as they are now, or put them back as
                                        they were then (written a second later)
  rigsapp-cli service logitech [--on <n>]
                                        A Logitech device whatever its model (MX mouse, keyboard,
                                        headset…): its settings and buttons; --on: which, when several
  rigsapp-cli service logitech [--on <n>] set <setting> on|off|<number>|light off|light <RRGGBB>
                                        Change a setting: given back to the device when it comes back
  rigsapp-cli service logitech [--on <n>] button <number|wheel> [press|up|down|left|right] <action>|none
                                        What a button does while the service runs (pressed, or held while
                                        the mouse moves): the actions of `button set`, or pc <name>
  rigsapp-cli service logitech [--on <n>] button <number|wheel> own
                                        Its own work again
                                        On a gaming keyboard: G1 (M2-G1, M3-G1 after M2, M3), MR
  rigsapp-cli service logitech [--on <n>] light own|off|fixed <RRGGBB>|breathing <RRGGBB>|cycle|wave|ripple <RRGGBB>
                                        Its lights while the service runs; own: as it was
  rigsapp-cli service logitech [--on <n>] light keys <key,...> <RRGGBB>
                                        The colour of some keys, named as the list gives them
  rigsapp-cli service razer ...         The same for Razer devices (and lights reactive, starlight; actions
                                        hypershift, wheel-mode): the device does it all by itself, until
                                        it is turned off
  rigsapp-cli service razer [--on <n>] depth <key,...|all> <mm> [<rapid trigger mm>] | depth own
                                        How deep the keys of an analog keyboard act
  rigsapp-cli service corsair ...       The same for Corsair devices (depths too; actions dpi-up, dpi-down,
                                        dpi-cycle, dpi-shift): the service does it all while it runs
  rigsapp-cli service steelseries ...   The same for the mice and headsets of SteelSeries: the device does it
                                        all by itself, until it is turned off
  rigsapp-cli service hyperx ...        The same for HyperX devices: lights while the service runs
  rigsapp-cli service pads ...          The same for game controllers, the lights and triggers of a DualSense too
  rigsapp-cli service mice ...          The same for the mice of the small makers and ASUS, and its headsets:
                                        written in the mouse's memory, a backup first
  rigsapp-cli service keyboards ...     The same for the keyboards that keep their settings (depths and keys too)
  rigsapp-cli service lights            The same light on every device: what it is, and which follow
  rigsapp-cli service lights on|off     Show it; off: each gets its own light back
  rigsapp-cli service lights fixed <RRGGBB>|breathing <RRGGBB>|cycle|wave [<seconds>]
                                        The light they show (one round: 1 to 20 seconds)
  rigsapp-cli service lights look [<name>]
                                        A ready-made look on all of them; without a name: which there are
  rigsapp-cli service lights brightness <1-100> | follow <n> on|off
                                        How bright; whether device n of the list follows
  rigsapp-cli service lamps             The connected lamps (Philips Hue, Nanoleaf, Govee, Elgato), and what each shows
  rigsapp-cli service lamps search [philips|<address>], link|unlink <n>, follow on|off, scene <n>,
                                        leave <n> on|off
  rigsapp-cli service lamps <n>|all on|off|white <kelvin>|fixed <RRGGBB>|breathing <RRGGBB>|cycle|wave
                                        [<seconds>]|brightness <1-100>|effect <name>
  rigsapp-cli service case              The lights inside the PC (motherboard, coolers), and what each shows
  rigsapp-cli service case <n>|all own|off|fixed <RRGGBB>|breathing <RRGGBB>|cycle|wave [<seconds>]
                                        A light for one of them, or all; own: as without Rigsapp
  rigsapp-cli service case <n>|all brightness <1-100>
  rigsapp-cli service case registers    What the motherboard's lights hold (read only: before a first try)
  rigsapp-cli service case pins         A try, while a colour is set that does not show: give the lights their pins
                                        on the chip (older MSI boards), until `service case <n> own`
  rigsapp-cli service cooling           The fans, pumps and temperatures, and what each does (read only:
                                        to send when a cooler is badly read)
  rigsapp-cli service cooling set <unit>/<fan> own|quiet|balanced|fast|<20-100>
                                        How a fan or a pump turns while the service runs, numbered as in
                                        the list; own: as without Rigsapp
  rigsapp-cli service cooling mark|undo Remember what the fans do now, or put it back
  rigsapp-cli service decks             The key decks (Stream Deck and the like), and what is on them (read
                                        only: to send when a deck is badly handled)
  rigsapp-cli service decks <n> start|leave
                                        Rigsapp drives the deck, with a few keys ready; or leaves it alone
                                        again, and forgets its keys
  rigsapp-cli service decks <n> brightness <1-100> | page <n> | sleep on|off | undo
  rigsapp-cli service decks mark        Remember what is on them, for `undo`
  rigsapp-cli service keyboard          A keyboard's colours and brightness as the service shows them
                                        to the interface
  rigsapp-cli service keyboard set <keys> <RRGGBB> [--ram]
                                        Colour keys through the service: shown at once, stored in the
                                        keyboard a second later (backup first: one per keyboard and
                                        per run), and written to the active profile if it sets this
                                        keyboard; --ram: shown only, until `end-trial` or a replug
  rigsapp-cli service keyboard brightness <0-3> [--ram]
                                        The brightness, which Rigsapp remembers (the keyboard cannot)
  rigsapp-cli service keyboard effect <keys> <effect|none> [--ram]
                                        A ready-made effect (rainbow, spectrum...) on those keys
  rigsapp-cli service keyboard press <light|glow|row|ripple> <RRGGBB> [<ms>] | press none
                                        What a key press does. The keys are read only while it is on
  rigsapp-cli service keyboard away <minutes> <effect|off> | away none
                                        The lighting when nobody touches the PC any more
  rigsapp-cli service keyboard match league|counter-strike|dota|rocket-league on|off
                                        The match being played, on the keys
  rigsapp-cli service keyboard own-lighting
                                        A keyboard that stores no colours (Apex): its own lighting again
  rigsapp-cli service keyboard end-trial
                                        Drop what was tried with --ram
  rigsapp-cli service keyboard mark|undo
                                        Remember the colours and brightness as they are now, or put
                                        them back as they were then (stored a second later)
  rigsapp-cli service keyboard setup [--game <program.exe>]
                                        A magnetic keyboard with a screen (Apex Pro): its depths, its
                                        keys and its screen, every day or while a game is in front.
                                        Below, each command takes --game too
  rigsapp-cli service keyboard setup depth <keys> <mm> [rapid <mm>] [second <mm>] [shield]
                                        How deep keys act, 0.1 to 4 mm; Rapid Trigger; second action;
                                        shield: harder to press just after a key next to it
                                        (being tried: not known to work yet)
  rigsapp-cli service keyboard setup tap on|off | tap <key> <key> <mode 0-3>
                                        Rapid Tap, and its pairs of keys. Held together, 0: the last
                                        one pressed counts, 1: always the first, 2: always the
                                        second, 3: neither
  rigsapp-cli service keyboard setup screen <page>...
                                        The screen: clock, system, music, batteries, game, text:<words>
  rigsapp-cli service keyboard setup key <key> [fn|second] <action> [--game <program.exe>]
                                        What a key sends (fn: with Fn; second: pressed further): nothing |
                                        key <combination> | media <name> | click <1-5> | pc <name> | own
  rigsapp-cli service keyboard setup depth|keys|screen keyboard
                                        No longer set here: the keyboard's own (or every day's) again
  rigsapp-cli service keyboard setup add-game <program.exe> [<name>] | remove-game <program.exe>
                                    | connect-game <program.exe>
                                        Games with a setup of their own; connect-game has the game
                                        say what happens in it (writes a file in its folder).
                                        add-game alone: the programs in front lately
  rigsapp-cli service keyboard setup import <1-5> [--game <program.exe>]
                                        Do as this profile of the keyboard does (its memory is only read)
  rigsapp-cli service keyboard setup store <1-5> [<name>] [--game <program.exe>]
                                        Write the setup in a profile of the keyboard's own memory,
                                        after a backup: it then works without Rigsapp. What is
                                        not set here is written as profile 1 has it
  rigsapp-cli service keyboard setup restore-stored <1-5>
                                        That profile as it was before Rigsapp first wrote
";

/// Error returned when the words after a command make no sense: prints the usage.
fn usage_error() -> Box<dyn Error> {
    format!("invalid arguments\n\n{USAGE}").into()
}

/// Takes `--device <id>` out of the arguments, wherever it is.
fn take_device_option<'a>(args: &mut Vec<&'a str>) -> Result<Option<&'a str>, Box<dyn Error>> {
    let Some(index) = args.iter().position(|&word| word == "--device") else {
        return Ok(None);
    };
    if index + 1 >= args.len() {
        return Err("--device needs a value (see `rigsapp-cli list`)".into());
    }
    let id = args.remove(index + 1);
    args.remove(index);
    Ok(Some(id))
}

fn run(args: &[&str], device: Option<&str>) -> Option<CliResult> {
    let result = match args {
        ["catalog", rest @ ..] => info::catalog(rest),
        ["diagnostic", rest @ ..] => info::diagnostic(rest),
        ["adaptive", rest @ ..] => info::adaptive(rest),
        #[cfg(windows)]
        ["mixer", args @ ..] => info::mixer(args),
        #[cfg(windows)]
        ["sensors"] => info::sensors(),
        ["tuning", rest @ ..] => tuning::run(rest),
        ["cooling"] => info::cooling(),
        #[cfg(windows)]
        ["lights"] => info::lights(),
        #[cfg(windows)]
        ["lights", "openrgb"] => info::openrgb(),
        ["controllers", rest @ ..] => controllers::run(rest),
        ["inventory"] => info::inventory(),
        ["list"] => info::list(false),
        ["list", "--all"] => info::list(true),
        ["battery" | "batteries"] => battery::run(false),
        ["battery" | "batteries", "--report"] => battery::run(true),
        ["headset", rest @ ..] => headset::run(rest),
        ["info"] => with_device(device, Family::ALL, |opened| match opened {
            Opened::Hidpp(device) => info::info(device),
            Opened::CorsairNxp(keyboard) => keyboard::info(keyboard),
            Opened::CorsairLive(keyboard) => corsair_live::info(keyboard),
            Opened::Apex(keyboard) => apex::info(keyboard),
            Opened::Streak(keyboard) => fnatic::info(keyboard),
            Opened::Rongyuan(mouse) => rongyuan::info(mouse),
        }),
        ["features"] => with_hidpp(device, info::features),
        ["memory", rest @ ..] => with_device(device, Family::ALL, |opened| match opened {
            Opened::Hidpp(device) => memory::run(device, rest),
            Opened::CorsairNxp(keyboard) => keyboard::memory(keyboard, rest),
            Opened::CorsairLive(_) => {
                Err("Rigsapp only shows colours on this keyboard, and reads nothing it keeps".into())
            }
            Opened::Apex(keyboard) => apex::memory(keyboard, rest),
            Opened::Streak(keyboard) => fnatic::memory(keyboard, rest),
            Opened::Rongyuan(mouse) => rongyuan::memory(mouse, rest),
        }),
        ["profiles" | "profile", rest @ ..] => profiles::run(rest),
        ["dpi", rest @ ..] => with_hidpp(device, |device| dpi::run(device, rest)),
        ["rate", rest @ ..] => with_hidpp(device, |device| lighting::rate(device, rest)),
        ["friend-test"] => friend_test::run(None),
        ["friend-test", file] => friend_test::run(Some(file)),
        ["keyboard-report"] => fnatic::report(None),
        ["keyboard-report", file] => fnatic::report(Some(file)),
        ["keyboards"] => kept_keyboards::report(),
        ["keyboards", "backup"] => kept_keyboards::back_up(),
        ["keyboards", "restore", file] => kept_keyboards::restore(file, false),
        ["keyboards", "restore", file, "--yes"] => kept_keyboards::restore(file, true),
        ["mice"] => mice::report(false),
        ["pads"] => mice::report(true),
        ["mice" | "pads", "restore", file] => mice::restore(file, false),
        ["mice" | "pads", "restore", file, "--yes"] => mice::restore(file, true),
        ["mouse-report"] => rongyuan::report(None),
        ["mouse-report", file] => rongyuan::report(Some(file)),
        ["led", rest @ ..] => with_device(
            device,
            &[
                Family::Hidpp,
                Family::CorsairNxp,
                Family::CorsairLive,
                Family::Apex,
                Family::Streak,
            ],
            |opened| match opened {
                Opened::Hidpp(device) => lighting::led(device, rest),
                Opened::CorsairNxp(keyboard) => keyboard::led(keyboard, rest),
                Opened::CorsairLive(keyboard) => corsair_live::led(keyboard, rest),
                Opened::Apex(keyboard) => apex::led(keyboard, rest),
                Opened::Streak(keyboard) => fnatic::led(keyboard, rest),
                Opened::Rongyuan(_) => Err("the lighting of this mouse is not known".into()),
            },
        ),
        ["button" | "buttons", rest @ ..] => with_hidpp(device, |device| buttons::run(device, rest)),
        ["audio", rest @ ..] => audio::run(rest),
        ["service", rest @ ..] => service::run(rest, device),
        ["pointer", rest @ ..] => pointer::run(rest),
        ["webcam", rest @ ..] => webcam::run(rest),
        ["drivers", rest @ ..] => drivers::run(rest),
        [] | ["help" | "-h" | "--help"] => {
            print!("{USAGE}");
            Ok(())
        }
        _ => return None,
    };
    Some(result)
}

fn main() -> ExitCode {
    stop_quietly_when_nobody_reads();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match take_device_option(&mut args) {
        Ok(device) => match run(&args, device) {
            Some(result) => result,
            None => {
                eprint!("{USAGE}");
                return ExitCode::from(2);
            }
        },
        Err(error) => Err(error),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `rigsapp-cli … | head`: once the reader has what it wants, it closes the pipe, and the next
/// `println!` fails, which panics (it has no way to return the error). Nobody reads any more:
/// stop quietly, as a Unix program does on SIGPIPE, instead of printing a panic. A panic hook is
/// the function Rust calls first on any panic (like `std::set_terminate` in C++); the others
/// still go to the default one.
fn stop_quietly_when_nobody_reads() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| info.payload().downcast_ref::<&str>().copied())
            .unwrap_or_default();
        // ERROR_BROKEN_PIPE (109) or ERROR_NO_DATA (232): the reader closed its end. The rest of
        // the message is in the language of Windows, the error number is not.
        let pipe_closed = message.contains("(os error 109)") || message.contains("(os error 232)");
        if message.starts_with("failed printing to stdout") && pipe_closed {
            std::process::exit(0);
        }
        default_hook(info);
    }));
}
