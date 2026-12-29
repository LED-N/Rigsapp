# License text sources

The Windows notice generator uses these copies when the package in the Cargo registry has no bundled license file. The Slint Royalty-free 2.0 text comes from the exact Slint package selected by `Cargo.lock`.

| Local file | Source |
|---|---|
| `rspolib.txt` | [rspolib 0.1.2, commit 8170d99](https://raw.githubusercontent.com/mondeja/rspolib/8170d99ebad29d894712ccb3dc6d0be2198d3055/LICENSE) |
| `taffy.txt` | [taffy 0.15.1, commit 0064bd5](https://raw.githubusercontent.com/DioxusLabs/taffy/0064bd54cbe38bf1d8bcd6ec6ab0704d45fb048a/LICENSE) |
| `boost.txt` | [Boost Software License 1.0](https://www.boost.org/LICENSE_1_0.txt) |
| `apache.txt` | [Apache License 2.0](https://www.apache.org/licenses/LICENSE-2.0.txt) |

After changing dependencies, run `scripts/release.ps1` and review the generated `NOTICES.txt` before publishing. Exceptions for particular MIT packages in `scripts/notices.js` are version-specific.
