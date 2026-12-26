# Notices

Scythe is licensed under the GNU General Public License, version 3 only (GPL-3.0-only). The full text is in [LICENSE](LICENSE).

Copyright (C) 2026 oiupoyt

This program is free software: you can redistribute it and/or modify it under the terms of the GNU General Public License as published by the Free Software Foundation, version 3.

This program is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License for more details.

## Third-party material

| Path | From | Licence |
|---|---|---|
| `assets/images/` | [gpu-screen-recorder-ui](https://git.dec05eba.com/gpu-screen-recorder-ui/) by dec05eba | GPL-3.0-only |
| `assets/images/ps4_*.png` | [Free Input Prompts](https://juliocacko.itch.io/free-input-prompts) by Julio Cacko, via gpu-screen-recorder-ui | CC0 1.0 |
| `assets/gsr-notify/` | [gpu-screen-recorder-notification](https://git.dec05eba.com/gpu-screen-recorder-notification/) by dec05eba, binary build; the source is at that address | GPL-3.0-only |
| `assets/fonts/` | [Adwaita Fonts](https://gitlab.gnome.org/GNOME/adwaita-fonts), based on Inter and Iosevka | SIL Open Font License 1.1, see [assets/fonts/LICENSE](assets/fonts/LICENSE) |

The overlay's X11 window (`src/overlay/shell/x11.rs`) follows how gpu-screen-recorder-ui shows its overlay on X11 and XWayland: the compositor hints it sets, giving up the grabs before the window goes, and a fullscreen window when XWayland cannot grab. It is written anew; no code is copied.

The Windows packages include FFmpeg and its dependencies as built by MSYS2. Their licences travel with those projects' own distributions.

The Linux packages have these inside the program. [`packaging/linux/deps.sh`](packaging/linux/deps.sh) builds them and names the exact version or commit of the first four; the other two come from Ubuntu 22.04.

| Library | From | Licence |
|---|---|---|
| FFmpeg | [ffmpeg.org](https://ffmpeg.org/), built with `--enable-gpl --enable-version3` | GPL-3.0-or-later |
| x264 | [videolan.org](https://www.videolan.org/developers/x264.html) | GPL-2.0-or-later |
| dav1d | [videolan.org](https://code.videolan.org/videolan/dav1d) | BSD-2-Clause |
| nv-codec-headers | [FFmpeg/nv-codec-headers](https://github.com/FFmpeg/nv-codec-headers) | MIT |
| Opus | [opus-codec.org](https://opus-codec.org/) | BSD-3-Clause |
| OpenSSL | [openssl.org](https://www.openssl.org/) | Apache-2.0 |
