# RigsApp guide

One light Windows app to set up your mouse, keyboard, headset, microphone, webcam, controllers, fans and lights, whatever their brand. For Windows 10 and 11, 64-bit.

## Getting started

Run the installer you got from someone you trust. You can choose the folder, starting with Windows and a desktop shortcut. RigsApp installs for your Windows account only, and no driver is added without your say-so. The first time, it offers the virtual microphone (VB-CABLE) your other apps need to hear your processed voice. You can skip it.

**Home** shows one device, big, and at the bottom every device that’s plugged in: click one to see it, then “Set up” to open its page. The other pages are the icons at the top. The background follows your PC’s clock; in **Settings**, you can keep it still, change its colors, make it plain or black, or use your wallpaper or a picture of your own.

Looking for a setting? Click the magnifier at the top of the window, or press Ctrl+F, and type a word.

RigsApp keeps working when you close the window. Its icon near the clock opens it again (left click) or gives you shortcuts (right click). In **Settings**, choose whether RigsApp starts with Windows, and its language.

Quit the maker's own app (G HUB, iCUE, SteelSeries GG…) before changing a device: two apps can't be in charge of the same one.

## Saving and undoing

There is no save button: every change is saved by itself. **Undo my changes** appears after a change, and puts the page back to how it was when you opened it. One exception: what a keyboard keeps in its own memory is saved there when you ask for it.

Some devices keep their settings in their own memory. When a device can report its settings, RigsApp makes a copy on your PC before the first change.

**Not tested yet**, next to a device's name, means nobody has checked that model with RigsApp so far. Point at it to learn more.

## Your voice

The **Microphone** page cleans your voice, then sends it to your other apps through [VB-CABLE](https://www.vb-cable.com), made by VB-Audio. It's donationware: every contribution is welcome.

1. If it's missing, click **Install the virtual microphone**, say yes to Windows, and restart the PC if asked.
2. Choose your microphone on the page.
3. In your voice app or game, choose **CABLE Output** as the microphone.

Pick one of the ready-made voices, or let RigsApp listen for 15 seconds and make one for you. You can listen to the result in your headset at any time.

The voice changer turns you into a squirrel, a monster, a robot… with one click. **My own voice** brings you back. RigsApp always starts with your own voice.

The **Soundboard** plays your own sounds into the microphone. Add a file, click to play it, or give it a shortcut.

## Your headset's sound

On the **Headset** page, or in the **Audio mixer** for wired headphones or speakers:

- **Equalizer**: more bass, clearer voices, or your own curve. Everything you hear arrives about 40 ms later: turn it off for fast games. You hear it in your headset. RigsApp uses a second output of the PC (a monitor, speakers) and keeps it silent meanwhile: if Windows shows it as muted, that’s normal. When you turn the equalizer off, everything goes back to how it was.
- **Surround sound**: movies and games made for several speakers sound all around you. Music and stereo games barely change. It does nothing while the equalizer is on.
- **Microphone**: hear your own voice, as loud as you like.

## Audio mixer

**Audio mixer** has one volume per app. Apps that are playing come first, and the rest are under **Other apps**. An app's sound can also be copied to a second output (Windows 11).

## Testing a device

On the page of your mouse, keyboard or controller, the **Test** button tells you whether the device has a problem.

- **Mouse**: click 20 times with each button. RigsApp spots a click that counts twice, the sign of a worn button. A real double-click, however fast, is never taken for a fault. Then move it quickly, to see how many times a second it answers.
- **Keyboard**: press each key, it turns green. When you’re done, **I pressed them all** shows the ones that didn’t answer. What you type goes nowhere and isn’t kept.
- **Controller**: push each stick all the way and let go, three times. RigsApp tells you if it doesn’t come back to the middle. If so, **Fix it for me** has that movement ignored, with just what this stick needs: in the controller if it has that setting, otherwise in your games through RigsApp. **Undo** puts it back.

The test itself changes nothing in the device.

## Controllers

At the top of the **Controllers** page, choose your controller. **In the controller** changes what it keeps itself, if it has such settings. **In my games** lets RigsApp turn it into the one your games expect:

1. Quit any other remapping app.
2. In **In my games**, turn on the switch at the top right.
3. In **My games see**, choose an Xbox controller, a PlayStation controller, or a keyboard and mouse. The first two need the [ViGEmBus](https://github.com/nefarius/ViGEmBus) driver.

To change a button, click it on the drawing, then choose what it does.

Who goes first when Steam is running?

| Choice | What happens |
|---|---|
| **Steam first** | RigsApp lets go while Steam is running, and takes over again once Steam has really closed. This is the default. |
| **Keep RigsApp active** | RigsApp never lets go. Steam may still read the controller too. |
| **Steam games only** | RigsApp lets go only while a Steam game is running. |

If a button counts twice, the game sees both your real controller and the virtual one: choose only one in the game.

Each game can have its own buttons. The right settings load when the game comes to the front.

## Webcam

The page shows only what your webcam can do. Webcams forget their settings when unplugged: RigsApp remembers them and puts them back.

A background blurs or replaces what's behind you, in every app, under your webcam's usual name. Windows asks for permission once, and RigsApp then tries the webcam for about 30 seconds. If no picture comes, everything goes back to how it was. **Restore the webcam** removes the effect at any time. Pictures never leave your PC.

## Lights

**Lights** has three parts. **My devices** gives all your devices the same light at once: click one to leave it out. **In my PC** sets the motherboard, the water cooler and the lit fans, one by one. **In my room** sets your connected lamps (Philips Hue, Nanoleaf, Govee), together or one by one, or gives them the same effect as your devices.

To link your lamps: **Add lamps**, then **Find my lamps**, and press the big round button of your Hue Bridge when the page asks. The Hue app on your phone keeps working.

Some keyboard effects follow your key presses, the PC's sound or the screen. RigsApp only reads them while such an effect is showing, and keeps nothing. If a game's anti-cheat objects, choose an effect that doesn't react to keys.

On a keyboard that has the effects, you can also put a photo, a GIF or a video on the keys: the keyboard's page, **Lighting**, **Or a photo, a GIF or a video**. Each key is one large point of the picture, so simple shapes and bold colors look best. RigsApp plays 12 seconds of a GIF or a video at most, over and over.

In your keyboard's lighting, **My games** shows your matches on the keys. You choose game by game, and your own lighting comes back as soon as the match ends.

- **League of Legends**: your health, your mana, your spells, who's alive, the dragon and Baron. The game doesn't give cooldowns, so they aren't there.
- **Counter-Strike 2**: your health, your armor, your magazine, your grenades, the planted bomb.
- **Dota 2**: your health, your mana, your spells and items as they come back, day and night. You also need to add `-gamestateintegration` to its launch options in Steam.
- **Rocket League**: your boost, the goals, the time left.
- **Fortnite, Warzone, Apex Legends**: your health, and your shield or plates. **Overwatch**: your health, armor and shields included. **Minecraft**: your hearts, your hunger, your experience.

Those last five games tell other apps nothing: RigsApp reads your health on your screen, without changing anything in the game. No game maker has approved it though, so it's your call. If nothing lights up, set the game to borderless window.

For Counter-Strike 2, Dota 2 and Rocket League, restart the game once after turning it on here. If your keyboard has a screen, add the match page to it.

## Fans

**Fans** appears when a compatible water cooler or fan hub is plugged in. For fans on the motherboard or an NVIDIA card, start from the **Hardware** page: Windows asks for permission once, and motherboard fans need a small extra driver. If you play Valorant or on FACEIT, choose the graphics card only: their anti-cheat may refuse that driver. You can remove it all from the same place.

If something gets dangerously hot, the fans RigsApp controls go to full speed whatever you chose.

## Batteries

The **Battery** section of a mouse, a headset or another wireless device tells how long it has left and when to charge it, and shows its last seven days. RigsApp learns this from a few hours of use. After about three months, it also tells you if the battery is wearing out. These readings stay on your PC.

## Profiles and sharing

A profile changes several devices at once: mouse, keyboard, voice, Windows pointer. It can switch on by itself with the games you choose.

**Send my settings** makes a small file for a friend. When you receive one, RigsApp shows what's inside and you choose what to take. It can all be undone.

## Drivers

**Windows driver**, on each device's page, shows the driver in use and can look for a newer one in Windows Update. It never updates firmware.

## Updates and your data

In **Settings**, **Check now** looks for a new version. RigsApp also looks for updates by itself, a few times a day, and offers them on the home page: nothing is installed until you click. To stop it from looking, turn off **Look for updates**. After an update, a small window tells you what changed. If a new version doesn't start, the old one comes back by itself, and you can also go back to the previous version.

**Copies** keeps your settings every week and before each update: you can put a copy back if something got lost. **Health** shows what RigsApp uses and what's running.

**Create report** writes a file that helps when a device isn't recognized. It holds no names, serial numbers or sound. You decide who gets it.

Your settings are in `%APPDATA%\Rigsapp`, and the copies of your devices in `%LOCALAPPDATA%\Rigsapp`. Uninstalling RigsApp keeps both, unless you ask to erase them.

The Steam controller engine is adapted from [SteamlessController](https://github.com/ddeverill/SteamlessController). Licenses and credits are in `NOTICES.txt`, next to the app. Interface made with [Slint](https://slint.dev/).
