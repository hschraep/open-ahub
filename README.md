# VT3 Gen2 Hub

Native Desktop-Konfigurator für die **Rapoo VT3 Gen-2 (True 8K Wireless)** Maus und das **Rapoo P5 PLUS / P6 PLUS RGB-Ladedock** — ohne offiziellen Treiber, direkt über HID (A-HUB-Protokoll). Läuft als Windows-Desktop-App (Tauri 2 + Rust) und alternativ komplett im Browser (WebHID).

## Lizenz

GPL-3.0-only — siehe [LICENSE](LICENSE). Jeder darf die App nutzen, modifyieren und weitergeben; wer abgeleitete Versionen veröffentlicht, muss den Quellcode unter derselben Lizenz offenlegen.

Copyright (c) 2026 zizyfuzz

## Unterstützte Hardware

| Gerät | VID:PID | Unterstützung |
|---|---|---|
| Rapoo VT3 Gen 2 Maus (wired) | `24AE:1412` | Vollständig: alle Einstellungen, Profile, Button-Mapping, Live-Status |
| Rapoo VT3 Gen 2 (2.4G-Empfänger) | `24AE:4612` | Wie oben (Empfänger im USB-Port) |
| Rapoo **P5 PLUS** Ladedock | `24AE:4827` | RGB-Steuerung: 6 Effekte, Helligkeit, Speed, Farben, Verlauf, An/Aus |
| Rapoo **P6 PLUS** Ladedock | `24AE:4825` | Wie P5 PLUS |

**Nicht unterstützt:**

- **Normales P5 Ladedock** (ohne PLUS): hat kein USB-Interface für RGB-Steuerung — der RGB-Modus wird nur per Button am Dock gewechselt (4 Modi). Kabel/Passthrough-Port funktionieren weiterhin normal.
- **RGB an der Maus selbst**: die VT3 Gen 2 hat keine Beleuchtung (verifiziert am offiziellen Treiber-Manifest; einzige Licht-Feature ist die Low-Battery-LED).
- Weitere Rapoo-Mäuse/Tastaturen: nur die VT3 Gen 2 ist implementiert.

## Features

**Maus (VT3 Gen 2):**

- Geräteerkennung, Firmware-Info, Live-Status (Akku, 2.4G-Link, RSSI, aktives Profil, DPI — Status-Report ~3 s)
- Polling Rate (125 Hz – 8K), Key Scan Rate, Sensor-Performance-Presets
- DPI-Editor (7 Stufen, bis 26000 DPI / PAW3398), LOD, Motion Sync, Debounce, Sleep, Angle Snapping, Ripple Correction, Glass Tracking, RF-Strategie
- 8 Profile, benennbar (16 Zeichen), host-seitiger Profil-Wechsel (Pointer-Register `0x010C`, Bank `0x01`)
- Button-Mapping: 15 Slots pro Profil — Einzel-Tasten, Tastenkombinationen, Maus-, Media-, DPI- und Rad-Aktionen
- **Auto-Profil-Switch**: Vordergrund-Prozess → Profil (mit Steam-Spielerkennung, „nur bei gemappten Programmen“, „nach Spiel-Ende zurück“)
- EEPROM-Backup/-Restore und Raw-Register-Zugriff (Debug)

**Ladedock (P5 PLUS / P6 PLUS):**

- 6 Lichteffekte: Spektrum-Zyklus, Zauberfarbe, Sternchen, Einfarbig-Atmen, Einfarbig-Konstant, Verlauf (2 Farben über LED 1–16)
- Helligkeit und Geschwindigkeit, Farbwähler, Licht An/Aus, Firmware-Anzeige
- Protokoll: Telink_Base (Output-Report `0xBA`, Feature-Report `0x08`) — extrahiert aus dem offiziellen Rapoo-A-HUB-Webtreiber

**App:**

- Tray-Icon mit Schnellmenü, Autostart-Option, Fenster schließen = in Tray minimieren
- Desktop-Modus (Tauri) und Browser-Modus (WebHID, Chrome/Edge) mit derselben UI

## Build aus den Quellen (MSI + EXE)

### Voraussetzungen

- Windows 10/11 (x64)
- [Node.js](https://nodejs.org) 18+ (inkl. npm)
- [Rust](https://rustup.rs) (stable) + MSVC Build Tools (Visual Studio Build Tools mit „C++-Desktop-Entwicklung“)
- Internetzugang beim ersten Build (Tauri lädt die Bundle-Tools WiX/NSIS automatisch)

### Build

```bash
# 1. Abhängigkeiten installieren
npm install

# 2. Release-Build (Frontend + Rust + Installer)
npm run tauri build
```

`beforeBuildCommand` baut automatisch das Frontend (`npm run build` → `dist/`), das in die EXE/Installer eingebettet wird.

### Ergebnis

| Artefakt | Pfad |
|---|---|
| Portable EXE | `src-tauri/target/release/rapoo-vt3-gen2-hub.exe` |
| MSI-Installer | `src-tauri/target/release/bundle/msi/VT3 Gen2 Hub_0.1.0_x64_en-US.msi` |
| NSIS-Setup | `src-tauri/target/release/bundle/nsis/VT3 Gen2 Hub_0.1.0_x64-setup.exe` |

Tipps:

- Laufende App-Instanzen vor dem Build beenden (sonst EXE-Lock → `os error 32`).
- Die Release-EXE läuft standalone — das Frontend ist eingebettet, kein Dev-Server nötig.

## Development

```bash
npm install
npm run tauri dev        # Desktop-App mit Hot-Reload
```

Browser-Modus (ohne Rust-Toolchain, WebHID in Chrome/Edge):

```bash
npm run dev              # http://localhost:1420
```

Dort erkennt die App den Browser-Modus automatisch und nutzt die WebHID-API (Device-Berechtigung beim Klick auf „Verbinden“). Der Button „Demo“ zeigt die UI ohne Hardware.

## Protokoll (Kurzfassung)

**Maus (A-HUB / `VT_nrf54L`):** Output-Report `0x06` (33 B), Feature-Report `0x08`; EEPROM-Commands `0xA4` (Read) / `0xA5` (Write), Connection-Byte `0xA5` (2.4G) / `0xFF` (wired); Profil-Basis `0x0600 + Profil * 0x0400`; Profil-Pointer `0x010C` (Bank `0x01`).

**Dock (Telink_Base):** Output-Report `0xBA` mit `[opcode, args…]`, Antwort als Feature-Report `0x08` (ACK-Polling). Wichtige Op-Codes: `0xC0`/`0xC1` Effekt setzen/lesen, `0xC2`/`0xC3` aktueller Effekt, `0xC4`/`0xC5` Gradient (LED 0–15), `0xD0` Licht An/Aus, `0xA1` Firmware.

Referenz: [Thirt927/rapoo-vt3s-autoswitch — docs/PROTOCOL.md](https://github.com/Thirt927/rapoo-vt3s-autoswitch/blob/main/docs/PROTOCOL.md)

## Status

⚠️ **Alpha** — Write-Support ist experimentell. Vor jedem Schreiben ein Backup erstellen.

Die Dock-RGB-Steuerung folgt dem offiziellen Treiber-Protokoll, wurde aber noch nicht an echter P5-PLUS/P6-PLUS-Hardware verifiziert (das normale P5 hat keine USB-Schnittstelle). Falls etwas nicht reagiert: Protokoll-Bytes in `src-tauri/src/dock.rs` vergleichen.
