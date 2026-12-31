# VT3 Gen2 Hub

Native desktop configurator for Rapoo VT-series gaming mice — **82 models auto-detected** (VT0–VT9S family; fully verified: VT3 Gen-2 True 8K Wireless) plus the **Rapoo P5 PLUS / P6 PLUS RGB charging dock** — without official drivers, directly over HID (A-HUB protocol). Runs as a Windows or Linux desktop app (Tauri 2 + Rust) or entirely in the browser (WebHID).

## Highlights

- **Multi-model support** — one app, 82 Rapoo mice (VT0–VT9S, all generations): automatic detection by USB PID. The VT3 Gen-2 is fully verified; the other models work read-safe, writes behind an expert-mode confirmation
- **True 8K wireless** — up to 8000 Hz polling rate and 26,000 DPI (PAW3398 sensor), no official driver needed
- **Runs in the browser** — full Windows/Linux desktop app or straight in Chrome/Edge via WebHID, same UI
- **Auto-profile switching** — detects the foreground app/game (incl. Steam) and switches to the matching profile, then back when the game ends
- **Themes per profile** — the whole app restyles with the active profile: ship a dark default, a tactical PUBG and a neon synthwave look (or add your own), assigned per profile and applied automatically on every profile switch (incl. the on-screen profile overlay)
- **Deep button mapping** — 15 slots per profile: keys, combos, media, DPI and wheel actions
- **RGB charging-dock control** — 6 lighting effects, colors, brightness and speed for the P5 PLUS / P6 PLUS dock
- **Live device status** — battery, 2.4G link, RSSI, active profile and DPI refresh every ~3 s
- **Tinkerer-friendly** — EEPROM backup/restore, raw register access, DPI/LOD/motion-sync editor

## Screenshots

All shots taken in demo mode (no hardware required); serial numbers are pixelated.

### App views

![Dashboard — device overview, battery tracking, quick settings](docs/screenshots/dashboard.png)
*Dashboard — device overview, battery tracking, quick settings*

![Performance — polling & scan rate, sensor presets, lift-off distance, debounce](docs/screenshots/performance.png)
*Performance — polling & scan rate, sensor presets, lift-off distance, debounce*

![DPI Stages — 7-stage editor with chart](docs/screenshots/dpi-stages.png)
*DPI Stages — 7-stage editor with chart*

![Buttons — per-profile mapping, combo editor, global macro slots](docs/screenshots/buttons.png)
*Buttons — per-profile mapping (10 slots), combo editor, 12 global macro slots*

![RGB Light — charging dock effects, brightness, speed, color](docs/screenshots/rgb-light.png)
*RGB Light — charging dock (P5 Plus): effects, brightness, speed, color*

![Profiles — 8 on-device profiles and per-profile theme selection](docs/screenshots/profiles.png)
*Profiles — 8 on-device profiles with per-profile theme selection*

![Advanced — EEPROM backup/restore and raw register access](docs/screenshots/advanced.png)
*Advanced — EEPROM backup/restore and raw register access*

### Multi-model support & OSD

![Unverified model (VT9 MAX): reads unrestricted, writes gated behind expert mode](docs/screenshots/model-banner.png)
*Unverified model (VT9 MAX): reads are unrestricted, writes ask for expert-mode confirmation*

![Profile OSD overlay — default theme](docs/screenshots/osd-default.png)
![Profile OSD overlay — PUBG theme](docs/screenshots/osd-pubg.png)
*Profile OSD — the on-screen overlay on every profile switch (default + PUBG theme)*

### Themes (6 palettes)

![PUBG theme](docs/screenshots/theme-pubg.png)
![Matrix theme](docs/screenshots/theme-matrix.png)
![Solarized theme](docs/screenshots/theme-solarized.png)
*Theme examples: PUBG, Matrix, Solarized — six palettes total, per profile*

## License

GPL-3.0-only — see [LICENSE](LICENSE). Anyone may use, modify and distribute the app; anyone publishing derivative versions must release the source code under the same license.

Copyright (c) 2026 zizyfuzz

## Supported Hardware

The app carries a device registry ([`device-models.json`](device-models.json), extracted from the official AHUB 2.0 driver) and detects the connected mouse automatically by its USB PID. **87 models in the registry, 82 supported** (80 × nRF54L + 2 × LM20RT rapid-trigger).

### Verified — full support, all writes unrestricted

| Device | VID:PID | Support |
|---|---|---|
| Rapoo VT3 Gen 2 mouse (wired) | `24AE:1412` | Full: all settings, profiles, button mapping, live status |
| Rapoo VT3 Gen 2 (2.4G receiver) | `24AE:4612` | Same as above (receiver in USB port) |
| Rapoo **P5 PLUS** charging dock | `24AE:4827` | RGB control: 6 effects, brightness, speed, colors, gradient, on/off |
| Rapoo **P6 PLUS** charging dock | `24AE:4825` | Same as P5 PLUS |

### Supported — 81 more mice (reads unrestricted, writes need expert-mode confirmation)

These share the VT3's protocol family (same register map expected), but their layout was not verified on real hardware yet — so every write asks for an explicit confirmation (expert mode, session-scoped) and an "unverified model" banner is shown. Reads (status, DPI, profiles, button map, macros, battery) work without restrictions. Every model and its PIDs: [`device-models.json`](device-models.json).

- **VT0 / VT1 / VT2 / VT3-S / VT4 / VT6 / VT7 / VT7-S / VT8 / VT9 / VT9-S** — every generation and variant: MAX, MAX MASTER, PRO, Air MAX, V2, GEN-3, S-series, plus VT2K MAX
- **VT2 RT V2 / VT2 RT MASTER V2** — rapid-trigger models (LM20RT driver)
- **ESM612 / ESM622 / ESM652 / ESM672** — café/office line (ACE, MAX, PRO variants)

### Known, but not supported (different protocol family)

- **VT1 SE / VT7 SE** — CH584 MCU, configuration interface on usage 15 (not 2)
- **MT560 / MT770L** — Telink TL8273, output report `0xBA` (like the docks)
- **VT2 ULTRA V2** — Telink TL3228C

**Further not supported:**

- **Regular P5 charging dock** (without PLUS): has no USB interface for RGB control — the RGB mode is only switched via the button on the dock (4 modes). Cable/passthrough port still work normally.
- **RGB on the mice**: none of the supported mice has lighting (verified against the official driver manifests — no VT manifest carries a lighting capability; the only light feature is the low-battery LED).
- **Rapoo keyboards**: not implemented (the registry covers mice only).

## Features

**Mouse (82 supported models — feature set verified on the VT3 Gen 2):**

- Device detection with **model auto-detection** (USB PID → registry), firmware info, live status (battery, 2.4G link, RSSI, active profile, DPI — status report ~3 s)
- Unverified models: "unverified model" banner + writes gated behind an expert-mode confirmation (reads unrestricted)
- Polling rate (125 Hz – 8K), key scan rate, sensor performance presets
- DPI editor (7 levels, up to 26000 DPI / PAW3398), LOD, motion sync, debounce, sleep, angle snapping, ripple correction, glass tracking, RF strategy
- 8 profiles, renameable (16 characters), host-side profile switching (pointer register `0x010C`, bank `0x01`)
- Button mapping: 15 slots per profile — single keys, key combinations, mouse, media, DPI and wheel actions
- **Auto-profile switch**: foreground process → profile (with Steam player detection, "only for mapped programs", "switch back after game ends")
- EEPROM backup/restore and raw register access (debug)

**Charging dock (P5 PLUS / P6 PLUS):**

- 6 lighting effects: spectrum cycle, magic color, sparkles, solid breathing, solid constant, gradient (2 colors over LED 1–16)
- Brightness and speed, color picker, light on/off, firmware display
- Protocol: Telink_Base (output report `0xBA`, feature report `0x08`) — extracted from the official Rapoo A-HUB web driver

**App:**

- Tray icon with quick menu, autostart option (starts in the background, tray only), closing the window = minimize to tray
- **Themes**: six palettes — default (dark carbon/cyan), PUBG (tactical amber), synthwave (neon pink), matrix (code-rain green), retro LCD (1989 handheld) and solarized (warm light); each of the 8 profiles can carry its own theme, and the app + profile overlay restyle automatically whenever the active profile changes (mouse button, auto-switch or app). Assignments persist per machine (`theme.json` in desktop mode, localStorage in browser mode); new themes are pure frontend additions (registry in `src/themes.js`, palette in `src/style.css`)
- Automatic updates from GitHub Releases: silent check at startup + manual "Check for updates" (Advanced view), signature-verified in-app install
- Desktop mode (Tauri) and browser mode (WebHID, Chrome/Edge) with the same UI

## Build from source (MSI + EXE)

### Prerequisites

- Windows 10/11 (x64)
- [Node.js](https://nodejs.org) 18+ (incl. npm)
- [Rust](https://rustup.rs) (stable) + MSVC Build Tools (Visual Studio Build Tools with "C++ desktop development")
- Internet access on the first build (Tauri downloads the WiX/NSIS bundle tools automatically)

### Build

```bash
# 1. Install dependencies
npm install

# 2. Release build (frontend + Rust + installer)
npm run tauri build
```

`beforeBuildCommand` builds the frontend automatically (`npm run build` → `dist/`), which is embedded into the EXE/installer.

### Output

| Artifact | Path |
|---|---|
| Portable EXE | `src-tauri/target/release/open-ahub.exe` |
| MSI installer | `src-tauri/target/release/bundle/msi/open-ahub_<version>_x64_en-US.msi` |
| NSIS setup | `src-tauri/target/release/bundle/nsis/open-ahub_<version>_x64-setup.exe` |

Tips:

- Close running app instances before building (otherwise EXE lock → `os error 32`).
- The release EXE runs standalone — the frontend is embedded, no dev server needed.

## Build from source (Linux)

### Prerequisites

- Linux x64 with GTK 3 + WebKitGTK 4.1 (Fedora: `sudo dnf install webkit2gtk4.1-devel gtk3-devel libsoup3-devel`; Debian/Ubuntu: `libwebkit2gtk-4.1-dev build-essential libgtk-3-dev libsoup-3.0-dev libudev-dev`; Arch: `webkit2gtk-4.1` etc.)
- [Node.js](https://nodejs.org) 18+ and [Rust](https://rustup.rs) (stable)

### Device access (udev rule)

`/dev/hidraw*` is root-only on most distros — the app needs a udev rule for
VID 24AE to talk to the mouse as a normal user.

The **.deb and .rpm packages handle this automatically**: the rule ships in
`/lib/udev/rules.d/99-open-ahub.rules` and the post-install scripts run
`udevadm control --reload-rules` + `udevadm trigger` — a connected mouse works
right after `dpkg -i` / `rpm -i`, no replug needed. Uninstalling reloads the
rules again, restoring the default root-only access.

For **AppImage or source builds**, install the bundled rule manually:

```bash
sudo cp scripts/udev/99-open-ahub.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=hidraw   # or unplug/replug the mouse
```

### Build

```bash
npm install

# Development (hot reload):
npm run tauri dev

# Release bundles (RPM + DEB + AppImage):
npm run build:linux
```

The Windows bundle targets (`msi`/`nsis` in `tauri.conf.json`) stay untouched —
`build:linux` overrides them with `--bundles rpm,deb,appimage` on the command
line. The `.deb` and AppImage bundles are produced by Tauri's own bundler and
build on **any** distribution — no Debian/Ubuntu system or tooling required.

### Linux notes

- Scroll/pointer speed panels are hidden: they are Windows system settings
  with no portable equivalent.
- On Wayland sessions the app routes itself through XWayland automatically:
  compositers own toplevel placement there, so window positioning (the
  profile OSD's top-right corner) and always-on-top only work under XWayland.
  Force native Wayland with `GDK_BACKEND=wayland` (the OSD then lands
  centered).
- Auto-profile switching has no Linux foreground-app detection yet (the
  Steam scanner finds native installs, but the switch trigger is a no-op).
- The tray icon needs the AppIndicator extension on GNOME.
- `build:linux` produces updater artifacts (signatures for the in-app
  updater), which requires the minisign key (`~/.tauri/open-ahub.key`, see
  below) — or disable `createUpdaterArtifacts` in `tauri.conf.json` for local
  test builds.
- App auto-update: Tauri's in-app updater supports **AppImage** on Linux (it
  replaces the AppImage in place), so run the AppImage build for automatic
  updates; RPM/DEB installs update via the system package manager instead.
  `scripts/release.mjs` builds and publishes the Linux bundles too — see
  [Releases](#releases--auto-update) for the cross-platform flow.

## Releases & auto-update

The app checks GitHub Releases for a newer version at startup and via **Advanced → App Update** (manual). Updates are downloaded signature-verified (minisign). On Windows the NSIS installer applies the update and restarts the app; on Linux the in-app updater replaces the **AppImage** in place (RPM/DEB installs update via the system package manager instead).

**Bundles are host-OS specific.** Tauri cannot cross-build installers: the Windows release (`.msi`/`.nsis`/portable `.exe`) is built on Windows, the Linux release (`.rpm`/`.deb`/`.AppImage`) on Linux. You do **not** have to maintain two separate releases, though — `scripts/release.mjs` links into the *same* GitHub release: run it once per OS for the same version and it fetches the already-published `latest.json`, merges its own platform entry in, and re-uploads. One release then serves both platforms (the updater reads a single manifest with a `platforms` entry per OS).

**Signing key** (one-time, keep it safe — without it no update can ever be signed again):

```bash
npx tauri signer generate --ci -w ~/.tauri/open-ahub.key
```

The private key lives outside the repo (`~/.tauri/open-ahub.key`, override with `TAURI_KEY_FILE`); only the public key is embedded in `tauri.conf.json`. **Back it up.** If you ever rotate the key, update the embedded `pubkey` in `tauri.conf.json` too — existing installs verify updates against the key that was embedded when they were installed.

**Releasing** — bump the version in `package.json`, `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`, commit, then run on **each** platform you want to ship:

```bash
npm run release            # build (signed) + latest.json + git tag/push + GitHub release
```

The first run creates the tag and the release; later runs (other OS, same version) detect the existing tag/release and merge into it. The script needs GitHub auth for the release upload: a logged-in `gh` CLI or `GITHUB_TOKEN` in the environment; without either it prints manual upload instructions. `latest.json` must always be uploaded as a release asset — the updater endpoint is `releases/latest/download/latest.json`. Flags: `--no-build`, `--no-tag`, `--no-publish`, `--notes "..."`.

## Development

```bash
npm install
npm run tauri dev        # Desktop app with hot reload
```

Browser mode (without Rust toolchain, WebHID in Chrome/Edge):

```bash
npm run dev              # http://localhost:1420
```

There the app automatically detects browser mode and uses the WebHID API (device permission when clicking "Connect"). The "Demo" button shows the UI without hardware. Port 1420 belongs to the Vite dev server for this mode only — the packaged app embeds the frontend and opens no network port.

## Protocol (summary)

**Mouse (A-HUB / `VT_nrf54L`):** output report `0x06` (33 B), feature report `0x08`; EEPROM commands `0xA4` (read) / `0xA5` (write), connection byte `0xA5` (2.4G) / `0xFF` (wired); profile base `0x0600 + profile * 0x0400`; profile pointer `0x010C` (bank `0x01`).

**Dock (Telink_Base):** output report `0xBA` with `[opcode, args…]`, response as feature report `0x08` (ACK polling). Important opcodes: `0xC0`/`0xC1` set/read effect, `0xC2`/`0xC3` current effect, `0xC4`/`0xC5` gradient (LED 0–15), `0xD0` light on/off, `0xA1` firmware.

Reference: [Thirt927/rapoo-vt3s-autoswitch — docs/PROTOCOL.md](https://github.com/Thirt927/rapoo-vt3s-autoswitch/blob/main/docs/PROTOCOL.md)

## Status

⚠️ **Alpha** — write support is experimental. Create a backup before every write.

Multi-model support is staged: only the **VT3 Gen-2 is hardware-verified**. The other 81 supported models share its protocol family (same register map expected), but their writes are gated behind an expert-mode confirmation until verified on real hardware — read-only probe dumps from owners can flip a model to `verified` in `device-models.json`.

The dock RGB control follows the official driver protocol but has not yet been verified on real P5 PLUS/P6 PLUS hardware (the regular P5 has no USB interface). If something doesn't respond: compare the protocol bytes in `src-tauri/src/dock.rs`.