# VT3 Gen2 Hub

Native Desktop-Konfigurator für die **Rapoo VT3 Gen-2 (True 8K Wireless)** Maus (VID `24AE`, PID `1412`, PAW3398) über das A-HUB HID-Protokoll.

## Features

- Geräteerkennung & Firmware-Info
- Polling Rate (125 Hz – 8K)
- Key Scan Rate (1K – 8K)
- Sensor Performance Presets
- DPI-Stufen Editor (7 Stufen, bis 26000 DPI / PAW3398)
- LOD, Motion Sync, Debounce, Sleep, Sensor-Angle
- RF-Strategie & Protokoll
- 8 Profile, **benennbar**
- **Live-Status** (Akku, 2.4G-Link, aktives Profil, aktuelle DPI – Status-Report ID 7, ~3 s)
- **Button-Mapping programmierbar** (15 Slots pro Profil: Maustasten/DPI/Clear/Raw, Kombi-Editor)
- **Auto-Profil-Switch** (Vordergrund-Prozess → Profil, Mappings + Standard-Profil, persistiert; Steam-Spielerkennung für die Mapping-Auswahl; „nur bei gemappten Programmen“ + „nach Spiel-Ende zurück“)
- EEPROM Backup & Raw Register Access

## Host-seitiger Profil-Wechsel (gelöst, 09.12.2026)

Der Profil-Wechsel vom Host funktioniert über das **Pointer-Register `0x010C`**
(Bank `0x01`, Adresse `0x0C`; Frame-Layout: `addr32 = bank << 8 | addr`). Ein
1-Byte-Write schaltet die aktive Profil-Gruppe sofort um — DPI, Polling & Co.
wechseln mit, der Status-Report bestätigt den neuen Index. Live verifiziert an
der VT3 Gen 2 (Firmware 0x0105, PID 1412).

⚠️ Stolperfalle: Writes auf „Adresse 12" (`0x000C`) landen in Bank `0x00`
(COMM-Bank) — die Firmware ACKt sie, ignoriert sie aber. Dort schrieben auch
das offizielle Web-Hub-Bundle (`hub.js`, `setCurrentConfig`) und frühere
Versionen dieser App; der `configuration.switchFail`-String im Bundle passt dazu.
Referenz: [Thirt927/rapoo-vt3s-autoswitch — docs/PROTOCOL.md](https://github.com/Thirt927/rapoo-vt3s-autoswitch/blob/main/docs/PROTOCOL.md)

Die App nutzt das korrekte Register damit für:

- Profil-Wechsel per Klick auf die Profilkarte.
- Auto-Switch (Vordergrund-Prozess → Profil): erkennt den Prozess alle 2 s und
  schaltet nach 2 stabilen Ticks; nach 3 Fehlversuchen (z. B. Maus im
  Schlafmodus) meldet sie `autoswitch-failed`. Standard gilt „nur bei
  gemappten Programmen“ (andere Programme lösen keinen Wechsel aus); optional
  „nach Spiel-Ende auf Standard zurück“. Mappings lassen sich per
  Steam-Spielerkennung (`steam_scan`: installierte Spiele + .exe-Kandidaten,
  größte .exe = Empfehlung) auswählen.
- Die Profile lassen sich unabhängig vom aktiven Profil vollständig bearbeiten.

## Voraussetzungen

- Windows 10/11
- Rust (via [rustup](https://rustup.rs)) + MSVC Build Tools
- Node.js 18+
- Verbundene Rapoo VT3 Gen-2 Maus

## Development

### Browser (sofort, ohne Rust-Toolchain)
```bash
npm install
npm run dev
```
Dann `http://localhost:1420` in **Chrome oder Edge** öffnen. Die App erkennt automatisch den Browser-Modus und nutzt die **WebHID API** (Device-Berechtigung beim Klick auf „Verbinden"). Der Button „Demo" zeigt die UI ohne Hardware.

### Desktop (Tauri)
```bash
npm run tauri dev
```

## Build

```bash
npm run tauri build
```

Ergebnis: `src-tauri/target/release/bundle/msi/` und `portable/`.

## Protokoll

Output Report `0x06` (33 Bytes), Feature Report `0x08` (33 Bytes).
EEPROM Commands: `0xA4` (Read), `0xA5` (Write), Connection Byte `0xA5` (2.4G) / `0xFF` (Wired).
Profil-Basis: `0x0600 + Profil * 0x0400`.

Referenz: [PROTOCOL.md](https://github.com/pedro3z0/rapoo-software-linux/blob/main/docs/PROTOCOL.md)

## Status

⚠️ **Alpha** – Write-Support ist experimentell. Vor jedem Schreiben ein Backup erstellen.
