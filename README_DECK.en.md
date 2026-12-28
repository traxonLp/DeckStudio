# Deck Studio: the Ulanzi D200 without Ulanzi Studio

Talks to the D200 directly over USB-HID and replaces Ulanzi Studio: profiles, pages, folders,
actions, brightness, small window (clock/stats/image) and automatic profile switching per app.

(Deutsche Fassung: [README_DECK.md](README_DECK.md))

## Getting started

Run `DeckStudio-Setup.exe` from the latest release (no admin rights needed): pick a language, **Install**,
then **Start**. `/S` installs without a window, `/P` with progress but without a click (this is what the
self-update uses). Setup installs the
app and the background service `deckd`, which from then on starts at login (icon in the notification area, autostart
via `HKCU\…\Run`; turn it off under **About Deck Studio → Autostart**, it stays off after updates too). The Start menu
entry or a click on the icon opens the window; the same interface is available in a browser at
`http://127.0.0.1:8200`. Node.js for the plugins is included.

The setup is not code-signed yet, so on the first start Windows may show “Windows protected your PC”: click
**More info** (the dialog then shows `DeckStudio-Setup.exe` and *Unknown publisher*), then **Run anyway**. This is
only needed once: Deck Studio downloads updates itself and checks them against its built-in key, so SmartScreen does
not ask again.

Ulanzi Studio must not be running (both programs would fight over the display; Deck Studio
waits automatically as long as `UlanziDeck.exe` is running). **Import → Ulanzi profiles** takes over all
profiles from `%APPDATA%\Ulanzi\UlanziDeck\ProfilesV2`; **Profile file** imports a `.ulanziDeckProfile`,
**Generator ZIP** puts the key images of a generator ZIP on the current page.

Data: `%LOCALAPPDATA%\DeckStudio\` (`config.json`, `icons\`, `plugins\`, `iconpacks\`, `wallpapers\`, `logs\`).
An update only replaces the program folder. Uninstalling keeps the data unless you choose to delete it.

**Taking over data from Deck Studio 1.x (Python):** quit Deck Studio from the notification area icon, then run
`deckd.exe --import-legacy "<old folder>\deck_data"` in the program folder. It copies configuration, icons, plugins,
icon packs and wallpapers; the old folder stays unchanged.

**Building it yourself:** `tools/build-installer.ps1` (the requirements are listed at the top of the script). For
development, `trunk build --release` in `crates/studio-ui`, then `cargo run -p deckd`, is enough.

## Wallpaper library

Every wallpaper from the generator (**Put on deck** or **To library**) and every imported generator ZIP
ends up in its own folder `wallpapers\<name>\` in the data folder: the 14 key images (`key_01_r1c1.png` …
`key_14_r3c4-5.png`), `preview.png` and `meta.json`. Identical images are not stored twice.
In the **Page** tab, the **Wallpaper** section shows all entries; a click puts one on the page
(on a page that already has images, a second click confirms). Labels and actions stay.
**Save page** stores the images of the current page as a wallpaper.

**Animated wallpapers:** if the generator's image is an animated GIF or WebP, the preview shows the first frame
(“Animated · … frames”). When saving (**Put on deck**, **To library**), deckd renders every frame with icons
and labels and stores each key as an animated WebP (`key_01_r1c1.webp` …). Tested on the D200:
- The device plays animated WebPs itself, up to 300 KB per key as with GIFs (295 KB plays, 310 KB shows a yellow “?”).
  For photographic content WebP needs about a twentieth of the size of a GIF.
- Every key runs on its own clock. To keep the keys in step, every frame has the same duration, on all keys
  (libwebp's own encoder merges identical frames into longer ones, and then the keys drift apart). deckd therefore
  assembles the file itself: only the changed region per frame, an unchanged frame is a single transparent pixel.
- Up to 15 fps: this ran smoothly on all 14 keys, even when every pixel of every key changes. 20 fps
  stutters with full motion and is already borderline at a third of that: the limit is the frame rate, not the
  amount of pixels. Slower sources keep their pace (a GIF with 100 ms per frame stays at 100 ms). Clips longer than 8 s
  get longer frames instead of being cut off.
- If a key does not fit, the quality drops first (80 … 40), then all keys drop frames together.
- The bottom row sometimes runs slightly offset, regardless of load, order and keep-alive (probably the firmware).

The tool for this: `cargo run -p d200-hid --example image-probe -- <folder>` puts files named
`<column>_<row>__<text>.<ext>` on the keys unchanged (quit Deck Studio first).

Wallpapers from the generator also store their composition (`project.json`: image, crop, icons, texts).
The pencil on the card opens it in the generator again; **Update** replaces the wallpaper and updates every page
it is on (keys whose image was changed by hand since then are left alone). After saving, the generator keeps editing
this wallpaper until a new image is loaded or the link is removed with ✕.

## Actions

Hotkey (`Win+Shift+S`, `Ctrl+F2`, `Alt+NumPad 1`), media, open program/file/.url
(with arguments), start game, website, type text (including emoji), command, folder/back, next/previous page,
page indicator, switch profile, brightness, small window, plus all actions of installed Ulanzi plugins.

**Start game:** a list of the installed games from Steam, Epic Games, GOG and RecompLauncher and
of the Minecraft instances of Prism Launcher. Picture and name go onto the key; an own image, an own text and the wallpaper stay (**Picture of the game** takes the picture anyway). If the game is
already running, it comes to the front. Games of other launchers (Xbox, Ubisoft, EA, Riot) work with open program.
A game can also be chosen as the app of a profile: the deck then switches to that profile while you play (not with
Prism instances, they all run in the same Java).

**Multi action:** several actions on one key, run from top to bottom. **Pause** waits up to 60 s, for example until a
program is open; the delay between all steps can be set as well. Pressing the key again stops the run. If a step fails,
the others still run and the editor shows the message at that step. Plugin actions can not be steps yet.

**Own display** (small window, display **Own display**): Deck Studio draws the wide key itself, from an
SVG design with placeholders for the time, settings and values from data sources (JSON or text from the web or from
a file, load of the PC, the music or video that is playing, time played in the running game). With a second design,
pressing the key switches between the two. It is sent every minute, every second with **Show seconds**, and as soon as new data arrives (only this
key, without flicker). Everything else: [WATCHFACES.en.md](WATCHFACES.en.md).

## Ulanzi plugins and Marketplace

Deck Studio is a plugin host for the Ulanzi JS plugin protocol (WebSocket `ws://127.0.0.1:3906`).
Plugins from `%APPDATA%\Ulanzi\UlanziDeck\Plugins` and from `plugins\` in the data folder are loaded at start:
`.js` with the bundled Node (otherwise Ulanzi Studio's or `node` from PATH): `node <CodePath> 127.0.0.1 <port> <language>`,
`.html` runs invisibly in Edge (headless). Settings pages (Property Inspector) appear in the editor.
Supported: `add`, `setactive`, `keydown`/`run`/`keyup`, `clear`, `paramfromapp`/`paramfromplugin`,
`state` (status, Base64, path, animated GIF, text), `setState`/`setTitle`/`setImage`, (global) settings,
`sendToPlugin`/`sendToPropertyInspector`, `toast`, `openurl`, `openview`, `hotkey`, `selectdialog`.
Plugin logs: `logs\` in the data folder. The system plugins built into Ulanzi Studio (OBS, Lightmaster, TC002) have
no code of their own and therefore do not run.

**Marketplace**: the public catalog `www.ulanzistudio.com/product/list` (plugins, profiles, icon packs).
Plugins go to `plugins\`, profiles are imported, icon packs go to `iconpacks\`
(the **Icon pack** link in the key editor).

## Key images as WebP

Still images go to the deck as WebP (quality 90) instead of PNG. Measured with a wallpaper page: 112 instead of 602 KB, sent in 34 instead of 103 ms. Stored images stay unchanged, animated keys are not affected; if the PNG is smaller, the PNG is sent. Turn it off: **About Deck Studio → WebP images** (`experiments.webp` in `config.json`; in 2.7.0 this was still an experiment).

Experimental versions also have the **Experiments** tab on the left, with settings that are still being tried out.

## Deck Studio updates

Deck Studio updates itself from the releases of [github.com/traxonLp/DeckStudio](https://github.com/traxonLp/DeckStudio) (`REPO` in `crates/deckd/src/selfupdate.rs`).
The check runs together with the vendor updates (20 s after start, then every 6 hours, or **Check now**). A dot
on the **About Deck Studio** icon shows a pending update; the **Updates** button there opens the update window.

**Update** next to Deck Studio downloads `DeckStudio-Setup.exe` and its signature (`.sig`) from the latest release, checks
the SHA-256 sum GitHub reports and the signature against the key built into deckd. It keeps the setup of the
running version as `updates\previous-setup.exe`, then the new setup installs without questions (`/P`, only
with a progress window) and restarts deckd. The page reloads by itself afterwards. The data is never touched.

- If the new version crashes repeatedly right after the update, deckd reinstalls the previous version (`updates\pending.json`).
- **Back to …** in the update window brings back the saved previous version at any time.

**Update channels:** By default only stable versions arrive. With **Experimental versions** in the update window
(`update_channel` in `config.json`: `stable` or `experimental`) Deck Studio takes the highest version of all releases,
pre-releases included. `2.7.0-experimental.2` is newer than `2.7.0-experimental.1`, the finished `2.7.0` newer than
both. Whoever runs an experimental version and goes back to stable can install the current stable version right away
with **Switch to stable**. For that a stable version must be able to read the `config.json` of the experimental one.
Without a choice of your own the channel is the one the installed version comes from.

**Publishing a new version:** raise `version` under `[workspace.package]` in `Cargo.toml`, commit, then

```powershell
git tag v2.0.0
git push origin main --tags
```

The GitHub Action `.github/workflows/release-app.yml` checks that tag and version match, builds and signs the installer,
tests install and uninstall and creates the release (notes from the commits; they can be edited in the release on
GitHub and appear in the update window). Versions with `-` become pre-releases and only go to
the experimental channel: on the branch `experimental` set `version = "2.8.0-experimental.1"` and tag
`v2.8.0-experimental.1`. Stable versions come from `main`.

## Vendor updates

Deck Studio checks at start (after 20 s) and then every 6 hours against the same Ulanzi servers as Ulanzi
Studio. The **Updates** button under **About Deck Studio** shows how many updates are pending.

- **Plugins**: the installed versions are compared with the Marketplace. Newer versions are installed automatically (can be turned off). The running plugin is stopped, its folder replaced and the new plugin started. If that fails, the old version keeps running.
- **Ulanzi Studio**: `GET /deck/software?os=Windows&ver=…`. If there is a new version, a click downloads the official installer from `cdn.ulanzistudio.com` to `downloads\` in the data folder, checks the MD5 sum and starts it (with a UAC prompt).
- **D200 firmware**: `GET /deck/firmware?pid=d200&ver=…`. Ulanzi Studio ships the firmware itself (`defProfile/D200/bin/01` = app, `bin/02/01` = system image) and flashes it as soon as the device is connected. Deck Studio does not write firmware: the transfer command is undocumented, and a wrong attempt could brick the device. **Check with Ulanzi Studio** starts Ulanzi Studio. Deck Studio releases the D200 while Ulanzi Studio is running and takes it back afterwards.

## Protocol (crates/d200-proto)

USB `2207:0019`, HID interface 0, reports of 1024 bytes (+ report ID 0).

| Direction | Cmd | Content |
|---|---|---|
| → | `0x0001` | Set page: ZIP (`manifest.json` + `Images/*.png` 196×196, animated `*.gif`/`*.webp`), keys `column_row` |
| → | `0x000D` | Update part of the page (same ZIP format) |
| → | `0x0006` | Small window `"mode\|cpu\|ram\|HH:MM:SS\|gpu"` (0 stats, 1 clock, 2 image), also serves as keep-alive |
| → | `0x000A` | Brightness, ASCII `"0"`–`"100"` |
| → | `0x000B` | Label style (JSON: Align, Color, FontName, ShowTitle, Size, Weight) |
| ← | `0x0101` | Key: `state, index, 0x01, pressed` |
| ← | `0x0303` | Device info (string) |

First packet: `7C 7C | cmd u16 BE | length u32 LE | 1016 bytes of data`, then raw 1024-byte blocks without a header.
Firmware bug: a follow-up block must not start with `0x00`/`0x7C`. The ZIP is therefore built image by image: if a block boundary hits a bad byte, a longer file name shifts the image. The end (manifest + directory) is fitted with a `dummy.txt`. This works even for pages of around 1 MB, where simply repacking almost never fits.
Source of the protocol information: github.com/redphx/strmdck plus the ZIPs Ulanzi Studio sends itself (`TempData`).

Driver without a UI: `crates/d200-hid`. The example sets a page with labels, prints key presses and
survives unplugging and replugging (quit Deck Studio first):

```powershell
cargo run -p d200-hid --example d200-demo
```
