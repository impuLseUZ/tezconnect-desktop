# Third-party notices

Tez Connect includes the following third-party components that are not Rust crates or npm packages
(those are listed with their licenses in `src-tauri/Cargo.lock` and `package-lock.json`).

## Fonts

| Font | Files | License | Source |
|---|---|---|---|
| Inter | `src/assets/fonts/inter-latin-wght.woff2`, `inter-latin-ext-wght.woff2` | SIL Open Font License 1.1 — [OFL-Inter.txt](src/assets/fonts/OFL-Inter.txt) | https://github.com/rsms/inter |
| Medeo Sans | `src/assets/fonts/medeo-sans-variable.woff2`, `medeo-sans-variable-italic.woff2` | SIL Open Font License 1.1 — [OFL-MedeoSans.txt](src/assets/fonts/OFL-MedeoSans.txt) | https://github.com/DNFDEVS/medeo-font |

The font files are unmodified copies of the published web fonts. Under the OFL they may be used, embedded and
redistributed with the application; they are not sold on their own, and any modified version must not use the
Reserved Font Names.

## OpenH264 (Linux builds)

The Linux builds contain [OpenH264](https://github.com/cisco/openh264), compiled from its source by the
`openh264-sys2` crate, under the BSD 2-Clause License:

```
Copyright (c) 2013, Cisco Systems
All rights reserved.

Redistribution and use in source and binary forms, with or without modification,
are permitted provided that the following conditions are met:

* Redistributions of source code must retain the above copyright notice, this
  list of conditions and the following disclaimer.

* Redistributions in binary form must reproduce the above copyright notice, this
  list of conditions and the following disclaimer in the documentation and/or
  other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR
ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
(INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON
ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```
