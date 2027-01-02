# PawnIO

The motherboard's fans can only be turned from inside Windows. [PawnIO](https://pawnio.eu), by namazso, is a signed driver made for this: it only runs small scripts signed by its author, each limited to one kind of hardware. Rigsapp's fan helper (`crates/rigsapp-fans`) uses four of them, unchanged, from [PawnIO.Modules](https://github.com/namazso/PawnIO.Modules):

| File | For | SHA-256 |
|---|---|---|
| `LpcIO.bin` | the motherboard's fan chip | `b3896a1cab0d808fca31fe2ebcae045d59dac690da87b17c858bb8da357eb45e` |
| `IntelMSR.bin` | the temperature of an Intel processor | `ed41a0d0de082f4668a9caccb9681ebbad97a8ed3452c41918dda1eb454b77a9` |
| `SmbusI801.bin` | the lights of one MSI motherboard and the memory's thermometers, on the small bus (SMBus) of Intel's chipsets | `76b082a144027244fe7bbf3ca0e987e7dfa279aa87e0ccc2a6a918e10e2038e1` |
| `AMDFamily17.bin` | the temperature of an AMD Ryzen processor | `099dc01d6db97ea997fec4a461e191cc64b9d7ce47c9d2153c451c56c2adcf50` |

The memory's own chips are on that small bus too. Rigsapp only ever writes to the lights' chip of the MSI Z370 GAMING PRO CARBON, at the address 0x29 (`crates/rigsapp-fans/src/smbus_light.rs`). The memory is only read, for its temperature (`crates/rigsapp-fans/src/memory.rs`).

`rigsapp-setup.exe` also embeds the driver's official setup, version 2.2.0, unchanged. It is not versioned: `scripts/pawnio.ps1` downloads it from [its releases](https://github.com/namazso/PawnIO.Setup/releases) and checks its SHA-256 against `crates/rigsapp-release/src/pawnio.sha256`. `scripts/release.ps1` runs it. A build without it works, and cannot turn the motherboard's fans.

It is installed only when the user turns on "the motherboard's fans" on the Fans page, after Windows' prompt, and removed with it unless another program had installed it.

## Licences

- The scripts: LGPL 2.1 (`LICENSE-modules.txt`). Source: https://github.com/namazso/PawnIO.Modules
- The driver: GPL 2 or later, with an exception for programs that only talk to it through device IO control, as Rigsapp does (`LICENSE-driver.txt`). Source: https://github.com/namazso/PawnIO
- Both texts and these links are in the `NOTICES.txt` shipped with Rigsapp.
