# VB-CABLE package

`rigsapp-setup.exe` embeds the official VB-CABLE package, unchanged, so that users never have to fetch it themselves. The archive is not versioned: `scripts/vb-cable.ps1` downloads it here from VB-Audio and checks its SHA-256 against `crates/rigsapp-release/src/vb-cable.sha256`. `scripts/release.ps1` runs it. A development build without the archive works, its setup simply has no VB-CABLE to install.

VB-Audio allows distributing the **VB-CABLE package as is** with another application ([licensing terms](https://vb-audio.com/Services/licensing.htm)), on conditions that Rigsapp must keep meeting:

- the user can see that VB-CABLE comes from VB-Audio, with its origin (www.vb-cable.com) and the sentence "VB-CABLE is a donationware, all participations are welcome";
- the package is not modified, and VB-CABLE A+B or C+D are never included;
- the licensing page, which the package's `readme.txt` refers to, allows embedding VB-CABLE in an installer; that `readme.txt` (2024) still asks for the author's agreement. Ask VB-Audio before a public release;
- a deployment in a company or institution needs licenses bought from VB-Audio.
