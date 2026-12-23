# Own displays: reference

Deck Studio can draw keys itself, the wide key (3_2, the "small window") as well as normal keys: from an
**SVG design** with placeholders, filled with the time, with **settings** and with values from **data sources** (JSON
or text, from the web or from a local file; also load, media playback and the running game of this PC). Design and
sources together make up a **display file** (`.deckface`) that you import and pass on. Deck Studio only provides the
framework for this, no ready-made displays for particular services.

This file describes what exists. Planned features appear here only once they are built.

(Deutsche Fassung: [WATCHFACES.md](WATCHFACES.md))

- [Overview](#overview)
- [Where a display is configured](#where-a-display-is-configured)
- [Display file (.deckface)](#display-file-deckface)
- [Design (SVG)](#design-svg)
- [Second view](#second-view)
- [Placeholders](#placeholders)
- [Calculations](#calculations)
- [Formatting](#formatting)
- [Data sources](#data-sources)
- [Sources for this PC](#sources-for-this-pc)
- [Field paths](#field-paths)
- [Fetching, cache and errors](#fetching-cache-and-errors)
- [When a key is redrawn](#when-a-key-is-redrawn)
- [Security](#security)
- [Troubleshooting](#troubleshooting)
- [Complete example](#complete-example)
- [Code](#code)

## Overview

```
 Data sources ──► field paths ──► values ─┐
 (http/file)      lines[id=x].y           │
                                          ├──► placeholders in the SVG ──► resvg ──► PNG ──► key
 Settings ────────────────────────────────┤    {source.field|format}
 Time ────────────────────────────────────┘    {setting.name} {HH}:{MM}
```

- **Design**: an SVG with placeholders. It only decides what things look like.
- **Data sources**: where the values come from and which fields are needed from them.
- **Settings**: values the user enters (e.g. a name in a URL). This way the same design can run on several pages with
  different settings.

## Where a display is configured

A key shows a display when its action names one. The wide key 3_2 (432 × 196) shows it as its small window:

```json
{
  "type": "smallwindow",
  "mode": 3,
  "seconds": false,
  "face": "poe-currency",
  "settings": { "league": "Settlers" }
}
```

A normal key (196 × 196) with the action `face`:

```json
{ "type": "face", "seconds": false, "face": "divine-rate", "settings": { "league": "Settlers" } }
```

| Field | Meaning | In the app |
|---|---|---|
| `mode: 3` | "Own display" in the small window (key 3_2 only) | Key 3_2 → action "Small window" → display "Own display" |
| `type: "face"` | Display on a normal key | Action "Own display" (on key 3_2 this becomes the small window) |
| `seconds` | Show seconds, redraw every second | "Show seconds" |
| `face` | ID of an [installed display](#display-file-deckface) in the key's size; without it the key shows the built-in clock | Click on a display in the selection, "Default clock" |
| `settings` | Values of the settings, `ID → value`. What is missing comes from `default` in `face.json`. | Section "Settings" |

The values belong to the key, not to the file: the same display can show different values on two keys. Choosing
another display discards the values of the previous one.

**Pressing the key** switches to the [second view](#second-view) if the display has one, and fetches the data of its
sources again right away (like "Fetch now"). The label of a normal key is drawn over the picture by the device; for
displays it usually stays empty.

**In the app** (action "Own display", on key 3_2 "Small window" → "Own display"):

- **Selection**: the installed displays in the key's size with a preview (`preview.png`, else the design with the
  defaults and without data), and name, version and hosts in the tooltip. The × deletes a display after a second
  click; keys that show it fall back to the built-in clock.
- **Settings**: one field per entry in `settings`, labelled with `label`. An empty field means the default (shown in
  grey in the field). For `file`, the folder button opens the Windows file dialog.
- **Data sources**: one line per source, e.g. "poe · poe.ninja … 3 min ago" or the error message, updated every 5
  seconds. The button with the circular arrow ("Fetch now") fetches again right away, regardless of `every`. Sources
  that read this PC show "live" and do not need it.
- **Load display**: the tile with the plus in the selection, for `.deckface` and SVG.
- **Second view**: gives the chosen display a [second view](#second-view), replaces it or removes it.
- **Edit and share** (folded): "Save as .deckface", "Open folder" (the folder of the display, for editing), "Download
  skeleton" (an empty `.deckface` to start from), "Download template" (the SVG of the built-in clock). Skeleton and
  template have the size of the selected key.
- **Graphics card**: only for displays with a `system` source, and only if the PC has several graphics cards.
- **Drag & drop**: dragging a `.deckface` onto a key installs it and shows it there if the size fits. Otherwise it is
  only installed, and a message says which keys it is made for.

Older versions had the design (`svg`) and the sources (`sources`) directly in the action. On start, Deck Studio turns
these into a display `custom-…` and enters it as `face`.

## Display file (.deckface)

A `.deckface` is a ZIP with fixed names:

```
face.json      description, settings, data sources (required)
face.svg       design with placeholders (required, at most 256 KB)
alt.svg        second view, pressing the key switches (optional, at most 256 KB)
preview.png    picture for the selection (optional, else the design is drawn)
assets/…       images that face.svg uses with a relative path (optional)
```

The files may also be inside a folder in the ZIP (`my-display/face.json` …). Other files are skipped on import.

### face.json

```json
{
  "format": 1,
  "id": "poe-currency",
  "name": "PoE currency",
  "author": "…",
  "version": "1.0.0",
  "size": "wide",
  "settings": [
    { "id": "league", "label": "League", "type": "text", "default": "Covens" }
  ],
  "sources": [ { "id": "poe", "type": "http-json", "url": "…", "fields": { … } } ]
}
```

| Field | Required | Meaning |
|---|---|---|
| `format` | no | Version of the format, currently `1`. Deck Studio refuses a higher number (it needs a newer Deck Studio). |
| `id` | yes | Unique name, also the folder name: `a-z`, `0-9`, `-`, `_`, `.`, at most 64 characters, starts with a letter or digit |
| `name` | no | Name shown, else the `id` |
| `author`, `version` | no | free text, for the selection. `version` appears in the question before replacing. |
| `size` | no | `wide` (432 × 196, default) for the wide key or `key` (196 × 196) for normal keys. Each key only shows displays of its size. |
| `settings` | no | List of settings (below) |
| `sources` | no | List of [data sources](#data-sources) |

Unknown fields are ignored.

**Settings** (`settings`):

| Field | Meaning |
|---|---|
| `id` | Name in the placeholder `{setting.id}`; letters, digits, `_`, `-` |
| `label` | Label in the form, else the `id` |
| `type` | `text` (default), `number` (optional `min`, `max`, `step`), `select` (needs `options`: texts or `{ "value": …, "label": "…" }`), `color` (`#rrggbb`), `file`, `secret` (token or password, shown as dots) |
| `default` | Value as long as the key has none of its own. Never used for `file` and `secret`. |

A path for a `file-*` source has to come from a setting of type `file`, so that it is always the user who chooses it.

### Import and export

- **Import**: "Load display" on a key with an own display, or drag the file onto the key. Deck Studio checks the file,
  unpacks it to `faces\<id>\` in the data folder and draws the design once as a test. What fails is not installed; an
  existing display then stays as it is.
- **Same `id`**: the app asks whether to replace the installed display and names both versions. The whole folder is
  replaced.
- **Single SVG**: becomes a display `custom-<checksum>` without sources, with the file name as `name`. A square SVG
  becomes `key`, any other `wide`. The same SVG a second time gives the same display. (An SVG dragged onto a normal
  key becomes that key's picture, not a display.)
- **Export**: "Save as .deckface" packs the display of the key. The key's values become the new `default` values,
  except for `file` and `secret` settings (paths on this computer, tokens).
- **Designing**: "Download skeleton", import it, "Open folder". When `face.svg`, `alt.svg` or `face.json` in
  `faces\<id>\` changes, Deck Studio draws the key with the new version at the next tick, without another import.

Limits on import: at most 500 files and 5 MB unpacked, `face.svg` at most 256 KB, no paths with `..` or drive letters.

## Design (SVG)

- **Size 432 × 196** (`size: "wide"`) **or 196 × 196** (`size: "key"`). Other sizes are fitted with the same aspect
  ratio and centred, the rest stays transparent (black on the device). Simplest: `width="432" height="196"` or
  `width="196" height="196"`.
- **At most 256 KB**.
- Drawn with [resvg](https://github.com/linebender/resvg): static SVG 1.1 and large parts of SVG 2, gradients, masks,
  filters, text. **Not** supported: JavaScript, animations (SMIL/CSS), `pathLength`.
- **Fonts**: all fonts installed on the computer, given with `font-family` as usual. A list with fallback fonts
  (`font-family="Segoe UI, Arial"`) makes sense if the design is passed on.
- **Images** embedded as a `data:` URI (`<image href="data:image/png;base64,…"/>`) or as a relative path into the
  folder of the display (`<image href="assets/background.png"/>`; PNG, JPEG, GIF, WebP, SVG). Absolute paths, `..` and
  URLs are not loaded.
- If the SVG cannot be read or the display is not installed, the built-in clock appears and the log says once "Eigene
  Anzeige nicht darstellbar, zeige Standard-Uhr: …" (own display cannot be drawn, showing the default clock).
- The built-in template is available under "Download template" as a starting point.

## Second view

If there is an `alt.svg` next to `face.svg`, the display has two views: each press of the key switches to the other,
as the built-in small window does between clock and statistics.

- Everything that applies to `face.svg` applies to `alt.svg`: size, placeholders, settings, images from `assets/`.
  Sources and settings from `face.json` apply to both views.
- In the app this works without a ZIP: load a display (or a single SVG), then choose the SVG at "Second view".
- Deck Studio remembers per key which view is showing until it is closed. After that every key starts with `face.svg`
  again.
- Inside a multi action the view does not switch.

## Placeholders

Placeholders are in curly braces and may appear anywhere in the SVG, in text as well as in attributes
(`width="{x}"`, `transform="scale({x} 1)"`, `opacity="{x}"`).

### Time and date

| Placeholder | Example (Mon, 7 Dec 2026, 14:05:03) |
|---|---|
| `{HH}` | `14` (00–23) |
| `{H}` | `14` (0–23) |
| `{hh}` | `02` (01–12) |
| `{AMPM}` | `PM` |
| `{MM}` | `05` |
| `{SS}` | `03` |
| `{:SS}` | `:03`, only while "Show seconds" is on, else empty |
| `{DAY}` | `Montag` / `Monday` (language of the app) |
| `{DD}` `{MO}` `{YYYY}` | `07` `12` `2026` |
| `{DATE}` | `07.12.2026` / `12/07/2026` |
| `{DAYPCT}` | `59` (percentage of the day that has passed) |
| `{DAYFRAC}` | `0.5868` (the same as 0–1, e.g. for `scale()`) |

### Settings

`{setting.name}` inserts the value of the setting `name`. If it is missing, `–` appears.

### Data sources

| Placeholder | Content |
|---|---|
| `{source.field}` | Value of the field `field` of the source with the ID `source` |
| `{source.@ok}` | `1` if there is data and the last fetch worked, else `0` |
| `{source.@age}` | Minutes since the last successful fetch (missing as long as there was none) |
| `{source.@error}` | Error message of the last fetch (missing if all is well) |

Rules:
- Only what starts with a known source ID or with `setting.` is replaced. Everything else stays as it is. CSS like
  `.a{fill:red}` is therefore safe, and a typo in a source name is noticed at once because the raw placeholder shows
  in the picture.
- A field without a value (not loaded yet, path does not match) shows `–` or the [fallback text](#formatting).
- Values are escaped for XML: `<`, `>`, `&` and quotes from the data cannot change the SVG.

## Calculations

`{=expression}` calculates with numbers, `+ - * /` and parentheses. Names in the expression are written without braces:

- Data and settings: `poe.divine`, `poe.@age`, `setting.goal`
- Time: `HH`, `H`, `hh`, `MM`, `SS`, `DD`, `MO`, `YYYY`, `DAYPCT`, `DAYFRAC`

| Example | Result |
|---|---|
| `{=poe.divine/poe.exalt\|1}` | Exalts per Divine, one decimal place |
| `{=(poe.now-poe.before)/poe.before\|%\|1}` | Change in percent |
| `transform="rotate({=MM*6\|.} 216 98)"` | Minute hand of an analogue clock |
| `transform="rotate({=HH*30+MM/2\|.} 216 98)"` | Hour hand (beyond 360° SVG simply keeps turning) |

- The [formatting](#formatting) follows the expression as with other placeholders.
- If a value is missing, is not a number, or the calculation divides by 0, the fallback text appears (default `–`).
- In expressions a name must not contain `-` (`-` is minus). Name sources and fields for this without a hyphen.
- Text that looks like a number (`"12.5"`) counts as a number.

## Formatting

After the name, separated by `|`. Parts can be combined: `{x|k|1|n/a}`.

| Part | Effect | `172.53` becomes |
|---|---|---|
| *(none)* | Number as in the data | `172.53` |
| `0` … `99` | that many decimal places, half rounded up | `\|0` → `173`, `\|1` → `172.5` |
| `k` | Short form with k / M / B | `81234.5` → `81.2k` |
| `%` | times 100, with `%` | `0.256` → `25.6%` |
| `.` | Decimal point even when the app is in German (for attributes) | `\|1\|.` → `172.5` |
| `sign:A,B,C` | instead of the number: `A` if positive, `B` if negative, `C` at 0 (without `C`: `A`) | `{poe.change\|sign:#4c4,#c44}` |
| `gt:N:A,B` | `A` if the value is greater than `N`, else `B` | `\|gt:200:#4c4,#888` → `#888` |
| `lt:N:A,B` | `A` if the value is less than `N`, else `B` | `\|lt:200:low,high` → `low` |
| `path:WxH` | a list of numbers as an SVG path in a field W × H (for `d`) | `[1,3,2]` → `M0,40 L100,0 L200,20` |
| other text | Fallback text as long as there is no value | `\|n/a` → `n/a` |
| *(empty)* | show nothing as long as there is no value | `{x\|}` |

- When the app is in German, numbers have a comma instead of a point (`172,5`). In attributes such as `transform`,
  `width` or `opacity` SVG needs a point: append `|.` there, also if you only use the app in English, because others
  may not. `{DAYFRAC}` always has a point.
- `sign:`, `gt:` and `lt:` insert text, usually a colour: `fill="{poe.change|sign:#4c4,#c44}"`. Without a value nothing
  appears, or the fallback text (`|sign:#4c4,#c44|#888`).
- `path:` draws a curve: the smallest value at the bottom, the largest at the top, the first on the left, the last on
  the right. `null` in the list leaves a gap in the spacing, not in the line. Equal values give a horizontal line in
  the middle. Example with the 7-day curve from poe.ninja:
  `<path d="{poe.trend|path:200x40}" transform="translate(24 120)" fill="none" stroke="#c8a062"/>` with the field
  `"trend": "lines[id=divine].sparkline.data"`.
- Text from the data stays text. If it looks like a number (`"12.5"`), it is only formatted as a number with `0`–`99`,
  `k` or `%`.
- `true`/`false` appear as `true`/`false`. Lists and objects appear as JSON, cut to 200 characters.

## Data sources

Each source is an object in `sources` of `face.json`:

```json
{
  "id": "weather",
  "type": "http-json",
  "url": "https://example.org/api?city={setting.city}",
  "every": 600,
  "fields": {
    "temp": "current.temperature",
    "text": "current.condition.text"
  }
}
```

| Field | Required | Meaning |
|---|---|---|
| `id` | yes | Name in the placeholder (`{weather.temp}`). Letters, digits, `_`, `-`, at most 40 characters, not `setting`, unique. |
| `type` | no | `http-json` (default), `http-text`, `file-json`, `file-text`, [`system`, `media`, `game`](#sources-for-this-pc) |
| `url` | for `http-*` | http or https address. May only contain `{setting.…}` placeholders. |
| `path` | for `file-*` | must be exactly one placeholder `{setting.name}`; the setting has the type `file` and contains an absolute path |
| `exe` | no | `game` only: name of the program that counts as the game, e.g. `"{setting.game}"`. Empty: Deck Studio finds the game itself. |
| `headers` | no | `http-*` only: object `name → value`, e.g. `{ "Authorization": "Bearer {setting.token}" }`. Values may only contain `{setting.…}` placeholders. Not allowed: `Host`, `Cookie`, `Content-Length`, `Connection`, `Transfer-Encoding`, `User-Agent`, `Proxy-Authorization`. |
| `every` | no | Seconds between fetches. `http-*`: at least 60, default 300. `file-*`: at least 1, default 2. `system`, `media`, `game`: at least 1, default 1. |
| `fields` | no | `name → field path`. Names: letters, digits, `_`, `-`; not starting with `@`. Not needed for `system`, `media` and `game`: without `fields` the values have the names in the tables below. |

### Types

| Type | reads | Data for the field paths |
|---|---|---|
| `http-json` | GET on `url`, JSON response | the JSON |
| `http-text` | GET on `url`, text response | `{"text": "<whole text>", "lines": ["<line 1>", …]}` |
| `file-json` | File from the setting, JSON | the JSON |
| `file-text` | File from the setting, text | like `http-text` |

There is deliberately no type that starts a program. If you need data from a script, let the script run by itself
(Task Scheduler, autostart) and write a file that a `file-json` source reads. Deck Studio reads the file again as soon
as its modification date changes.

Settings are URL-encoded when inserted into URLs (`Settlers of Kalguur` → `Settlers%20of%20Kalguur`).

## Sources for this PC

Three types read this PC instead of a document. They need neither an address nor a script,
`{ "id": "music", "type": "media" }` is enough. Their values change every second; the key is then redrawn even without
"Show seconds".

### `system`: load

| Field | Content |
|---|---|
| `cpu`, `ram`, `gpu` | Load in percent, 0–100 |
| `gpu_name` | Name of the measured graphics card |

`gpu` is, as in the Task Manager, the busiest unit of the card (3D, video …). If the PC has several graphics cards,
e.g. an integrated and a dedicated one, Deck Studio measures the dedicated one; another can be chosen under "Graphics
card". The choice applies to all displays and to the statistics of the small window. After the page is opened it takes
two seconds until the first GPU value.

### `media`: media playback

What is playing right now, from the Windows media controls (the same as above the volume slider). Spotify, YouTube and
other sites in the browser, VLC and most players register there by themselves. If there are several, the one that is
playing counts.

| Field | Content |
|---|---|
| `title`, `artist`, `album` | Title, artist (the channel on YouTube), album |
| `app` | Program, e.g. `Spotify`, `Chrome`, `Firefox`. Windows does not report which site is open in the browser. |
| `playing` | `1` while something is playing, else `0` |
| `status` | `playing`, `paused`, `stopped`, `none` (no player) |
| `position`, `length` | Seconds; `position_text`, `length_text` the same as `1:27` |
| `progress` | `0`–`1`, e.g. for `scale()` |
| `cover` | Picture as a `data:` URI: `<image href="{music.cover\|}" width="150" height="150"/>` |

What the player does not report is missing (e.g. position and length of live streams): give a fallback text, such as
`{music.title|Nothing playing}`.

### `game`: running game

| Field | Content |
|---|---|
| `running` | `1` while the game is running, else `0` |
| `name`, `exe` | Name of the game (its folder in the store, else the program name) and of its program file |
| `time`, `hhmm` | Length of the session as `1:02:05` and `1:02` |
| `seconds`, `minutes` | the same length as a number |
| `since` | Start time, `20:15` |

A game is a program with a visible window that Windows knows as a game (Game Bar), that lies in the folder of Steam,
Epic, Riot, Xbox, GOG, Ubisoft or EA, or that was installed with RecompLauncher. If there are several, the one in the foreground counts. If a game is not
recognized, `exe` helps with a setting where the user enters the program name (`Minecraft.exe`, also without `.exe`):

```json
{
  "settings": [{ "id": "game", "label": "Game (.exe)", "type": "text" }],
  "sources": [{ "id": "game", "type": "game", "exe": "{setting.game}" }]
}
```

The time counts from the start of the program, so it is right even if the display is only shown later. After the game
ends, the last session stays (`running` is then `0`), provided the display has seen it.

### Example: music and playtime

A display for the wide key with two views: the music in front, the running game after a press. Anyone may use it as a
starting point, rebuild it and pass it on (give it an `id` of your own).

`face.json`:

```json
{
  "format": 1,
  "id": "music-and-game",
  "name": "Music and game",
  "version": "1.0.0",
  "size": "wide",
  "settings": [{ "id": "color", "label": "Accent color", "type": "color", "default": "#8ab4ff" }],
  "sources": [
    { "id": "music", "type": "media" },
    { "id": "game", "type": "game" }
  ]
}
```

`face.svg`:

```svg
<svg xmlns="http://www.w3.org/2000/svg" width="432" height="196" viewBox="0 0 432 196">
  <rect width="432" height="196" fill="#0b0d12"/>
  <image href="{music.cover|}" x="20" y="24" width="148" height="148" preserveAspectRatio="xMidYMid slice"/>
  <g font-family="Segoe UI">
    <text x="186" y="84" font-size="27" font-weight="700" fill="#fff">{music.title|Nothing playing}</text>
    <text x="186" y="112" font-size="19" fill="#c3c9d6">{music.artist|}</text>
    <text x="186" y="166" font-size="15" fill="#c3c9d6">{music.position_text|}</text>
  </g>
  <g transform="translate(186 138) scale({music.progress|.|0.0} 1)">
    <rect width="226" height="5" fill="{setting.color}"/>
  </g>
</svg>
```

`alt.svg`:

```svg
<svg xmlns="http://www.w3.org/2000/svg" width="432" height="196" viewBox="0 0 432 196">
  <rect width="432" height="196" fill="#0b0d12"/>
  <g font-family="Segoe UI">
    <text x="24" y="42" font-size="20" fill="{setting.color}">{game.name|No game}</text>
    <text x="216" y="122" font-size="70" font-weight="700" text-anchor="middle" fill="#fff">{game.time|0:00}</text>
    <text x="24" y="176" font-size="15" fill="#c3c9d6">since {game.since|–}</text>
  </g>
</svg>
```

Pack the three files into a ZIP, change the extension to `.deckface` and install it with "Load display". If you pass
such a display on: the three source types and the second view need at least Deck Studio 2.6.0.

## Field paths

| Path | selects |
|---|---|
| `a.b.c` | Field `c` in `b` in `a` |
| `list[0]` | first element |
| `list[-1]` | last element |
| `list[name=Divine Orb]` | first element whose field `name` equals `Divine Orb` |
| `list[name="Divine Orb"]` | the same, quotes are optional |
| `list[id=3]` | comparing with numbers and `true`/`false` works too |
| `list[id=divine].price.value` | then further into the element found |
| `list#` | Number of elements (also for objects: number of fields) |

To find the paths, open the address in the browser (Firefox and Chrome show JSON in a readable way). If a path does not
match, the field stays empty, see [Troubleshooting](#troubleshooting).

## Fetching, cache and errors

- Only what is being drawn is fetched: the display on the current page of the device or in the preview of the editor.
  A source that is not needed for 2 minutes rests. After an hour it is forgotten.
- The first fetch starts within a second, then every `every` seconds.
- Equal sources (same type, same resolved URL or file) are fetched once, even if several displays use them. The
  shortest `every` applies.
- **Errors** (not reachable, HTTP status other than 2xx, invalid JSON): the last good value stays, `@ok` becomes `0`,
  `@error` contains the message. The next attempt comes after `every × 2`, then `× 4`, at most `× 8`. After a success
  `every` applies again.
- Limits: 10 s timeout, response at most 2 MB, at most 5 redirects, GET only, no cookies, User-Agent
  `DeckStudio/<version>`.

## When a key is redrawn

Every key of the current page with a display is redrawn and sent as a partial update (only the keys whose picture has
changed; ~16 KB for the wide key):

- every second while "Show seconds" is on,
- else at every full minute,
- as soon as a source has new data or a new error (within a second),
- when the page is sent (page change, change in the editor).

The preview in the editor reloads the picture at the same pace.

## Security

Designs and source descriptions can come from others. Therefore:

- **Nothing leaks:** URLs and headers only contain settings, never data from sources or files. A display cannot read a
  local file and send it to a server.
- **Tokens stay here:** `secret` settings have no default from the file and are not exported, and the log, error
  messages and `/api/datasources` show URLs without the query (which often contains keys). Like all settings, the value
  is stored in plain text in `config.json`.
- **Files only by the user's choice:** `file-*` sources only read the path from a setting.
- **Local network only when allowed:** a display reaches devices in your own network (`localhost`, `192.168.…`,
  `10.…`, `*.local`, `*.lan`, names without a dot such as `nas` etc.) only once the user allows it for this display:
  switch **Local network** under "Data sources". Without it the source reports "Local address – not allowed for this
  display". This is checked when connecting: a public name that points into the local network, and a redirect from a
  public server to it, are refused too. The permission applies to all keys with the display, survives replacing it with
  a newer version and is not exported (`faces_local.json` in the data folder).
- **Values cannot change the SVG:** everything inserted is XML-escaped.
- **No images from outside:** `<image>` only loads embedded `data:` URIs and files from the folder of the display.
- **Checked on import:** no paths outside the folder, size limits, the design is drawn as a test before anything is
  installed.
- **This PC:** `system`, `media` and `game` only read the values in the tables above. Like all data they go into the
  picture, but never into a URL or a header.
- **No code:** no programs, no JavaScript in the SVG.

## Troubleshooting

| Symptom | Cause, remedy |
|---|---|
| Raw placeholder in the picture (`{poe.divine}`) | Unknown source ID: a typo, or the source is invalid (`deckd.log`: "Anzeige <id>: …") |
| `–` instead of a value | not loaded yet, path does not match, or the fetch failed. Put `{source.@error}` into the design. |
| Built-in clock instead of the display | SVG cannot be read, display not installed or `size` does not fit the key; message in the log |
| Import refused | The message gives the reason (missing file, invalid `id`, source, path, size) |
| Value does not change | wait for `every`; `{source.@age}` shows the age |
| Text in the wrong font | Font not installed; give fallback fonts in `font-family` |

**Status of all sources**: `GET /api/datasources` (in the browser at `http://127.0.0.1:8200/api/datasources`, after Deck
Studio has been opened there once):

```json
[{ "target": "https://…", "ok": true, "age": 3, "error": null, "busy": false, "every": 300 }]
```

**Installed displays**: `GET /api/faces` lists them with name, version, hosts, problems and `used` (number of keys). The
app shows the state of a key's sources under "Data sources" (`GET /api/faces/status?page=…&key=…`, e.g. `key=3_2`).

**Log** (`logs\deckd.log` in the data folder, partly in German): invalid sources and settings ("Anzeige <id>: …", once
per change of the files), fetch errors ("data source …", once per new message) and designs that cannot be read.

## Complete example

Exchange rates from poe.ninja (Path of Exile 1). As of 12/2026 the API returns, under `lines`, `id` and `primaryValue`
(value in Chaos Orbs) for each currency; the league names are at `https://poe.ninja/poe1/api/data/index-state`
(`economyLeagues[].name`).

`face.json`:

```json
{
  "format": 1,
  "id": "poe-currency",
  "name": "PoE currency",
  "version": "1.0.0",
  "settings": [{ "id": "league", "label": "League", "type": "text", "default": "Covens" }],
  "sources": [{
    "id": "poe",
    "type": "http-json",
    "url": "https://poe.ninja/poe1/api/economy/exchange/current/overview?league={setting.league}&type=Currency",
    "every": 300,
    "fields": {
      "divine": "lines[id=divine].primaryValue",
      "exalt": "lines[id=exalted].primaryValue",
      "change": "lines[id=divine].sparkline.totalChange"
    }
  }]
}
```

`face.svg`:

```svg
<svg xmlns="http://www.w3.org/2000/svg" width="432" height="196">
  <rect width="432" height="196" fill="#140d06"/>
  <text x="24" y="38" font-family="Segoe UI" font-size="20" fill="#c8a062">{setting.league} · {HH}:{MM}</text>
  <text x="24" y="116" font-family="Segoe UI" font-weight="700" font-size="70" fill="#ffd27a">{poe.divine|0}</text>
  <text x="26" y="144" font-family="Segoe UI" font-size="17" fill="#a08a6a">Chaos / Divine</text>
  <text x="408" y="116" text-anchor="end" font-family="Segoe UI" font-size="40" fill="#e6e6e6">{poe.exalt|2}</text>
  <text x="408" y="144" text-anchor="end" font-family="Segoe UI" font-size="17" fill="#a08a6a">Chaos / Exalt</text>
  <text x="24" y="180" font-family="Segoe UI" font-size="15" fill="#7a6a55">7 days {poe.change|1|?} % · {poe.@age|0} min ago</text>
  <text x="408" y="180" text-anchor="end" font-family="Segoe UI" font-size="13" fill="#c44">{poe.@error|}</text>
</svg>
```

Pack both files into a ZIP, change the extension to `.deckface` and load it on the wide key. The action gets
`"face": "poe-currency"`; a league other than the default is in `"settings": { "league": "…" }`.

Result: "Covens · 21:43", below it `208` in large type (Chaos per Divine) and `1.17` (Chaos per Exalt). At the bottom
are the change over 7 days and the age of the value; if there is an error, the message appears at the bottom right.

## Code

| File | Content |
|---|---|
| `crates/deckd/src/datasrc.rs` | Sources, field paths, formatting, escaping, fetching and cache (`Hub`), tests |
| `crates/deckd/src/sensors.rs`, `media.rs`, `game.rs` | Sources `system`, `media`, `game` |
| `crates/deckd/src/faces.rs` | `.deckface`: check `face.json`, load (with reloading on change), import, export, tests |
| `crates/deckd/src/clock.rs` | Filling in placeholders, built-in design, rendering |
| `crates/deckd/src/images.rs` | `render_svg_sandboxed`: resvg, images only from the folder of the display |
| `crates/deckd/src/studio.rs` | `face_action` (which action shows a display), `clock_loop` (when to draw), `face_png` (bringing display, sources and settings together), `migrate_inline_designs` |
| `crates/deckd/src/http.rs` | `GET /api/clock.png?page=&key=` (preview), `/api/clock-template.svg?size=`, `/api/datasources`, `GET /api/faces`, `/api/faces/preview.png?id=&size=`, `/api/faces/status?page=&key=`, `/api/faces/export?page=&key=`, `/api/faces/skeleton.deckface?size=`; `POST /api/faces/import?name=&replace=1`, `/api/faces/delete`, `/api/faces/refresh`, `/api/faces/open`, `/api/faces/alt?id=` (second view), `/api/pick-file` |
| `crates/studio-ui/src/faces.rs` | App: selection, settings form, state of the sources, import with question, drag & drop (`deck.rs`) |
