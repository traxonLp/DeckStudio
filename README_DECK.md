# Deck Studio: Ulanzi D200 ohne Ulanzi Studio

Spricht das D200 direkt über USB-HID an und ersetzt Ulanzi Studio: Profile, Seiten, Ordner,
Aktionen, Helligkeit, kleines Fenster (Uhr/Statistik/Bild) und automatischer Profilwechsel pro App.

(English version: [README_DECK.en.md](README_DECK.en.md))

## Start

`DeckStudio-Setup.exe` aus dem neuesten Release ausführen (ohne Adminrechte): Sprache wählen, **Installieren**,
danach **Starten**. `/S` installiert ohne Fenster, `/P` mit Fortschritt, aber ohne Klick (so nutzt es das
Self-Update). Das Setup installiert die
App und den Hintergrunddienst `deckd`, der ab dann bei der Anmeldung startet (Symbol im Infobereich, Autostart
über `HKCU\…\Run`; ausschalten unter **Über Deck Studio → Autostart**, das bleibt auch nach Updates aus). Der Startmenü-Eintrag oder ein Klick auf das Symbol öffnet das Fenster; dieselbe
Oberfläche gibt es im Browser unter `http://127.0.0.1:8200`. Node.js für die Plugins ist dabei.

Das Setup ist noch nicht signiert. Beim ersten Start kann Windows deshalb „Der Computer wurde durch Windows geschützt“
zeigen: **Weitere Informationen** (dann steht dort `DeckStudio-Setup.exe` und „Unbekannter Herausgeber“), danach
**Trotzdem ausführen**. Das ist nur einmal nötig: Updates lädt Deck Studio selbst und prüft sie gegen seinen
eingebauten Schlüssel, SmartScreen fragt dabei nicht mehr.

Ulanzi Studio muss beendet sein (beide Programme würden sich um das Display streiten; Deck Studio
wartet automatisch, solange `UlanziDeck.exe` läuft). **Importieren → Ulanzi-Profile** übernimmt alle
Profile aus `%APPDATA%\Ulanzi\UlanziDeck\ProfilesV2`; **Profil-Datei** importiert `.ulanziDeckProfile`,
**Generator-ZIP** legt die Tastenbilder eines Generator-ZIPs auf die aktuelle Seite.

Daten: `%LOCALAPPDATA%\DeckStudio\` (`config.json`, `icons\`, `plugins\`, `iconpacks\`, `wallpapers\`, `logs\`).
Ein Update tauscht nur den Programmordner. Beim Deinstallieren bleiben die Daten, außer man wählt sie zum Löschen aus.

**Daten aus Deck Studio 1.x (Python) übernehmen:** Deck Studio über das Symbol im Infobereich beenden, dann im
Programmordner `deckd.exe --import-legacy "<alter Ordner>\deck_data"` starten. Kopiert Konfiguration, Icons, Plugins,
Icon-Pakete und Wallpaper; der alte Ordner bleibt unverändert.

**Selbst bauen:** `tools/build-installer.ps1` (Voraussetzungen stehen im Kopf des Skripts). Zum Entwickeln reicht
`trunk build --release` in `crates/studio-ui`, dann `cargo run -p deckd`.

## Wallpaper-Bibliothek

Jedes Wallpaper aus dem Generator („Auf Deck legen“ oder „In Bibliothek“) und jedes importierte Generator-ZIP
landet in einem eigenen Ordner unter `wallpapers\<Name>\` im Datenordner: die 14 Tastenbilder (`key_01_r1c1.png` …
`key_14_r3c4-5.png`), `preview.png` und `meta.json`. Gleiche Bilder werden nicht doppelt abgelegt.
Im Tab **Seite** zeigt der Bereich **Wallpaper** alle Einträge; ein Klick legt eines auf die Seite
(bei einer Seite mit Bildern ein zweiter Klick zur Bestätigung). Beschriftungen und Aktionen bleiben.
**Seite speichern** legt die Bilder der aktuellen Seite als Wallpaper ab.

**Animierte Wallpaper:** Ist das Bild im Generator ein animiertes GIF oder WebP, zeigt die Vorschau das erste Frame
(Anzeige „Bild … · ▶ Frames“). Beim Speichern („Auf Deck legen“, „In Bibliothek“) rendert deckd jedes Frame mit Icons
und Beschriftungen und legt jede Taste als animiertes WebP ab (`key_01_r1c1.webp` …). Am D200 geprüft:
- Das Gerät spielt animierte WebPs selbst, bis 300 KB pro Taste wie bei GIFs (295 KB läuft, 310 KB zeigt ein gelbes „?“).
  WebP braucht für Bildinhalte etwa ein Zwanzigstel der Größe eines GIFs.
- Jede Taste läuft mit eigener Uhr. Damit die Tasten im Takt bleiben, dauert jedes Frame gleich lang, auf allen Tasten
  (libwebps eigener Encoder fasst gleiche Frames zu längeren zusammen, dann laufen die Tasten auseinander). deckd setzt
  die Datei deshalb selbst zusammen: nur der geänderte Ausschnitt pro Frame, ein unverändertes Frame ist ein
  durchsichtiges Pixel.
- Bis 15 fps: Das lief auf allen 14 Tasten gleichmäßig, selbst wenn sich jeder Pixel jeder Taste ändert. 20 fps
  stockt bei voller Bewegung und ist schon bei einem Drittel davon grenzwertig: Die Grenze ist die Bildrate, nicht die
  Pixelmenge. Langsamere Quellen behalten ihr Tempo (ein GIF mit 100 ms pro Frame bleibt bei 100 ms). Clips über 8 s
  bekommen längere Frames, statt abgeschnitten zu werden.
- Passt eine Taste nicht, sinkt erst die Qualität (80 … 40), dann lassen alle Tasten gemeinsam Frames aus.
- Die untere Reihe läuft manchmal leicht versetzt, unabhängig von Last, Reihenfolge und Keep-alive (vermutlich Firmware).

Das Werkzeug dafür: `cargo run -p d200-hid --example image-probe -- <ordner>` legt Dateien `<spalte>_<zeile>__<text>.<ext>`
unverändert auf die Tasten (Deck Studio vorher beenden).

Wallpaper aus dem Generator speichern zusätzlich ihre Komposition (`project.json`: Bild, Ausschnitt, Icons, Texte).
Der Stift an der Karte öffnet sie wieder im Generator; **Aktualisieren** ersetzt das Wallpaper und zieht alle Seiten
nach, auf denen es liegt (Tasten, deren Bild seitdem von Hand geändert wurde, bleiben). Nach dem Speichern bearbeitet
der Generator dieses Wallpaper weiter, bis ein neues Bild geladen oder die Markierung mit ✕ gelöst wird.

## Aktionen

Tastenkombination (`Win+Shift+S`, `Ctrl+F2`, `Alt+NumPad 1`), Medien, Programm/Datei/.url öffnen
(mit Argumenten), Spiel starten, Website, Text tippen (inkl. Emoji), Befehl, Ordner/zurück, Seite vor/zurück,
Seitenanzeige, Profil wechseln, Helligkeit, kleines Fenster, plus alle Aktionen installierter Ulanzi-Plugins.

**Spiel starten:** Liste der installierten Spiele aus Steam, Epic Games, GOG und RecompLauncher sowie
der Minecraft-Instanzen von Prism Launcher. Bild und Name kommen auf die Taste, ein eigenes Bild, ein eigener Text und das Wallpaper bleiben (**Bild des Spiels** übernimmt das Bild trotzdem). Läuft das
Spiel schon, kommt es in den Vordergrund. Spiele anderer Launcher (Xbox, Ubisoft, EA, Riot) gehen über Programm öffnen.
Im Profil lässt sich ein Spiel auch als App wählen, dann wechselt das Deck beim Spielen von selbst auf dieses Profil (nicht
bei Prism-Instanzen, sie laufen alle im selben Java).

**Mehrfachaktion:** mehrere Aktionen auf einer Taste, von oben nach unten ausgeführt. **Pause** wartet bis zu 60 s, etwa
bis ein Programm offen ist; dazu kommt der einstellbare Abstand zwischen den Schritten. Ein zweiter Druck auf die Taste
stoppt den Ablauf. Schlägt ein Schritt fehl, laufen die übrigen weiter, der Editor zeigt die Meldung am Schritt.
Plugin-Aktionen können noch keine Schritte sein.

**Eigene Anzeige** (kleines Fenster, Anzeige „Eigene Anzeige“): Deck Studio zeichnet die breite Taste selbst, aus einem
SVG-Design mit Platzhaltern für Uhrzeit, Einstellungen und Werte aus Datenquellen (JSON oder Text aus dem Netz oder aus
einer Datei, Auslastung des PCs, laufende Musik oder Videos, Spielzeit des laufenden Spiels). Mit einem zweiten Design
wechselt ein Druck auf die Taste zwischen beiden. Gesendet wird jede Minute, mit „Sekunden anzeigen“ jede Sekunde, und sobald neue Daten da sind (nur diese
Taste, ohne Flackern). Alles Weitere: [WATCHFACES.md](WATCHFACES.md).

## Ulanzi-Plugins und Marketplace

Deck Studio ist ein Plugin-Host nach dem Ulanzi-JS-Plugin-Protokoll (WebSocket `ws://127.0.0.1:3906`).
Plugins aus `%APPDATA%\Ulanzi\UlanziDeck\Plugins` und `plugins\` im Datenordner werden beim Start geladen:
`.js` mit dem mitinstallierten Node (sonst dem von Ulanzi Studio oder `node` aus PATH): `node <CodePath> 127.0.0.1 <port> <sprache>`,
`.html` läuft unsichtbar in Edge (headless). Einstellungsseiten (Property Inspector) erscheinen im Editor.
Unterstützt: `add`, `setactive`, `keydown`/`run`/`keyup`, `clear`, `paramfromapp`/`paramfromplugin`,
`state` (Status, Base64, Pfad, animiertes GIF, Text), `setState`/`setTitle`/`setImage`, (Global-)Settings,
`sendToPlugin`/`sendToPropertyInspector`, `toast`, `openurl`, `openview`, `hotkey`, `selectdialog`.
Plugin-Logs: `logs\` im Datenordner. Die in Ulanzi Studio eingebauten System-Plugins (OBS, Lightmaster, TC002) haben
keinen eigenen Code und laufen deshalb nicht.

**Marketplace**: öffentlicher Katalog `www.ulanzistudio.com/product/list` (Plugins, Profile, Icon-Pakete).
Plugins landen in `plugins\`, Profile werden importiert, Icon-Pakete in `iconpacks\`
(Link „Icon-Paket“ im Tasten-Editor).

## Tastenbilder als WebP

Standbilder gehen als WebP (Qualität 90) statt PNG ans Deck. Gemessen an einer Wallpaper-Seite: 112 statt 602 KB, 34 statt 103 ms Sendezeit. Gespeicherte Bilder bleiben unverändert, animierte Tasten sind nicht betroffen; ist das PNG kleiner, wird es gesendet. Abschalten: **Über Deck Studio → WebP-Bilder** (`experiments.webp` in der `config.json`; in 2.7.0 war das noch ein Experiment).

Experimentelle Versionen haben links zusätzlich den Reiter **Experimente** mit Einstellungen, die noch erprobt werden.

## Deck-Studio-Updates

Deck Studio aktualisiert sich selbst aus den Releases von [github.com/traxonLp/DeckStudio](https://github.com/traxonLp/DeckStudio) (`REPO` in `crates/deckd/src/selfupdate.rs`).
Die Prüfung läuft mit den Hersteller-Updates (beim Start nach 20 s, dann alle 6 Stunden, oder „Jetzt prüfen“). Ein offenes Update zeigt der Punkt am Symbol **Über Deck Studio**; dort öffnet der Button **Updates** das Update-Fenster.

**Aktualisieren** neben Deck Studio lädt `DeckStudio-Setup.exe` und die Signatur (`.sig`) aus dem neuesten Release, prüft
die SHA-256-Summe, die GitHub angibt, und die Signatur gegen den Schlüssel, der in deckd eingebaut ist. Das Setup der
laufenden Version legt es als `updates\previous-setup.exe` ab, dann installiert das neue Setup ohne Rückfragen (`/P`, nur
mit Fortschrittsfenster) und startet deckd neu. Die Seite lädt danach von selbst. Die Daten werden nie angefasst.

- Stürzt die neue Version gleich nach dem Update wiederholt ab, installiert deckd die Vorversion wieder (`updates\pending.json`).
- **Zurück zu …** im Update-Fenster spielt die gesicherte Vorversion jederzeit wieder ein.

**Update-Kanäle:** Ab Werk kommen nur stabile Versionen. Mit **Experimentelle Versionen** im Update-Fenster
(`update_channel` in der `config.json`: `stable` oder `experimental`) nimmt Deck Studio die höchste Version aus allen
Releases, auch Pre-Releases. `2.7.0-experimental.2` ist neuer als `2.7.0-experimental.1`, das fertige `2.7.0` neuer als
beide. Wer eine experimentelle Version nutzt und zurück auf stabil stellt, kann mit **Zu Stable wechseln** gleich die
aktuelle stabile Version installieren. Damit das geht, muss eine stabile Version die `config.json` der experimentellen
lesen können. Ohne eigene Wahl gilt der Kanal, aus dem die installierte Version stammt.

**Neue Version veröffentlichen:** `version` unter `[workspace.package]` in `Cargo.toml` hochzählen, committen, dann

```powershell
git tag v2.0.0
git push origin main --tags
```

Die GitHub Action `.github/workflows/release-app.yml` prüft, dass Tag und Version passen, baut und signiert den Installer,
testet Installation und Deinstallation und legt das Release an (Notizen aus den Commits; im Release auf GitHub
nachbearbeitbar, sie erscheinen im Update-Fenster). Versionen mit `-` werden Pre-Releases und
gehen nur an den experimentellen Kanal: auf dem Branch `experimental` `version = "2.8.0-experimental.1"` setzen und
`v2.8.0-experimental.1` taggen. Stabile Versionen kommen von `main`.

## Hersteller-Updates

Deck Studio prüft beim Start (nach 20 s) und danach alle 6 Stunden dieselben Ulanzi-Server wie Ulanzi Studio. Der Button **Updates** unter **Über Deck Studio** zeigt, wie viele Updates offen sind.

- **Plugins**: Die installierten Versionen werden mit dem Marketplace verglichen. Neuere Versionen werden automatisch installiert (abschaltbar). Dabei wird das laufende Plugin gestoppt, der Ordner getauscht und das neue Plugin gestartet. Schlägt das fehl, läuft die alte Version weiter.
- **Ulanzi Studio**: `GET /deck/software?os=Windows&ver=…`. Ist eine neue Version da, lädt ein Klick den offiziellen Installer von `cdn.ulanzistudio.com` nach `downloads\` im Datenordner, prüft die MD5-Summe und startet ihn (mit UAC-Abfrage).
- **D200-Firmware**: `GET /deck/firmware?pid=d200&ver=…`. Ulanzi Studio bringt die Firmware selbst mit (`defProfile/D200/bin/01` = App, `bin/02/01` = Systemimage) und spielt sie auf, sobald das Gerät verbunden ist. Deck Studio schreibt keine Firmware: Der Übertragungsbefehl ist nicht dokumentiert, und ein falscher Versuch könnte das Gerät unbrauchbar machen. „Über Ulanzi Studio prüfen“ startet Ulanzi Studio. Deck Studio gibt das D200 frei, solange Ulanzi Studio läuft, und übernimmt es danach wieder.

## Protokoll (crates/d200-proto)

USB `2207:0019`, HID-Interface 0, Reports 1024 Byte (+ Report-ID 0).

| Richtung | Cmd | Inhalt |
|---|---|---|
| → | `0x0001` | Seite setzen: ZIP (`manifest.json` + `Images/*.png` 196×196, animiert `*.gif`/`*.webp`), Keys `Spalte_Zeile` |
| → | `0x000D` | Seite teilweise aktualisieren (gleiches ZIP-Format) |
| → | `0x0006` | kleines Fenster `"modus\|cpu\|ram\|HH:MM:SS\|gpu"` (0 Statistik, 1 Uhr, 2 Bild), dient auch als Keep-alive |
| → | `0x000A` | Helligkeit, ASCII `"0"`–`"100"` |
| → | `0x000B` | Label-Stil (JSON: Align, Color, FontName, ShowTitle, Size, Weight) |
| ← | `0x0101` | Taste: `state, index, 0x01, pressed` |
| ← | `0x0303` | Geräteinfo (String) |

Erstes Paket: `7C 7C | cmd u16 BE | Länge u32 LE | 1016 Byte Daten`, danach rohe 1024-Byte-Blöcke ohne Header.
Firmware-Bug: Ein Folgeblock darf nicht mit `0x00`/`0x7C` beginnen. Das ZIP wird deshalb Bild für Bild aufgebaut: Trifft eine Blockgrenze ein schlechtes Byte, verschiebt ein längerer Dateiname das Bild. Das Ende (Manifest + Verzeichnis) wird mit einer `dummy.txt` passend gemacht. So klappt das auch bei Seiten um 1 MB, wo das bloße Neupacken fast nie passt.
Quelle der Protokollinfos: github.com/redphx/strmdck plus die ZIPs, die Ulanzi Studio selbst schickt (`TempData`).

Treiber ohne Oberfläche: `crates/d200-hid`. Das Beispiel setzt eine Seite mit Beschriftungen, gibt Tastendrücke aus und
übersteht Ab- und Anstecken (vorher Deck Studio beenden):

```powershell
cargo run -p d200-hid --example d200-demo
```
