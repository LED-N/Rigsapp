# Contributing to RigsApp

[Français](CONTRIBUTING.fr.md)

## Try a device

Most models were never tried on a real one, so this helps the most. Quit the maker's app, change one setting, check that the device does it, then unplug it and plug it back in. In an issue, say which model you have, what you changed and what happened. **Settings → Create report** writes a file with the technical details, without your name or any serial number.

## Tools

On 64-bit Windows: **Git**, **stable Rust for MSVC x64** (1.95 or later, for the Slint interface), the **Visual Studio C++20** tools and the **Windows SDK** with C++/WinRT and `rc.exe`. Node.js is only used to write the license notices of a release.

To look at the interface, the demo mode is enough. It doesn't start the service and touches no device:

```powershell
cargo run --locked -p rigsapp-gui -- --demo
```

## Build and test

From the root of the repository:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\vb-cable.ps1    # once: the virtual microphone to embed
powershell -ExecutionPolicy Bypass -File scripts\pawnio.ps1      # once: the motherboard fan driver to embed
cargo build --release --locked -p rigsapp-camera -p rigsapp-fans # before the rest, which embeds them
cargo build --release --workspace --locked
powershell -ExecutionPolicy Bypass -File scripts\test.ps1
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

Use programs from the same build together: window, service, controller engine and command line. Restarting the service cuts the processed microphone for a moment.

## Where things are

| Part | Folder |
| :--- | :--- |
| Window | [rigsapp-gui](crates/rigsapp-gui) |
| Command line | [rigsapp-cli](crates/rigsapp-cli) |
| Background service, and how it talks to the window | [rigsapp-service](crates/rigsapp-service), [rigsapp-ipc](crates/rigsapp-ipc) |
| Device protocols | [rigsapp-hid](crates/rigsapp-hid) |
| What each device can do | [rigsapp-devices](crates/rigsapp-devices), and one file per device in [devices](devices) |
| Device drawings | [rigsapp-gui/drawings](crates/rigsapp-gui/drawings/README.md) |
| Voice and sound | [rigsapp-audio](crates/rigsapp-audio) |
| Webcam | [rigsapp-camera](crates/rigsapp-camera), [rigsapp-backdrop](crates/rigsapp-backdrop) |
| Controllers | [rigsapp-controllers](crates/rigsapp-controllers) |
| Fans | [rigsapp-fans](crates/rigsapp-fans) |
| Settings, profiles, installing and updating | [rigsapp-core](crates/rigsapp-core), [rigsapp-release](crates/rigsapp-release) |


## Propose a change

Start a branch from the latest `main`, run the tests, then open a [pull request](https://github.com/LED-N/Rigsapp/compare). Say what you tried in the demo mode and what you tried on a real device, and add a picture if the interface changed. Code, comments and commit messages are in English. Every text of the window exists in English and French.

<details>
<summary><strong>Take the README's pictures again</strong></summary>
<br>

This test goes through the pages with the demo devices, without opening a window:

```powershell
$env:RIGSAPP_SNAPSHOTS = 'pages'; $env:RIGSAPP_SCALE = '2'; $env:RIGSAPP_LANG = 'en'
try { cargo test -p rigsapp-gui --locked preview:: -- --test-threads=1 }
finally { Remove-Item Env:RIGSAPP_SNAPSHOTS, Env:RIGSAPP_SCALE, Env:RIGSAPP_LANG }
```

The pictures go to `target/preview/`. The ones in the README are in [docs/apercu](docs/apercu), one folder per language.

</details>
