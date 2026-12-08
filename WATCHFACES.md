# Eigene Anzeigen: Referenz

Deck Studio kann die breite Taste (3_2, das „kleine Fenster“) selbst zeichnen: aus einem **SVG-Design** mit
Platzhaltern, gefüllt mit der Uhrzeit, mit **Einstellungen** und mit Werten aus **Datenquellen** (JSON oder Text, aus
dem Netz oder aus einer lokalen Datei). Deck Studio liefert dafür nur das Framework, keine fertigen Anzeigen für
bestimmte Dienste.

Diese Datei beschreibt, was es gibt. Was geplant ist (eigenes Dateiformat `.deckface`, Import, Oberfläche für Quellen
und Einstellungen, normale Tasten), steht hier erst, wenn es gebaut ist.

- [Überblick](#überblick)
- [Wo eine Anzeige konfiguriert wird](#wo-eine-anzeige-konfiguriert-wird)
- [Design (SVG)](#design-svg)
- [Platzhalter](#platzhalter)
- [Formatierung](#formatierung)
- [Datenquellen](#datenquellen)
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
                                       ├──► Platzhalter im SVG ──► resvg ──► PNG 432×196 ──► Taste 3_2
 Einstellungen ────────────────────────┤    {quelle.feld|format}
 Uhrzeit ──────────────────────────────┘    {setting.name} {HH}:{MM}
```

- **Design**: ein SVG mit Platzhaltern. Es bestimmt nur das Aussehen.
- **Datenquellen**: wo die Werte herkommen und welche Felder daraus gebraucht werden.
- **Einstellungen**: Werte, die die Person selbst einträgt (z. B. ein Name in einer URL). Dasselbe Design kann so mit
  verschiedenen Einstellungen auf mehreren Seiten laufen.

## Wo eine Anzeige konfiguriert wird

Eine Anzeige ist die Aktion der breiten Taste 3_2:

```json
{
  "type": "smallwindow",
  "mode": 3,
  "seconds": false,
  "svg": "<svg …>…</svg>",
  "settings": { "name": "Wert" },
  "sources": [ { "id": "…", "type": "http-json", "url": "…", "fields": { … } } ]
}
```

| Feld | Bedeutung | in der Oberfläche |
|---|---|---|
| `mode: 3` | „Eigene Uhr“ im kleinen Fenster | Taste 3_2 → Aktion „Kleines Fenster“ → Anzeige „Eigene Uhr“ |
| `seconds` | Sekunden zeigen, jede Sekunde neu zeichnen | „Sekunden anzeigen“ |
| `svg` | das Design; fehlt es, wird das eingebaute gezeigt | „Eigenes Design laden (SVG) …“, „Standard-Design“ |
| `settings` | Objekt `Name → Wert` | noch nicht |
| `sources` | Liste von [Datenquellen](#datenquellen) | noch nicht |

`settings` und `sources` lassen sich bis auf Weiteres nur direkt in der Konfiguration setzen:
Deck Studio beenden, in `%LOCALAPPDATA%\DeckStudio\config.json` unter
`pages → <Seiten-ID> → keys → "3_2" → action` eintragen, Deck Studio starten. Die Seiten-ID steht in derselben Datei
unter `profiles → <Profil> → pages`.

## Design (SVG)

- **Größe 432 × 196.** Andere Größen werden mit gleichem Seitenverhältnis eingepasst und zentriert, der Rest bleibt
  transparent (auf dem Gerät schwarz). Am einfachsten: `width="432" height="196"` oder `viewBox="0 0 432 196"`.
- **Höchstens 256 KB** beim Laden über die Oberfläche.
- Gezeichnet wird mit [resvg](https://github.com/linebender/resvg): statisches SVG 1.1 und große Teile von SVG 2,
  Verläufe, Masken, Filter, Text. **Nicht** unterstützt: JavaScript, Animationen (SMIL/CSS), `pathLength`.
- **Schriften**: alle auf dem Rechner installierten Schriften, Angabe über `font-family` wie gewohnt. Eine Liste mit
  Ausweichschriften (`font-family="Segoe UI, Arial"`) ist sinnvoll, wenn das Design weitergegeben wird.
- **Bilder** nur eingebettet als `data:`-URI (`<image href="data:image/png;base64,…"/>`). Verweise auf Dateien oder
  URLs werden nicht geladen.
- Ist das SVG nicht lesbar, erscheint das eingebaute Design und das Protokoll meldet einmal
  „Eigenes Uhr-Design nicht lesbar, zeige Standard: …“.
- Die eingebaute Vorlage gibt es unter „Vorlage herunterladen“ als Ausgangspunkt.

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

## Formatierung

Hinter dem Namen, durch `|` getrennt. Teile lassen sich kombinieren: `{x|k|1|n/a}`.

| Teil | Wirkung | `172.53` wird zu |
|---|---|---|
| *(keiner)* | Zahl wie in den Daten | `172.53` |
| `0` … `99` | so viele Nachkommastellen, kaufmännisch gerundet | `\|0` → `173`, `\|1` → `172.5` |
| `k` | Kurzform mit k / M / B | `81234.5` → `81.2k` |
| `%` | mal 100, mit `%` | `0.256` → `25.6%` |
| anderer Text | Ersatztext, solange kein Wert da ist | `\|n/a` → `n/a` |
| *(leer)* | nichts zeigen, solange kein Wert da ist | `{x\|}` |

- Mit deutscher Oberfläche steht ein Komma statt Punkt (`172,5`).
- Text aus den Daten bleibt Text. Sieht er wie eine Zahl aus (`"12.5"`), wird er nur mit `0`–`99`, `k` oder `%`
  als Zahl formatiert.
- `true`/`false` erscheinen als `true`/`false`. Listen und Objekte erscheinen als JSON, gekürzt auf 200 Zeichen.

## Datenquellen

Jede Quelle ist ein Objekt in `sources`:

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
| `type` | nein | `http-json` (Vorgabe), `http-text`, `file-json`, `file-text` |
| `url` | bei `http-*` | http- oder https-Adresse. Darf nur `{setting.…}`-Platzhalter enthalten. |
| `path` | bei `file-*` | muss genau ein Platzhalter `{setting.name}` sein; die Einstellung enthält einen absoluten Pfad |
| `every` | nein | Abstand der Abrufe in Sekunden. `http-*`: mindestens 60, Vorgabe 300. `file-*`: mindestens 1, Vorgabe 2. |
| `fields` | nein | `Name → Feldpfad`. Namen: Buchstaben, Ziffern, `_`, `-`; nicht mit `@` beginnend. |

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

Die Taste 3_2 wird neu gezeichnet und als Teil-Update (~16 KB, nur diese Taste) gesendet:

- jede Sekunde, wenn „Sekunden anzeigen“ an ist,
- sonst zu jeder vollen Minute,
- sobald eine Quelle neue Daten oder einen neuen Fehler hat (innerhalb einer Sekunde),
- wenn die Seite gesendet wird (Seitenwechsel, Änderung im Editor).

Die Vorschau im Editor lädt das Bild im selben Takt nach.

## Sicherheit

Designs und Quellenbeschreibungen können von anderen stammen. Deshalb gilt:

- **Nichts fließt ab:** URLs enthalten nur Einstellungen, nie Daten aus Quellen oder Dateien. Eine Anzeige kann
  keine lokale Datei lesen und an einen Server schicken.
- **Dateien nur nach Wahl der Person:** `file-*`-Quellen lesen ausschließlich den Pfad aus einer Einstellung.
- **Werte können das SVG nicht verändern:** alles Eingesetzte ist XML-maskiert.
- **Keine Bilder von außen:** `<image>` lädt nur eingebettete `data:`-URIs.
- **Kein Code:** keine Programme, kein JavaScript im SVG.

## Fehlersuche

| Symptom | Ursache, Abhilfe |
|---|---|
| Platzhalter steht roh im Bild (`{poe.divine}`) | Quellen-ID unbekannt: Tippfehler, oder die Quelle ist ungültig (`deckd.log`: „Datenquellen: …“) |
| `–` statt Wert | noch nicht geladen, Pfad passt nicht, oder Abruf fehlgeschlagen. `{quelle.@error}` ins Design setzen. |
| eingebautes Design statt des eigenen | SVG nicht lesbar, Meldung im Protokoll |
| Wert ändert sich nicht | `every` abwarten; `{quelle.@age}` zeigt das Alter |
| Text in falscher Schrift | Schrift nicht installiert; Ausweichschriften in `font-family` angeben |

**Status aller Quellen**: `GET /api/datasources` (im Browser unter `http://127.0.0.1:8200/api/datasources`, nachdem
Deck Studio dort einmal geöffnet war):

```json
[{ "target": "https://…", "ok": true, "age": 3, "error": null, "busy": false, "every": 300 }]
```

**Protokoll** (`logs\deckd.log` im Datenordner): ungültige Quellen („Datenquellen: …“, einmal pro Änderung),
Abruffehler („data source …“, einmal pro neuer Meldung) und nicht lesbare Designs.

## Vollständiges Beispiel

Währungskurse von poe.ninja (Path of Exile 1). Stand 12/2026: Die API liefert unter `lines` je Währung `id` und
`primaryValue` (Wert in Chaos Orbs); die Liga-Namen stehen unter `https://poe.ninja/poe1/api/data/index-state`
(`economyLeagues[].name`).

```json
{
  "type": "smallwindow",
  "mode": 3,
  "seconds": false,
  "settings": { "league": "Covens" },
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
  }],
  "svg": "<svg …> (siehe unten, als JSON-String) </svg>"
}
```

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

Ergebnis: „Covens · 21:43“, darunter groß `208` (Chaos je Divine) und `1.17` (Chaos je Exalt). Unten stehen die
Änderung über 7 Tage und das Alter des Werts; bei einem Fehler erscheint rechts unten die Meldung.

## Code

| Datei | Inhalt |
|---|---|
| `crates/deckd/src/datasrc.rs` | Quellen, Feldpfade, Formatierung, Maskierung, Abruf und Cache (`Hub`), Tests |
| `crates/deckd/src/clock.rs` | Platzhalter einsetzen, eingebautes Design, Rendern |
| `crates/deckd/src/images.rs` | `render_svg_sandboxed`: resvg ohne Zugriff auf Dateien und URLs |
| `crates/deckd/src/studio.rs` | `clock_loop` (wann gezeichnet wird), `own_clock_png` (Quellen + Einstellungen zusammenführen) |
| `crates/deckd/src/http.rs` | `GET /api/clock.png` (Vorschau), `/api/clock-template.svg`, `/api/datasources` |
