<picture>
  <source media="(prefers-color-scheme: dark)" srcset="branding/wordmark-horizontal-dark.svg">
  <img alt="Deck Studio" src="branding/wordmark-horizontal-light.svg" width="420">
</picture>

# Deck Studio

A replacement for Ulanzi Studio for the **Ulanzi D200**, on Windows. Deck Studio talks to the device directly over
USB-HID and comes with a wallpaper generator that spreads one picture across all 14 keys.

- Profiles, pages, folders, brightness, small window (clock, stats, image)
- Actions: hotkeys, media, programs, websites, typing text, commands, page and profile switching
- Automatic profile switching based on the active app
- Runs Ulanzi plugins (JS plugin protocol) and installs plugins, profiles and icon packs from the Ulanzi marketplace
- Imports existing Ulanzi profiles
- Wallpaper generator with an icon and label per key; the preview uses the same code as the device.
  Animated GIFs and WebPs become animated wallpapers (animated WebP on every key, up to 15 fps)
- Updates itself from the GitHub releases (signed)

## Installation

Download [`DeckStudio-Setup.exe`](https://github.com/traxonLp/DeckStudio/releases/latest/download/DeckStudio-Setup.exe)
from the latest [release](https://github.com/traxonLp/DeckStudio/releases) and run it; no admin rights needed.
`DeckStudio-Setup.exe /S` installs without a window, `/P` with progress but without a click. The background service `deckd` then starts at login (icon in the notification area).
Open the UI from the Start menu or in a browser at `http://127.0.0.1:8200`.

Ulanzi Studio must not be running while Deck Studio uses the device.

### Windows SmartScreen

The setup is not code-signed yet, so on the first start Windows may show **“Windows protected your PC”**. Click
**More info** (the dialog then shows `DeckStudio-Setup.exe` and *Unknown publisher*), then **Run anyway**. Only do
this for the file you downloaded from the release page above. This is only needed once: later updates are downloaded
by Deck Studio itself and checked against its built-in signing key, so SmartScreen does not ask again.

## Building

Requirements: Rust (version from `rust-toolchain.toml`), [trunk](https://github.com/trunk-rs/trunk), and `cargo-tauri` for the
installer.

```powershell
cd crates/studio-ui
trunk build --release
cd ../..
cargo run -p deckd
```

Build the installer:

```powershell
tools/build-installer.ps1
```

Tests: `cargo test --workspace`

Logo and icons: edit the SVG sources in `branding/src`, then `cargo run -p brand` writes the outlined SVGs, the
app icons (`crates/studio/icons`) and the logo files of the UI.

## Layout

| Crate | Contents |
|---|---|
| `d200-proto` | D200 protocol and page ZIP builder, no I/O |
| `d200-hid` | USB-HID driver |
| `deckd` | Background service: device, actions, plugins, HTTP API |
| `studio-ui` | User interface (Leptos, WebAssembly) |
| `studio` | App window (Tauri) |
| `setup` | Setup window (`DeckStudio-Setup.exe`) around the NSIS installer |
| `wallpaper-render` | Wallpaper generator |
| `brand` | Writes the logo and icon files from `branding/src` |

Detailed documentation on usage, plugins, updates and the protocol: [README_DECK.en.md](README_DECK.en.md)
(German: [README_DECK.md](README_DECK.md)). Building your own displays: [WATCHFACES.en.md](WATCHFACES.en.md)
(German: [WATCHFACES.md](WATCHFACES.md)).

## Notes

Not an official Ulanzi project. Deck Studio does not flash firmware; Ulanzi Studio is still needed for that.
Parts of the protocol information come from [redphx/strmdck](https://github.com/redphx/strmdck).

## License

MIT. Bundled fonts and icons (Font Awesome, Selawik, JetBrains Mono, Michroma) are under their own licenses; see the
`LICENSE` files next to them.
