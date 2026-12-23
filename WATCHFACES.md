# Eigene Anzeigen: Referenz

Deck Studio kann Tasten selbst zeichnen, die breite Taste (3_2, das „kleine Fenster“) ebenso wie normale Tasten:
aus einem **SVG-Design** mit
Platzhaltern, gefüllt mit der Uhrzeit, mit **Einstellungen** und mit Werten aus **Datenquellen** (JSON oder Text, aus
dem Netz oder aus einer lokalen Datei; dazu Auslastung, Medienwiedergabe und laufendes Spiel dieses PCs). Design und Quellen stecken zusammen in einer **Anzeige-Datei** (`.deckface`),
die man importiert und weitergibt. Deck Studio liefert dafür nur das Framework, keine fertigen Anzeigen für bestimmte
Dienste.

Diese Datei beschreibt, was es gibt. Geplantes steht hier erst, wenn es gebaut ist.

(English version: [WATCHFACES.en.md](WATCHFACES.en.md))

- [Überblick](#überblick)
- [Wo eine Anzeige konfiguriert wird](#wo-eine-anzeige-konfiguriert-wird)
- [Anzeige-Datei (.deckface)](#anzeige-datei-deckface)
- [Design (SVG)](#design-svg)
- [Zweite Ansicht](#zweite-ansicht)
- [Platzhalter](#platzhalter)
- [Rechnen](#rechnen)
- [Formatierung](#formatierung)
- [Datenquellen](#datenquellen)
- [Quellen für diesen PC](#quellen-für-diesen-pc)
- [Feldpfade](#feldpfade)
- [Abruf, Cache und Fehler](#abruf-cache-und-fehler)
- [Wann neu gezeichnet wird](#wann-neu-gezeichnet-wird)
- [Sicherheit](#sicherheit)
- [Fehlersuche](#fehlersuche)
- [Vollständiges Beispiel](#vollständiges-beispiel)
- [Code](#code)

## Überblick

```
 Datenquellen ──► Feldpfade ──► Werte ─┐
 (http/Datei)     lines[id=x].y        │
                                       ├──► Platzhalter im SVG ──► resvg ──► PNG ──► Taste
 Einstellungen ────────────────────────┤    {quelle.feld|format}
 Uhrzeit ──────────────────────────────┘    {setting.name} {HH}:{MM}
```

- **Design**: ein SVG mit Platzhaltern. Es bestimmt nur das Aussehen.
- **Datenquellen**: wo die Werte herkommen und welche Felder daraus gebraucht werden.
- **Einstellungen**: Werte, die die Person selbst einträgt (z. B. ein Name in einer URL). Dasselbe Design kann so mit
  verschiedenen Einstellungen auf mehreren Seiten laufen.

## Wo eine Anzeige konfiguriert wird

Eine Taste zeigt eine Anzeige, wenn ihre Aktion eine nennt. Die breite Taste 3_2 (432 × 196) zeigt sie als ihr
kleines Fenster:

```json
{
  "type": "smallwindow",
  "mode": 3,
  "seconds": false,
  "face": "poe-currency",
  "settings": { "league": "Settlers" }
}
```

Eine normale Taste (196 × 196) mit der Aktion `face`:

```json
{ "type": "face", "seconds": false, "face": "divine-kurs", "settings": { "league": "Settlers" } }
```

| Feld | Bedeutung | in der Oberfläche |
|---|---|---|
| `mode: 3` | „Eigene Anzeige“ im kleinen Fenster (nur Taste 3_2) | Taste 3_2 → Aktion „Kleines Fenster“ → Anzeige „Eigene Anzeige“ |
| `type: "face"` | Anzeige auf einer normalen Taste | Aktion „Eigene Anzeige“ (bei Taste 3_2 wird daraus das kleine Fenster) |
| `seconds` | Sekunden zeigen, jede Sekunde neu zeichnen | „Sekunden anzeigen“ |
| `face` | ID einer [installierten Anzeige](#anzeige-datei-deckface) in der Größe der Taste; fehlt sie, zeigt die Taste die eingebaute Uhr | Klick auf eine Anzeige in der Auswahl, „Standard-Uhr“ |
| `settings` | Werte der Einstellungen, `ID → Wert`. Was fehlt, kommt aus `default` in `face.json`. | Abschnitt „Einstellungen“ |

Die Werte gehören zur Taste, nicht zur Datei: Dieselbe Anzeige kann auf zwei Tasten verschiedene Werte zeigen. Wer
eine andere Anzeige wählt, verwirft die Werte der bisherigen.

Ein **Druck auf die Taste** wechselt zur [zweiten Ansicht](#zweite-ansicht), wenn die Anzeige eine hat, und holt die
Daten ihrer Quellen sofort neu (wie „Jetzt abrufen“). Die Beschriftung einer
normalen Taste zeichnet das Gerät über das Bild; für Anzeigen bleibt sie meist leer.

**In der Oberfläche** (Aktion „Eigene Anzeige“, bei Taste 3_2 „Kleines Fenster“ → „Eigene Anzeige“):

- **Auswahl**: die installierten Anzeigen in der Größe der Taste mit Vorschau (`preview.png`, sonst das Design mit
  den Vorgaben und ohne Daten), Name, Version und abgefragten Hosts im Tooltip. Das × löscht eine Anzeige nach einem
  zweiten Klick; Tasten, die sie zeigen, fallen auf die eingebaute Uhr zurück.
- **Einstellungen**: ein Feld je Eintrag in `settings`, beschriftet mit `label`. Ein leeres Feld bedeutet die Vorgabe
  (steht grau im Feld). Bei `file` öffnet der Ordner-Knopf den Dateidialog von Windows.
- **Datenquellen**: je Quelle eine Zeile, z. B. „poe · poe.ninja … vor 3 min“ oder die Fehlermeldung, alle 5 Sekunden
  aktualisiert. Der Knopf mit dem Kreispfeil („Jetzt abrufen“) holt sofort neu, unabhängig von `every`. Quellen, die
  diesen PC lesen, zeigen „live“ und brauchen ihn nicht.
- **Anzeige laden**: die Kachel mit dem Plus in der Auswahl, für `.deckface` und SVG.
- **Zweite Ansicht**: gibt der gewählten Anzeige eine [zweite Ansicht](#zweite-ansicht), ersetzt oder entfernt sie.
- **Bearbeiten und weitergeben** (zugeklappt): „Als .deckface speichern“, „Ordner öffnen“ (der Ordner der Anzeige, zum
  Bearbeiten), „Gerüst herunterladen“ (eine leere `.deckface` zum Anfangen), „Vorlage herunterladen“ (das SVG der
  eingebauten Uhr). Gerüst und Vorlage haben die Größe der gewählten Taste.
- **Grafikkarte**: nur bei Anzeigen mit einer `system`-Quelle und nur, wenn der PC mehrere Grafikkarten hat.
- **Drag & Drop**: Eine `.deckface` auf eine Taste ziehen installiert sie und zeigt sie dort an, wenn die Größe passt.
  Sonst ist sie nur installiert, und eine Meldung sagt, für welche Tasten sie gemacht ist.

Ältere Versionen hatten das Design (`svg`) und die Quellen (`sources`) direkt in der Aktion. Deck Studio macht daraus
beim Start eine Anzeige `custom-…` und trägt sie als `face` ein.

## Anzeige-Datei (.deckface)

Eine `.deckface` ist ein ZIP mit festen Namen:

```
face.json      Beschreibung, Einstellungen, Datenquellen (Pflicht)
face.svg       Design mit Platzhaltern (Pflicht, höchstens 256 KB)
alt.svg        zweite Ansicht, ein Druck auf die Taste wechselt (optional, höchstens 256 KB)
preview.png    Bild für die Auswahl (optional, sonst wird das Design gezeichnet)
assets/…       Bilder, die face.svg mit relativem Pfad einbindet (optional)
```

Die Dateien dürfen auch in einem Ordner im ZIP liegen (`meine-anzeige/face.json` …). Andere Dateien werden beim Import
übergangen.

### face.json

```json
{
  "format": 1,
  "id": "poe-currency",
  "name": "PoE Währung",
  "author": "…",
  "version": "1.0.0",
  "size": "wide",
  "settings": [
    { "id": "league", "label": "Liga", "type": "text", "default": "Covens" }
  ],
  "sources": [ { "id": "poe", "type": "http-json", "url": "…", "fields": { … } } ]
}
```

| Feld | Pflicht | Bedeutung |
|---|---|---|
| `format` | nein | Version des Formats, zurzeit `1`. Eine höhere Zahl lehnt Deck Studio ab (braucht ein neueres Deck Studio). |
| `id` | ja | Eindeutiger Name, zugleich der Ordnername: `a-z`, `0-9`, `-`, `_`, `.`, höchstens 64 Zeichen, beginnt mit Buchstabe oder Ziffer |
| `name` | nein | Anzeigename, sonst die `id` |
| `author`, `version` | nein | frei, für die Auswahl. `version` erscheint in der Rückfrage beim Ersetzen. |
| `size` | nein | `wide` (432 × 196, Vorgabe) für die breite Taste oder `key` (196 × 196) für normale Tasten. Jede Taste zeigt nur Anzeigen ihrer Größe. |
| `settings` | nein | Liste der Einstellungen (unten) |
| `sources` | nein | Liste der [Datenquellen](#datenquellen) |

Unbekannte Felder werden ignoriert.

**Einstellungen** (`settings`):

| Feld | Bedeutung |
|---|---|
| `id` | Name im Platzhalter `{setting.id}`; Buchstaben, Ziffern, `_`, `-` |
| `label` | Beschriftung im Formular, sonst die `id` |
| `type` | `text` (Vorgabe), `number` (optional `min`, `max`, `step`), `select` (braucht `options`: Texte oder `{ "value": …, "label": "…" }`), `color` (`#rrggbb`), `file`, `secret` (Token oder Passwort, als Punkte angezeigt) |
| `default` | Wert, solange die Taste keinen eigenen hat. Bei `file` und `secret` wird er nie benutzt. |

Ein Pfad für eine `file-*`-Quelle muss aus einer Einstellung vom Typ `file` kommen, damit ihn immer die Person selbst
wählt.

### Import und Export

- **Import**: „Anzeige laden“ bei einer Taste mit eigener Anzeige oder die Datei auf die Taste
  ziehen. Deck Studio prüft die Datei, entpackt sie
  nach `faces\<id>\` im Datenordner und zeichnet das Design einmal zur Probe. Was dabei scheitert, wird nicht
  installiert, eine vorhandene Anzeige bleibt dann unverändert.
- **Gleiche `id`**: Die Oberfläche fragt, ob die installierte Anzeige ersetzt werden soll, und nennt beide Versionen.
  Ersetzt wird der ganze Ordner.
- **Einzelnes SVG**: wird zu einer Anzeige `custom-<Prüfsumme>` ohne Quellen, mit dem Dateinamen als `name`. Ein
  quadratisches SVG wird `key`, jedes andere `wide`. Dasselbe SVG ein zweites Mal ergibt dieselbe Anzeige. (Ein SVG,
  das auf eine normale Taste gezogen wird, wird deren Bild, keine Anzeige.)
- **Export**: „Als .deckface speichern“ packt die Anzeige der Taste. Die Werte der Taste werden darin zu den neuen
  `default`-Werten, außer bei `file`- und `secret`-Einstellungen (Pfade auf diesem Rechner, Tokens).
- **Entwerfen**: „Gerüst herunterladen“, importieren, „Ordner öffnen“. Ändert sich `face.svg`, `alt.svg` oder `face.json` in
  `faces\<id>\`, zeichnet Deck Studio die Taste beim nächsten Takt mit der neuen Fassung, ohne erneuten Import.

Grenzen beim Import: höchstens 500 Dateien und 5 MB entpackt, `face.svg` höchstens 256 KB, keine Pfade mit `..`
oder Laufwerksbuchstaben.

## Design (SVG)

- **Größe 432 × 196** (`size: "wide"`) **oder 196 × 196** (`size: "key"`). Andere Größen werden mit gleichem
  Seitenverhältnis eingepasst und zentriert, der Rest bleibt transparent (auf dem Gerät schwarz). Am einfachsten:
  `width="432" height="196"` bzw. `width="196" height="196"`.
- **Höchstens 256 KB**.
- Gezeichnet wird mit [resvg](https://github.com/linebender/resvg): statisches SVG 1.1 und große Teile von SVG 2,
  Verläufe, Masken, Filter, Text. **Nicht** unterstützt: JavaScript, Animationen (SMIL/CSS), `pathLength`.
- **Schriften**: alle auf dem Rechner installierten Schriften, Angabe über `font-family` wie gewohnt. Eine Liste mit
  Ausweichschriften (`font-family="Segoe UI, Arial"`) ist sinnvoll, wenn das Design weitergegeben wird.
- **Bilder** eingebettet als `data:`-URI (`<image href="data:image/png;base64,…"/>`) oder als relativer Pfad in den
  Ordner der Anzeige (`<image href="assets/hintergrund.png"/>`; PNG, JPEG, GIF, WebP, SVG). Absolute Pfade, `..` und
  URLs werden nicht geladen.
- Ist das SVG nicht lesbar oder die Anzeige nicht installiert, erscheint die eingebaute Uhr und das Protokoll meldet
  einmal „Eigene Anzeige nicht darstellbar, zeige Standard-Uhr: …“.
- Die eingebaute Vorlage gibt es unter „Vorlage herunterladen“ als Ausgangspunkt.

## Zweite Ansicht

Liegt neben `face.svg` eine `alt.svg`, hat die Anzeige zwei Ansichten: Jeder Druck auf die Taste wechselt zur anderen,
wie beim eingebauten kleinen Fenster zwischen Uhr und Statistik.

- Für `alt.svg` gilt alles, was für `face.svg` gilt: Größe, Platzhalter, Einstellungen, Bilder aus `assets/`. Quellen
  und Einstellungen aus `face.json` gelten für beide Ansichten.
- In der Oberfläche geht es ohne ZIP: Anzeige (oder ein einzelnes SVG) laden, dann bei „Zweite Ansicht“ das SVG wählen.
- Welche Ansicht zu sehen ist, merkt sich Deck Studio je Taste, bis es beendet wird. Danach beginnt jede Taste wieder
  mit `face.svg`.
- In einer Mehrfach-Aktion wechselt die Ansicht nicht.

## Platzhalter

Platzhalter stehen in geschweiften Klammern und dürfen überall im SVG stehen, in Text wie in Attributen
(`width="{x}"`, `transform="scale({x} 1)"`, `opacity="{x}"`).

### Uhrzeit und Datum

| Platzhalter | Beispiel (Mo, 7.12.2026, 14:05:03) |
|---|---|
| `{HH}` | `14` (00–23) |
| `{H}` | `14` (0–23) |
| `{hh}` | `02` (01–12) |
| `{AMPM}` | `PM` |
| `{MM}` | `05` |
| `{SS}` | `03` |
| `{:SS}` | `:03`, nur wenn „Sekunden anzeigen“ an ist, sonst leer |
| `{DAY}` | `Montag` / `Monday` (Sprache der App) |
| `{DD}` `{MO}` `{YYYY}` | `07` `12` `2026` |
| `{DATE}` | `07.12.2026` / `12/07/2026` |
| `{DAYPCT}` | `59` (wie viel Prozent des Tages vorbei sind) |
| `{DAYFRAC}` | `0.5868` (dasselbe als 0–1, z. B. für `scale()`) |

### Einstellungen

`{setting.name}` setzt den Wert der Einstellung `name` ein. Fehlt sie, erscheint `–`.

### Datenquellen

| Platzhalter | Inhalt |
|---|---|
| `{quelle.feld}` | Wert des Felds `feld` der Quelle mit der ID `quelle` |
| `{quelle.@ok}` | `1`, wenn Daten da sind und der letzte Abruf geklappt hat, sonst `0` |
| `{quelle.@age}` | Minuten seit dem letzten erfolgreichen Abruf (fehlt, solange es keinen gab) |
| `{quelle.@error}` | Fehlermeldung des letzten Abrufs (fehlt, wenn alles in Ordnung ist) |

Regeln:
- Ersetzt wird nur, was mit einer bekannten Quellen-ID oder mit `setting.` beginnt. Alles andere bleibt unverändert
  stehen. CSS wie `.a{fill:red}` ist deshalb sicher, und ein Tippfehler im Quellennamen fällt sofort auf, weil der
  Platzhalter roh im Bild steht.
- Ein Feld ohne Wert (noch nicht geladen, Pfad passt nicht) zeigt `–` oder den
  [Ersatztext](#formatierung).
- Werte werden für XML maskiert: `<`, `>`, `&` und Anführungszeichen aus den Daten können das SVG nicht verändern.

## Rechnen

`{=Ausdruck}` rechnet mit Zahlen, `+ - * /` und Klammern. Namen im Ausdruck stehen ohne Klammern:

- Daten und Einstellungen: `poe.divine`, `poe.@age`, `setting.ziel`
- Uhrzeit: `HH`, `H`, `hh`, `MM`, `SS`, `DD`, `MO`, `YYYY`, `DAYPCT`, `DAYFRAC`

| Beispiel | Ergebnis |
|---|---|
| `{=poe.divine/poe.exalt\|1}` | Exalts je Divine, eine Nachkommastelle |
| `{=(poe.jetzt-poe.vorher)/poe.vorher\|%\|1}` | Änderung in Prozent |
| `transform="rotate({=MM*6\|.} 216 98)"` | Minutenzeiger einer Analoguhr |
| `transform="rotate({=HH*30+MM/2\|.} 216 98)"` | Stundenzeiger (über 360° dreht SVG einfach weiter) |

- Hinter dem Ausdruck folgt die [Formatierung](#formatierung) wie bei anderen Platzhaltern.
- Fehlt ein Wert, ist er keine Zahl, oder wird durch 0 geteilt, erscheint der Ersatztext (Vorgabe `–`).
- In Ausdrücken darf ein Name kein `-` enthalten (`-` ist Minus). Quellen und Felder dafür ohne Bindestrich benennen.
- Text, der wie eine Zahl aussieht (`"12.5"`), zählt als Zahl.

## Formatierung

Hinter dem Namen, durch `|` getrennt. Teile lassen sich kombinieren: `{x|k|1|n/a}`.

| Teil | Wirkung | `172.53` wird zu |
|---|---|---|
| *(keiner)* | Zahl wie in den Daten | `172.53` |
| `0` … `99` | so viele Nachkommastellen, kaufmännisch gerundet | `\|0` → `173`, `\|1` → `172.5` |
| `k` | Kurzform mit k / M / B | `81234.5` → `81.2k` |
| `%` | mal 100, mit `%` | `0.256` → `25.6%` |
| `.` | Dezimalpunkt auch mit deutscher Oberfläche (für Attribute) | `\|1\|.` → `172.5` |
| `sign:A,B,C` | statt der Zahl: `A` wenn positiv, `B` wenn negativ, `C` bei 0 (ohne `C`: `A`) | `{poe.change\|sign:#4c4,#c44}` |
| `gt:N:A,B` | `A` wenn der Wert größer als `N` ist, sonst `B` | `\|gt:200:#4c4,#888` → `#888` |
| `lt:N:A,B` | `A` wenn der Wert kleiner als `N` ist, sonst `B` | `\|lt:200:tief,hoch` → `tief` |
| `path:BxH` | eine Liste von Zahlen als SVG-Pfad in einem Feld B × H (für `d`) | `[1,3,2]` → `M0,40 L100,0 L200,20` |
| anderer Text | Ersatztext, solange kein Wert da ist | `\|n/a` → `n/a` |
| *(leer)* | nichts zeigen, solange kein Wert da ist | `{x\|}` |

- Mit deutscher Oberfläche steht ein Komma statt Punkt (`172,5`). In Attributen wie `transform`, `width` oder
  `opacity` braucht SVG einen Punkt: dort `|.` anhängen. `{DAYFRAC}` hat immer einen Punkt.
- `sign:`, `gt:` und `lt:` setzen Text ein, meist eine Farbe: `fill="{poe.change|sign:#4c4,#c44}"`. Ohne Wert
  erscheint nichts oder der Ersatztext (`|sign:#4c4,#c44|#888`).
- `path:` zeichnet einen Verlauf: der kleinste Wert unten, der größte oben, der erste links, der letzte rechts.
  `null` in der Liste lässt eine Lücke im Abstand, nicht in der Linie. Gleiche Werte ergeben eine waagrechte Linie in
  der Mitte. Beispiel mit der 7-Tage-Kurve von poe.ninja:
  `<path d="{poe.verlauf|path:200x40}" transform="translate(24 120)" fill="none" stroke="#c8a062"/>` mit dem Feld
  `"verlauf": "lines[id=divine].sparkline.data"`.
- Text aus den Daten bleibt Text. Sieht er wie eine Zahl aus (`"12.5"`), wird er nur mit `0`–`99`, `k` oder `%`
  als Zahl formatiert.
- `true`/`false` erscheinen als `true`/`false`. Listen und Objekte erscheinen als JSON, gekürzt auf 200 Zeichen.

## Datenquellen

Jede Quelle ist ein Objekt in `sources` von `face.json`:

```json
{
  "id": "wetter",
  "type": "http-json",
  "url": "https://example.org/api?ort={setting.ort}",
  "every": 600,
  "fields": {
    "temp": "current.temperature",
    "text": "current.condition.text"
  }
}
```

| Feld | Pflicht | Bedeutung |
|---|---|---|
| `id` | ja | Name im Platzhalter (`{wetter.temp}`). Buchstaben, Ziffern, `_`, `-`, höchstens 40 Zeichen, nicht `setting`, eindeutig. |
| `type` | nein | `http-json` (Vorgabe), `http-text`, `file-json`, `file-text`, [`system`, `media`, `game`](#quellen-für-diesen-pc) |
| `url` | bei `http-*` | http- oder https-Adresse. Darf nur `{setting.…}`-Platzhalter enthalten. |
| `path` | bei `file-*` | muss genau ein Platzhalter `{setting.name}` sein; die Einstellung hat den Typ `file` und enthält einen absoluten Pfad |
| `exe` | nein | nur `game`: Name des Programms, das als Spiel zählt, z. B. `"{setting.spiel}"`. Leer: Deck Studio findet das Spiel selbst. |
| `headers` | nein | nur `http-*`: Objekt `Name → Wert`, z. B. `{ "Authorization": "Bearer {setting.token}" }`. Werte dürfen nur `{setting.…}`-Platzhalter enthalten. Nicht erlaubt: `Host`, `Cookie`, `Content-Length`, `Connection`, `Transfer-Encoding`, `User-Agent`, `Proxy-Authorization`. |
| `every` | nein | Abstand der Abrufe in Sekunden. `http-*`: mindestens 60, Vorgabe 300. `file-*`: mindestens 1, Vorgabe 2. `system`, `media`, `game`: mindestens 1, Vorgabe 1. |
| `fields` | nein | `Name → Feldpfad`. Namen: Buchstaben, Ziffern, `_`, `-`; nicht mit `@` beginnend. Bei `system`, `media` und `game` nicht nötig: ohne `fields` heißen die Werte wie in den Tabellen unten. |

### Typen

| Typ | liest | Daten für die Feldpfade |
|---|---|---|
| `http-json` | GET auf `url`, Antwort JSON | das JSON |
| `http-text` | GET auf `url`, Antwort Text | `{"text": "<ganzer Text>", "lines": ["<Zeile 1>", …]}` |
| `file-json` | Datei aus der Einstellung, JSON | das JSON |
| `file-text` | Datei aus der Einstellung, Text | wie `http-text` |

Es gibt bewusst keinen Typ, der ein Programm startet. Wer Daten aus einem Skript braucht, lässt das Skript selbst
laufen (Aufgabenplanung, Autostart) und eine Datei schreiben, die eine `file-json`-Quelle liest. Deck Studio liest die
Datei neu, sobald sich ihr Änderungsdatum ändert.

In URLs werden Einstellungen URL-kodiert eingesetzt (`Settlers of Kalguur` → `Settlers%20of%20Kalguur`).

## Quellen für diesen PC

Drei Typen lesen diesen PC statt eines Dokuments. Sie brauchen weder Adresse noch Skript, `{ "id": "musik", "type":
"media" }` genügt. Ihre Werte ändern sich jede Sekunde, die Taste wird dann auch ohne „Sekunden anzeigen“ neu gezeichnet.

### `system`: Auslastung

| Feld | Inhalt |
|---|---|
| `cpu`, `ram`, `gpu` | Auslastung in Prozent, 0–100 |
| `gpu_name` | Name der gemessenen Grafikkarte |

`gpu` ist wie im Task-Manager die am stärksten ausgelastete Einheit der Karte (3D, Video …). Hat der PC mehrere
Grafikkarten, z. B. eine integrierte und eine eigene, misst Deck Studio die eigene; unter „Grafikkarte“ lässt sich eine
andere wählen. Die Wahl gilt für alle Anzeigen und für die Statistik des kleinen Fensters. Nach dem Öffnen der Seite
dauert es zwei Sekunden bis zum ersten GPU-Wert.

### `media`: Medienwiedergabe

Was gerade läuft, aus der Mediensteuerung von Windows (dieselbe wie über dem Lautstärkeregler). Spotify, YouTube und
andere Seiten im Browser, VLC und die meisten Player melden sich dort von selbst. Laufen mehrere, zählt der, der gerade
spielt.

| Feld | Inhalt |
|---|---|
| `title`, `artist`, `album` | Titel, Künstler (bei YouTube der Kanal), Album |
| `app` | Programm, z. B. `Spotify`, `Chrome`, `Firefox`. Welche Seite im Browser läuft, meldet Windows nicht. |
| `playing` | `1`, wenn gerade etwas spielt, sonst `0` |
| `status` | `playing`, `paused`, `stopped`, `none` (kein Player) |
| `position`, `length` | Sekunden; `position_text`, `length_text` dasselbe als `1:27` |
| `progress` | `0`–`1`, z. B. für `scale()` |
| `cover` | Bild als `data:`-URI: `<image href="{musik.cover\|}" width="150" height="150"/>` |

Was der Player nicht meldet, fehlt (bei Livestreams z. B. Position und Länge): Ersatztext angeben, etwa
`{musik.title|Nichts läuft}`.

### `game`: laufendes Spiel

| Feld | Inhalt |
|---|---|
| `running` | `1`, solange das Spiel läuft, sonst `0` |
| `name`, `exe` | Name des Spiels (Ordner im Store, sonst der Programmname) und seiner Programmdatei |
| `time`, `hhmm` | Dauer der Sitzung als `1:02:05` und `1:02` |
| `seconds`, `minutes` | dieselbe Dauer als Zahl |
| `since` | Startzeit, `20:15` |

Als Spiel gilt ein Programm mit sichtbarem Fenster, das Windows als Spiel kennt (Game Bar), das im Ordner von
Steam, Epic, Riot, Xbox, GOG, Ubisoft oder EA liegt oder das mit RecompLauncher installiert ist. Sind es mehrere, zählt das im Vordergrund. Wird ein Spiel nicht
erkannt, hilft `exe` mit einer Einstellung, in die man den Programmnamen einträgt (`Minecraft.exe`, auch ohne `.exe`):

```json
{
  "settings": [{ "id": "spiel", "label": "Spiel (.exe)", "type": "text" }],
  "sources": [{ "id": "spiel", "type": "game", "exe": "{setting.spiel}" }]
}
```

Die Zeit zählt ab dem Start des Programms, stimmt also auch, wenn die Anzeige erst später zu sehen ist. Nach dem Ende
bleibt die letzte Sitzung stehen (`running` ist dann `0`), sofern die Anzeige sie gesehen hat.

### Beispiel: Musik und Spielzeit

Eine Anzeige für die breite Taste mit zwei Ansichten: vorn die Musik, nach einem Druck das laufende Spiel. Jeder darf
sie als Ausgangspunkt nehmen, umbauen und weitergeben (eigene `id` vergeben).

`face.json`:

```json
{
  "format": 1,
  "id": "musik-und-spiel",
  "name": "Musik und Spiel",
  "version": "1.0.0",
  "size": "wide",
  "settings": [{ "id": "farbe", "label": "Akzentfarbe", "type": "color", "default": "#8ab4ff" }],
  "sources": [
    { "id": "musik", "type": "media" },
    { "id": "spiel", "type": "game" }
  ]
}
```

`face.svg`:

```svg
<svg xmlns="http://www.w3.org/2000/svg" width="432" height="196" viewBox="0 0 432 196">
  <rect width="432" height="196" fill="#0b0d12"/>
  <image href="{musik.cover|}" x="20" y="24" width="148" height="148" preserveAspectRatio="xMidYMid slice"/>
  <g font-family="Segoe UI">
    <text x="186" y="84" font-size="27" font-weight="700" fill="#fff">{musik.title|Nichts läuft}</text>
    <text x="186" y="112" font-size="19" fill="#c3c9d6">{musik.artist|}</text>
    <text x="186" y="166" font-size="15" fill="#c3c9d6">{musik.position_text|}</text>
  </g>
  <g transform="translate(186 138) scale({musik.progress|.|0.0} 1)">
    <rect width="226" height="5" fill="{setting.farbe}"/>
  </g>
</svg>
```

`alt.svg`:

```svg
<svg xmlns="http://www.w3.org/2000/svg" width="432" height="196" viewBox="0 0 432 196">
  <rect width="432" height="196" fill="#0b0d12"/>
  <g font-family="Segoe UI">
    <text x="24" y="42" font-size="20" fill="{setting.farbe}">{spiel.name|Kein Spiel}</text>
    <text x="216" y="122" font-size="70" font-weight="700" text-anchor="middle" fill="#fff">{spiel.time|0:00}</text>
    <text x="24" y="176" font-size="15" fill="#c3c9d6">seit {spiel.since|–}</text>
  </g>
</svg>
```

Die drei Dateien in ein ZIP packen, die Endung in `.deckface` ändern und über „Anzeige laden“ installieren. Wer so eine
Anzeige weitergibt: Die drei Quellentypen und die zweite Ansicht brauchen mindestens Deck Studio 2.6.0.

## Feldpfade

| Pfad | wählt |
|---|---|
| `a.b.c` | Feld `c` in `b` in `a` |
| `liste[0]` | erstes Element |
| `liste[-1]` | letztes Element |
| `liste[name=Divine Orb]` | erstes Element, dessen Feld `name` gleich `Divine Orb` ist |
| `liste[name="Divine Orb"]` | dasselbe, Anführungszeichen sind optional |
| `liste[id=3]` | Vergleich mit Zahlen und `true`/`false` geht auch |
| `liste[id=divine].preis.wert` | danach weiter in das gefundene Element |
| `liste#` | Anzahl der Elemente (auch bei Objekten: Anzahl der Felder) |

Zum Finden der Pfade die Adresse im Browser öffnen (Firefox und Chrome zeigen JSON lesbar an). Passt ein Pfad nicht,
bleibt das Feld leer, siehe [Fehlersuche](#fehlersuche).

## Abruf, Cache und Fehler

- Abgerufen wird nur, was gerade gezeichnet wird: die Anzeige auf der aktuellen Seite des Geräts oder in der
  Vorschau des Editors. Wird eine Quelle 2 Minuten lang nicht gebraucht, ruht sie. Nach einer Stunde wird sie
  vergessen.
- Der erste Abruf beginnt innerhalb einer Sekunde, danach alle `every` Sekunden.
- Gleiche Quellen (gleicher Typ, gleiche aufgelöste URL oder Datei) werden einmal abgerufen, auch wenn mehrere
  Anzeigen sie nutzen. Es gilt das kürzeste `every`.
- **Fehler** (nicht erreichbar, HTTP-Status außer 2xx, kein gültiges JSON): Der letzte gute Wert bleibt stehen,
  `@ok` wird `0`, `@error` enthält die Meldung. Der nächste Versuch kommt nach `every × 2`, dann `× 4`, höchstens `× 8`.
  Nach einem Erfolg gilt wieder `every`.
- Grenzen: 10 s Zeitlimit, höchstens 2 MB Antwort, höchstens 5 Weiterleitungen, nur GET, keine Cookies,
  User-Agent `DeckStudio/<version>`.

## Wann neu gezeichnet wird

Jede Taste der aktuellen Seite mit einer Anzeige wird neu gezeichnet und als Teil-Update (nur die Tasten, deren Bild
sich geändert hat; ~16 KB für die breite Taste) gesendet:

- jede Sekunde, wenn „Sekunden anzeigen“ an ist,
- sonst zu jeder vollen Minute,
- sobald eine Quelle neue Daten oder einen neuen Fehler hat (innerhalb einer Sekunde),
- wenn die Seite gesendet wird (Seitenwechsel, Änderung im Editor).

Die Vorschau im Editor lädt das Bild im selben Takt nach.

## Sicherheit

Designs und Quellenbeschreibungen können von anderen stammen. Deshalb gilt:

- **Nichts fließt ab:** URLs und Header enthalten nur Einstellungen, nie Daten aus Quellen oder Dateien. Eine
  Anzeige kann keine lokale Datei lesen und an einen Server schicken.
- **Tokens bleiben hier:** `secret`-Einstellungen haben keine Vorgabe aus der Datei, kommen nicht in den Export, und
  Protokoll, Fehlermeldungen und `/api/datasources` zeigen URLs ohne Query (dort stehen oft Schlüssel). Gespeichert
  wird der Wert wie alle Einstellungen im Klartext in `config.json`.
- **Dateien nur nach Wahl der Person:** `file-*`-Quellen lesen ausschließlich den Pfad aus einer Einstellung.
- **Lokales Netz nur nach Freigabe:** Geräte im eigenen Netz (`localhost`, `192.168.…`, `10.…`, `*.local`, `*.lan`,
  Namen ohne Punkt wie `nas` usw.) erreicht eine Anzeige erst, wenn die Person es für diese Anzeige erlaubt:
  Schalter **Lokales Netz** unter „Datenquellen“. Ohne Freigabe meldet die Quelle „Lokale Adresse – für diese Anzeige
  nicht freigegeben“. Geprüft wird beim Verbinden: Auch ein öffentlicher Name, der ins lokale Netz zeigt, und eine
  Weiterleitung von einem öffentlichen Server dorthin werden abgewiesen. Die Freigabe gilt für alle Tasten mit der
  Anzeige, bleibt beim Ersetzen durch eine neuere Version erhalten und wird nicht exportiert
  (`faces_local.json` im Datenordner).
- **Werte können das SVG nicht verändern:** alles Eingesetzte ist XML-maskiert.
- **Keine Bilder von außen:** `<image>` lädt nur eingebettete `data:`-URIs und Dateien aus dem Ordner der Anzeige.
- **Import geprüft:** keine Pfade außerhalb des Ordners, Größengrenzen, Design zur Probe gezeichnet, bevor etwas
  installiert wird.
- **Dieser PC:** `system`, `media` und `game` lesen nur die Werte aus den Tabellen oben. Wie alle Daten kommen sie ins
  Bild, aber nie in eine URL oder einen Header.
- **Kein Code:** keine Programme, kein JavaScript im SVG.

## Fehlersuche

| Symptom | Ursache, Abhilfe |
|---|---|
| Platzhalter steht roh im Bild (`{poe.divine}`) | Quellen-ID unbekannt: Tippfehler, oder die Quelle ist ungültig (`deckd.log`: „Anzeige <id>: …“) |
| `–` statt Wert | noch nicht geladen, Pfad passt nicht, oder Abruf fehlgeschlagen. `{quelle.@error}` ins Design setzen. |
| eingebaute Uhr statt der Anzeige | SVG nicht lesbar, Anzeige nicht installiert oder `size` passt nicht zur Taste; Meldung im Protokoll |
| Import abgelehnt | Die Meldung nennt den Grund (fehlende Datei, ungültige `id`, Quelle, Pfad, Größe) |
| Wert ändert sich nicht | `every` abwarten; `{quelle.@age}` zeigt das Alter |
| Text in falscher Schrift | Schrift nicht installiert; Ausweichschriften in `font-family` angeben |

**Status aller Quellen**: `GET /api/datasources` (im Browser unter `http://127.0.0.1:8200/api/datasources`, nachdem
Deck Studio dort einmal geöffnet war):

```json
[{ "target": "https://…", "ok": true, "age": 3, "error": null, "busy": false, "every": 300 }]
```

**Installierte Anzeigen**: `GET /api/faces` listet sie mit Name, Version, abgefragten Hosts, Problemen und `used`
(Zahl der Tasten). Den Zustand der Quellen einer Taste zeigt die Oberfläche unter „Datenquellen“
(`GET /api/faces/status?page=…&key=…`, z. B. `key=3_2`).

**Protokoll** (`logs\deckd.log` im Datenordner): ungültige Quellen und Einstellungen („Anzeige <id>: …“, einmal pro
Änderung der Dateien),
Abruffehler („data source …“, einmal pro neuer Meldung) und nicht lesbare Designs.

## Vollständiges Beispiel

Währungskurse von poe.ninja (Path of Exile 1). Stand 12/2026: Die API liefert unter `lines` je Währung `id` und
`primaryValue` (Wert in Chaos Orbs); die Liga-Namen stehen unter `https://poe.ninja/poe1/api/data/index-state`
(`economyLeagues[].name`).

`face.json`:

```json
{
  "format": 1,
  "id": "poe-currency",
  "name": "PoE Währung",
  "version": "1.0.0",
  "settings": [{ "id": "league", "label": "Liga", "type": "text", "default": "Covens" }],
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
  <text x="24" y="180" font-family="Segoe UI" font-size="15" fill="#7a6a55">7 Tage {poe.change|1|?} % · vor {poe.@age|0} min</text>
  <text x="408" y="180" text-anchor="end" font-family="Segoe UI" font-size="13" fill="#c44">{poe.@error|}</text>
</svg>
```

Beide Dateien in ein ZIP packen, die Endung in `.deckface` ändern und bei der breiten Taste laden. Die Aktion
bekommt `"face": "poe-currency"`; eine andere Liga als die Vorgabe steht in `"settings": { "league": "…" }`.

Ergebnis: „Covens · 21:43“, darunter groß `208` (Chaos je Divine) und `1.17` (Chaos je Exalt). Unten stehen die
Änderung über 7 Tage und das Alter des Werts; bei einem Fehler erscheint rechts unten die Meldung.

## Code

| Datei | Inhalt |
|---|---|
| `crates/deckd/src/datasrc.rs` | Quellen, Feldpfade, Formatierung, Maskierung, Abruf und Cache (`Hub`), Tests |
| `crates/deckd/src/sensors.rs`, `media.rs`, `game.rs` | Quellen `system`, `media`, `game` |
| `crates/deckd/src/faces.rs` | `.deckface`: `face.json` prüfen, laden (mit Neuladen bei Änderung), Import, Export, Tests |
| `crates/deckd/src/clock.rs` | Platzhalter einsetzen, eingebautes Design, Rendern |
| `crates/deckd/src/images.rs` | `render_svg_sandboxed`: resvg, Bilder nur aus dem Ordner der Anzeige |
| `crates/deckd/src/studio.rs` | `face_action` (welche Aktion eine Anzeige zeigt), `clock_loop` (wann gezeichnet wird), `face_png` (Anzeige, Quellen und Einstellungen zusammenführen), `migrate_inline_designs` |
| `crates/deckd/src/http.rs` | `GET /api/clock.png?page=&key=` (Vorschau), `/api/clock-template.svg?size=`, `/api/datasources`, `GET /api/faces`, `/api/faces/preview.png?id=&size=`, `/api/faces/status?page=&key=`, `/api/faces/export?page=&key=`, `/api/faces/skeleton.deckface?size=`; `POST /api/faces/import?name=&replace=1`, `/api/faces/delete`, `/api/faces/refresh`, `/api/faces/open`, `/api/faces/alt?id=` (zweite Ansicht), `/api/pick-file` |
| `crates/studio-ui/src/faces.rs` | Oberfläche: Auswahl, Einstellungsformular, Quellenstatus, Import mit Rückfrage, Drag & Drop (`deck.rs`) |
