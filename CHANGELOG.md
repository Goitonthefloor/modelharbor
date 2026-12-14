# Changelog

All notable changes to ModelHarbor are documented in this file.

## [2.0.15] - 2026-12-14

### Added — Dark Mode

- **Theme-Umschalter** in der Sidebar (Sonne/Mond-Buttons): Helles und Dunkles Design
  mit einem Klick wählbar. Die Wahl wird in `localStorage` gespeichert und beim
  nächsten Start automatisch wiederhergestellt.
- **Vollständige dunkle Farbpalette**: Hintergrund `#16191d`, Panels `#1e2228`,
  Teal-Akzent `#2dd4bf`, helle Texte `#e4e7eb`.
- **CSS-Variablen-System**: Alle Farben laufen über `var(--...)`-Referenzen,
  das Dark Theme überschreibt nur die Variablen in `:root[data-theme="dark"]`.

### Fixed

- **i18n**: Neue Keys `sidebar.theme`, `sidebar.themeLight`, `sidebar.themeDark`
  für die Theme-Umschaltung (Deutsch/Englisch).

## [3.0.0] - in Arbeit (Unreleased)

### Changed — Rust-Rebuild

- ModelHarbor wird vollständig in Rust neu gebaut (Branch `feat/rust-rebuild`):
  natives Binary pro Plattform, kein Electron, kein Node im Userspace.
- Phase 0 ist abgeschlossen: Cargo-Workspace (`harbor-core`, `harbor-cli`,
  `harbor-app`), Toolchain-Pinning und CI (fmt/clippy/test auf Ubuntu + Windows).
- Die Electron-Version 2.x bleibt bis zum Cutover unverändert nutzbar.

## [2.0.14] - 2026-12-05

### Added — Filter auch im Katalog

- Der Katalog-Tab hat jetzt ein eigenes Suchfeld: Es filtert nach Repo, Name,
  Modellfamilie, Quant, Größe und Beschreibung. Der Zähler zeigt `1/4`
  (Treffer/Gesamt), und ohne Treffer „Keine Treffer für … im Katalog.“.
- Suche und Anzeige teilen sich die Normalisierung (Umlaute/ß, Groß-/Kleinschreibung),
  damit Katalog und Installierte-Ansicht identisch suchen.

## [2.0.13] - 2026-12-05

### Added — Download-Ring überall + Filter in der Installierten-Ansicht

- **Einheitlicher Download-Hub** (`ui/downloads.js`): Modelle, Komponenten, Tela-Backends
  und Bilder-Downloads laufen über einen zentralen Zustand. Überall im Programm erscheint
  derselbe **Ring, der sich mit dem Prozent füllt**, nebenbei die Prozentzahl, der
  Datei-/Komponentenfortschritt und der Status. Der Ring ist unten rechts dauerhaft
  sichtbar und öffnet ein Popover mit allen aktiven Downloads.
- **Bilder-Tab:** Der Download-Fortschritt kommt über ein neues IPC-Event
  (`images:download:progress`, throttled auf 150 ms, Abschluss sofort) und enthält
  zusätzlich `speed` und die letzte Log-Zeile des Laufs.
- **Filter in der Installierten-Ansicht:** Ein Eingabefeld filtert nach Repo, Datei,
  Quant, Größe, Quellordner und Pfad; der Zähler zeigt `(1/4)` und ohne Treffer
  „Keine Treffer für …“.

### Tests

- `test/downloads.test.js` (neu): Hub-Zustand, Prozent-Berechnung (Clamp/Format),
  Event-Abbildung.
- `test/image-logic.test.js`: Download-Progress-Abbildung inkl. Bytes/Dateien.
- `npm test`: 308/308. `scripts/ui-smoke.py`: 78/78 inkl. Filter nach Datei/Quant,
  Zähler, Leerzustand und Reset.

## [2.0.12] - 2026-12-05

### Added — Bilder-Tab: Tela-Video und klassische Bildgenerierung

- **Neue Tela-Engine** (CLI `sfumato-ai/tela`, Windows/Linux) als eigener Render-Pfad inkl. eigenem
  Download und Tar-/Zip-Extraktion. Statt Sampler/Scheduler gibt es Frames (17–362) und Audio
  „generieren"/„kein Audio"; Negativ-Prompt, CFG, Schrittel-Workflows (20/25/30), Seed und
  Auflösung bleiben.
- **Modell MiniMax H3 FL2VA** (44,28 GB in fünf Komponenten, Video, 1280×704, 12 GB VRAM /
  40 GB RAM) im Katalog mit Download-Fortschritt und Fit-Anzeige.
- **Getrennte Einstellungen je Modus:** Tela zeigt Frames und Audio, klassische Modelle weiterhin
  Sampler, Scheduler und Batch. Download-Buttons und Filter (all/standard/uncensored) wirken in
  beiden Modi.
- **Video in Galerie und Download:** `saveMedia` speichert `.mp4` mit Sidecar (Kind `video`,
  Frames). Der Kachel-Klick öffnet den Viewer, der als `<video>` abspielt; Download bis 250 MB.
- **Modelldateien zentral auf Komponentenziele:** `componentDest` entscheidet, wohin ein Baustein
  kommt (Dateiname vs. Unterpfad), mit denselben Zielen für Download, „installiert?" und Löschung.

### Fixed

- **Bilder-Tab beim ersten Öffnen leer:** `render()` lief `applyMode()` vor `refreshAll()`, also
  bevor der Katalog da war; `renderModels()` griff auf `state.catalog.models` zu und warf einen
  `TypeError` → ganze Sektion blieb leer. Jetzt null-sicher, `refreshAll()` füllt danach.
- **Tela-Payload enthielt `batch: 1`** (Klassisch-Rest) — jetzt nur Schrittel, CFG, Größe, Seed,
  Frames, Audio.
- **Modelldateien landeten bei untergeordneten Komponenten im falschen Ordner** (nur Dateiname
  statt `component.dest`): `componentDest` zentralisiert das Ziel, auch für die Prüfung
  „installiert?" und die Löschung.

### Tests

- `test/image-logic.test.js`: Katalog inkl. `tela-fl2va`, Tela-Parameter (Frames 41/Default 73/
  Clamp 362, Audio none/generate, nur bei Video-Modellen), Workflows und Fit inkl. 24-GB-GPU-Fall,
  i18n-Keys. `npm test`: 292/292. `scripts/ui-smoke.py`: 67/67 inkl. Moduswechsel Klassisch ↔
  Tela, Download-Button `tela-fl2va` und 18+-Filter.

## [2.0.11] - 2026-12-02

### Fixed — Bilder-Maske: alle Buttons waren tot

- **`bind()` wurde nie aufgerufen.** `#img-body` steht bereits im `index.html`, deshalb lief der `if (!body)`-Zweig in `render()` nie — und `bind()` hing an genau diesem Zweig. Ergebnis: keine `click`/`input`/`change`-Listener auf der gesamten Bilder-Maske. Filter-Chips (inkl. 18+) und alle Download-Buttons reagierten nicht. `bind()` läuft jetzt einmalig über `state.bound`.
- **18+-Filter:** `state.catalog.settings` wird vor dem Schreiben defensiv initialisiert (sonst `TypeError` beim Bestätigen, wenn der Katalog keine `settings` liefert).
- **Button „Laden" warf `TypeError`:** der Renderer rief `api().loadModel()` auf, im preload heißt die Methode `load()`.
- **Galerie-Kacheln waren nicht anklickbar:** `data-gallery-item` wurde im `closest()`-Selektor gefangen, hatte aber keinen Handler — Klick öffnet jetzt den Bildbetrachter.

### Tests

- `scripts/ui-smoke.py`: eigener Klick-Test für die Bilder-Maske (Listener gebunden, Filter-Chip wirkt, Download-Button ruft `api().downloadModel` auf, 18+-Chip öffnet Bestätigungsdialog) + `window.api.images`-Mock. 67/67.

## [2.0.10] - 2026-12-02

### Fixed

- **UI reagierte auf nichts (echter Fix).** `ui/app.js` hatte einen Syntaxfehler: zwei überzählige Backticks in `renderServer()` beendeten das Template-Literal zu früh (`SyntaxError: Unexpected token '{'`, Zeile 1570). Das gesamte Renderer-Skript lud nicht — kein `init()`, keine Event-Listener, nichts anklickbar. Backticks korrigiert; `node --check ui/app.js` grün.
- **CSS-Duplikate wirklich entfernt.** Der 2.0.9-„Fix" hatte `styles.css` gar nicht committet; ~25× wiederholte `.agent-body`/`.agent-section`-Regeln samt kaputter `} / Computer-Nutzung) ---*/`-Zeile waren weiter im Build. Jetzt bereinigt, Klammerbilanz 391/391.
- **Backend-Auswahl im Server-Tab wiederhergestellt.** Der Merge aus `feat/image-generation` hatte den `#srv-backend`-Selector, den „läuft gerade"-Badge und den `chatUsesSame`-Hinweis verloren. Wieder eingefügt.
- **Access-Karte:** fehlendes `settings-row`-Div beim Port-Feld repariert.

### Changed

- `scripts/ui-smoke.py`: Nav-Assertions (de/en/Reihenfolge) um den neuen „Bilder"/„Images"-Tab erweitert.

## [2.0.9] - 2026-12-02

### Fixed

- Doppelte `id="srv-log"` in `renderServer()` entfernt (ein Duplikat weniger im DOM).
- **Nicht wirksam:** Der CSS-Fix war in diesem Release nicht enthalten, und der eigentliche Auslöser (Syntaxfehler in `app.js`) blieb. Siehe 2.0.10.

## [2.0.8] - 2026-12-02

### Added

- **RAM-Indikator** im Server-Tab: Zeigt die aktuelle Speicherauslastung mit farbkodiertem Balken (grün/orange/rot)
- **Token-Counter** für Prompt-Verarbeitung: Live-Anzeige der verarbeiteten Tokens (wie LM Studio)
- **Horizontales Scrollen** in der Agent-Ansicht für bessere Skalierbarkeit
- **Logs neu positioniert**: Direkt unter der Modellauswahl im Server-Tab

### Preview

- Neue Module für Bildgenerierung hinzugefügt (image-service, image-download, image-logic, image-models, image-data)
- Tests für Bildgenerierungs-Logik

### Changed

- UI-Übersetzungen aktualisiert (i18n)
- Code-Struktur für Bildgenerierung vorbereitet

## [2.0.7] - 2026-12-02

### Added

- **Agent-View (Mini-Agent / Computer-Nutzung).** Neuer Reiter „Agent“ erklärt, wie das lokale
  Modell den PC bedienen kann: du beschreibst die Aufgabe in Sprache, das Modell plant Schritte
  und steuert den Bildschirm. Der Hinweistext umfasst Funktionsweise, Anforderungen (Vision,
  Tool-Calling, Kontext, Speicher), Werkzeuge und eine nach Hardware-Klassen sortierte
  Modell-Empfehlung (VRAM/RAM), inkl. deiner konkreten Hardware-Zeile.

## [2.0.0] - 2026-11-24

### Added

- **Headless CLI (`model-harbor`).** `model-harbor start` opens a number menu for models,
  backends, the API server, HuggingFace search, backend downloads, benchmarks, settings and
  logs; every entry also exists as a scriptable subcommand with `--json`. The CLI shares
  `settings.json` and the data folders with the desktop app, so both sides see the same state.
- **Web mode (`model-harbor serve`).** Serves the unchanged interface in a browser by building
  `window.api` over HTTP + SSE instead of Electron IPC. Bound to `127.0.0.1` by default; `--lan`
  requires an API token, and a taken port falls back to the next free one.
- **Benchmark tab.** Tokens/s, prefill and TTFT of the loaded model are measured and kept in
  `benchmarks.json` (50 entries), so runs can be compared over time.
- **Chat attachments.** Files are read in the main process before the message is sent.

### Fixed

- **The backend in the sidebar footer was the wrong one.** It showed the first *installed*
  backend instead of the active one. The footer now shows what is actually in use: the backend of
  a running server, otherwise the choice from the Server tab, otherwise the hardware
  recommendation — plus a line saying which of those it is, and `not installed yet` when that
  build is missing.
- **End of input ended the dialog with an error.** With piped stdin or Ctrl-D the menu printed
  `Fehler: readline was closed` and a stack trace. EOF now aborts cleanly with `Beendet.` and
  exit code 0.
- **The web transport was missing event channels.** `update:available` and `update:progress` were
  rejected as an illegal channel, so the interface could not subscribe to the same channels over
  HTTP as over IPC.
- **The server card lost its backend when the interface was reloaded** — the state now carries the
  backend from the moment the server starts.

## [1.8.3] - 2026-11-24

### Added

- **Every model now shows the backend it will run on.** Local model rows, the model picker in the
  Server tab and the running server card carry a badge with engine and build — `llama.cpp · Vulkan`,
  `llama.cpp · CUDA 12.8` or `ONNX Runtime`. A model without a matching backend is marked
  `backend missing` in warning colour instead of failing at load time.
- `ui/model-backend.js` is the single source for that decision: `server:start` picks the backend with
  the same function the interface renders from, so the badge cannot drift away from what actually
  starts. ONNX model folders (`genai_config.json`) always resolve to the ONNX backend — llama.cpp
  cannot load them — and GGUF models never do.

### Fixed

- **Backend selection ignored the model type.** `server:start` used the recommended backend, or the
  first installed one, so with both ONNX and Vulkan installed an ONNX model could be handed to
  llama.cpp and vice versa. Missing backends now fail with `error.onnxBackendMissing` /
  `error.noBackend` instead of a generic start failure.

## [1.8.2] - 2026-11-24

### Fixed

- **Server-Seite ließ sich nicht scrollen.** Die Ansicht stand auf `overflow: hidden` und fehlte in
  der Liste der scrollbaren Seiten — bei kleinerem Fenster war der untere Teil (Endpunkte,
  Code-Beispiele, Server-Log) unerreichbar, Wheel und Scrollbalken wirkungslos. Bei 1280×600 waren
  1187 px Inhalt abgeschnitten. Vier Layout-Regressionstests prüfen jetzt jede Seite bei 1024×480.
- **Streaming blockierte den ganzen Server (F9).** ONNX-Server: Modellzugriff und Netzwerk-Schreiben
  lagen unter demselben Lock. Während einer laufenden Antwort konnten keine weiteren Anfragen
  bedient werden. Der Lock schützt jetzt nur noch einzelne Modellschritte, jedes Fragment wird
  außerhalb geschrieben.
- **CORS-Prüfung ließ sich austricksen (F10).** Der Vergleich war eine Substring-Suche, damit kam
  `https://evil-localhost.attacker.example` bei `--cors-origins localhost` durch. Geprüft wird
  jetzt exakt auf Schema, Host und Port; der opake Origin `null` wird abgelehnt. Ohne
  Konfiguration gilt `localhost` statt `*`.
- **Kaputte Anfrage-Bodies ergaben 500 statt 4xx (F11).** `Transfer-Encoding: chunked` und ein
  fehlendes `Content-Length` wurden als leerer Body gelesen (irreführendes „messages
  erforderlich"), jetzt 411. Nicht-numerische oder negative Längen ergeben 400, ein Body über
  8 MiB 413, ein hängender Upload 408 statt eines blockierten Threads.
- **Ungültige Sampling-Parameter ergaben 500 (F12).** `max_tokens` `0`, `-5`, `3.9`, `"abc"`,
  `temperature` 6, `top_p` 0 oder 1.5 und `top_k` -1 werden vor dem Senden der Kopfzeilen
  validiert und als 400 beantwortet; `max_tokens` wird auf das Serverlimit (maximal 32768)
  geklemmt. 500er-Antworten enthalten nur noch eine generische Meldung.
- **ONNX-Server: `--api-key` fehlte (F13).** Das dokumentierte Flag existierte nicht, nur die
  Umgebungsvariable. Ergänzt, samt Warnung, dass ein Key in der Kommandozeile für andere lokale
  Benutzer lesbar ist. Außerdem neu: `--cors-origins` (Default `localhost`) und `--request-timeout`
  (Default 60 s), das als Socket-Timeout hängende Clients beendet.
- **API-Key-Prüfung war zu streng und `/v1/models` fehlte (F15).** Das Schema `bearer` wurde nur
  in Großschreibung akzeptiert, jetzt case-insensitiv mit konstantzeitigem Vergleich. Agenten
  können die Modellliste jetzt unter `GET /v1/models` abfragen.
- **iGPU wurde nie erkannt (F5).** Die Erkennung stützte sich auf wenige Namensmuster und fiel bei
  realen Gerätenamen von `wmic`/`lspci` durch: eine Radeon 780M oder UHD 630 galt als diskret,
  umgekehrt wurden Modellnummern mit „Arc A770" verwechselt. Kategorien jetzt in fester
  Reihenfolge (Software-Adapter, diskrete Muster, integrierte Muster, Hersteller-Fallback).
  `estimateVramFromName` liefert wieder GB statt Bytes (24 statt 25769803776) und schätzt auch
  Mobil-Varianten; `pickRegistryVram` wählt deterministisch (Namensrang vor Speichergröße), damit
  eine RTX 4060 nicht den VRAM einer zusätzlich verbauten 4060 Ti erbt.

## [1.8.1] - 2026-11-24

### Fixed

- **Chat: Fokus bleibt im Eingabefeld.** Nach dem Absenden einer Nachricht hing der Tastaturfokus
  in manchen Fällen auf dem Senden-Button — man musste vor jeder weiteren Nachricht neu ins
  Textfeld klicken. Der Fokus kehrt jetzt nach dem Stream-Ende und nach jedem Server-Zustands-
  wechsel ins Composer-Feld zurück (nur in der Chat-Ansicht, nur bei laufendem Server, nie in ein
  anderes Feld).
- **Löschen wirkt jetzt wirklich (F1).** Fehlende Rechte (`EACCES`) oder ein Pfad, der kein
  Verzeichnis ist (`ENOTDIR`), wurden verschluckt: das Modell blieb liegen, die Oberfläche meldete
  trotzdem Erfolg. Nur „nicht vorhanden" gilt noch als erledigt, alles andere wird gemeldet.
- **Kein Löschen mehr außerhalb des Modellordners (F2).** Die Pfadprüfung war rein lexikalisch, ein
  Symlink im Modellordner auf ein Ziel außerhalb galt als „innerhalb" — und die Datei außerhalb
  wurde real gelöscht. Geprüft wird jetzt über den aufgelösten Realpfad, für jeden Löschzugriff.
- **Unbekannte Modell-ID und Sammelpfade werden abgelehnt (F6, F7).** Eine ID ohne Dateiendung tat
  bisher still nichts; eine Repo-ID (`owner__model`) oder `…/onnx` löschte den ganzen Ordner
  inklusive aller anderen Quantisierungen. Beides endet jetzt mit einer Fehlermeldung, ONNX wird
  nur entfernt, wenn dort wirklich ein ONNX-Modell liegt.
- **Keine unsichtbaren `mmproj`-Waisen mehr (F8).** Beim Löschen des letzten Modells im Ordner geht
  der Vision-Projektor mit; bleiben andere Quantisierungen, bleibt er erhalten.
- **String-Bools werden nicht mehr invertiert (F3).** `mlock: "false"` oder `noMmap: "0"` wurden als
  `true` gelesen und erzeugten `--mlock`/`--no-mmap`. Die Vorrangregel
  `global < modellspezifisch < expliziter Aufruf` gilt jetzt für jeden Schalter, ungültige Werte
  werden geklemmt statt durchgereicht.
- **Updater erkennt echte Major-Updates (F4).** `2.0`, `1.8`, `1.7.4.1` und Vorabversionen wurden
  nicht geparst, ein Update auf `2.0` galt als „aktuell".
- **Update-Download wird geprüft (F4).** Der Download verifiziert jetzt den SHA-256 aus den
  Release-Assets; ein fehlender Digest führt zum Abbruch, eine manipulierte Datei wird gelöscht.
- **Asset-Auswahl ohne Untergeschobenes (F14).** Unbekannte Plattformen (z. B. `freebsd`) bekamen
  bisher das Linux-Paket, jede `.exe` galt als Installer. Es zählen nur noch echte
  Plattform-Pakete und `Setup`-Installer.

## [1.8.0] - 2026-11-24

### Security

- **llama.cpp-Web-UI abgeschaltet (`--no-webui`):** Im LAN-Betrieb lieferte llama-server auf
  `GET /` seine eigene Chat-Oberfläche aus — ohne API-Key. ModelHarbor bringt seine eigene
  Oberfläche mit, die fremde UI war reine Angriffsfläche. Der Schalter wird jetzt immer gesetzt
  (lokal wie im LAN); der ONNX-Pfad bleibt unberührt.
- **CORS ist jetzt begrenzbar:** Bisher bedeutete „CORS an" gar kein Flag — also llama.cpps
  Default `*`, und der Server spiegelte jede anfragende Origin inklusive
  `Access-Control-Allow-Credentials: true` zurück. Neu: Feld **Erlaubte Origins**
  (kommagetrennt, maximal 512 Zeichen, Zeichensatz validiert). Bleibt es leer, gilt weiter der
  bisherige Default; ist es gefüllt, geht die Liste als `--cors-origins` an den Server. Der
  Hilfetext sagt nun ehrlich, dass „an" jede Webseite zulässt.
- **API-Key nicht mehr im Klartext im Fenster:** Das Key-Feld ist ein Passwortfeld mit
  Auge-Schalter (an/aus), und die Agenten-Karte zeigt den Key nur noch maskiert
  (erste 6 Zeichen … letzte 4). Der Kopieren-Button liefert weiterhin den vollen Wert.

### Behoben

- **Agenten-Adressen folgen dem laufenden Server:** `serverInfo()` berechnete LAN-URLs aus der
  *gespeicherten* Konfiguration. Nach dem Umlegen des LAN-Schalters am laufenden Server standen
  dort Adressen, die nicht erreichbar waren. `ips`/`lanUrls` richten sich jetzt nach dem
  laufenden Prozess.
- **Neustart-Bedarf wird sichtbar:** Port, LAN, Key, CORS und Slots wirken erst beim nächsten
  Start. Weicht die laufende Konfiguration von der gespeicherten ab, meldet das Backend
  `restartRequired` und der Server-Tab bietet **Jetzt neu starten** an (stoppt und startet mit
  der aktuellen Konfiguration, gleiches Modell, gleiches Preset).
- **Portprüfung kennt die Bindungsadresse:** `freePort()` prüfte immer nur `127.0.0.1`. Bei
  LAN-Bindung konnte ein auf der LAN-Adresse belegter Port durchrutschen.

### Tests

- 187 Node-Tests (vorher 180) und 45 UI-Smoke-Checks (vorher 41) — neu abgedeckt: `--no-webui`
  im Startargumenten, `--cors-origins`, Validierung der Origin-Liste, `restartRequired` in
  allen Varianten, Key-Maskierung, Auge-Schalter, CORS-Origins-Feld.

## [1.7.4] - 2026-11-19

### Security

- **ONNX-Bootstrap installiert nur noch aus einem Hash-Lock (CWE-494 / CWE-1357):** Statt
  `pip install onnxruntime-genai` (löst auf „was gerade neu ist" auf) installiert das Backend
  jetzt ausschliesslich aus `electron/onnx-requirements.txt` — exakte Versionen plus SHA256
  aller passenden Wheels, mit `--require-hashes` für **pip und uv pip**. Gepinnt sind
  onnxruntime-genai 0.20.0, onnxruntime 1.32.0, numpy 2.4.6, flatbuffers 25.12.19,
  packaging 26.3 und protobuf 7.36.2 (die vollständige transitiven Closure, per uv aufgelöst).
  Die Lock-Datei wird beim Installieren aus dem asar ins echte Dateisystem kopiert, weil
  pip/uv aus einem asar nicht lesen können.
  **Echt verifiziert:** Installation mit Python 3.12 über pip *und* über uv erfolgreich
  (Import von onnxruntime_genai/onnxruntime/numpy geprüft); werden die Hashes verfälscht,
  bricht die Installation ab („THESE PACKAGES DO NOT MATCH THE HASHES FROM THE REQUIREMENTS
  FILE"). Ein einzelner verfälschter Hash reicht nicht — pip prüft das ausgewählte Wheel
  gegen alle gelisteten Hashes; die Gegenprobe verfälscht deshalb den ganzen Block.
- **Python-Untergrenze 3.11:** onnxruntime-genai veröffentlicht keine cp310-Wheels mehr.
  `pickSystemPython` akzeptiert nur 3.11 und 3.12; ein älteres oder neueres System-Python
  fällt auf den uv-Pfad zurück. Die Bereichsentscheidung ist eine reine Funktion und getestet.
- **Interpreter exakt gepinnt:** `uv python install` bekommt einen exakten Patch (3.12.13)
  statt `3.12`, damit nicht still auf einen neuen Build gewechselt wird.
- **Intel-Mac wird klar abgelehnt:** onnxruntime-genai hat keine macOS-x86_64-Wheels mehr.
  Statt eines kryptischen Installationsfehlers gibt es eine eigene Meldung mit dem Hinweis
  auf das llama.cpp-Backend. Unterstützt sind Linux x86_64/aarch64, Windows x64/arm64 und
  macOS arm64 (14+), jeweils Python 3.11 oder 3.12.

### Known limitations

- Das CPython-Archiv selbst wird **nicht** app-seitig gehasht: uv zeigt im verbose-Log
  keinen Verifikationsschritt, und der Pin allein ersetzt keinen Digest. Vertrauensanker
  für den Interpreter bleibt damit astrals Release-Infrastruktur (uv selbst wird per
  Release-Digest geprüft). Die Wheels — also der Code, der die Inferenz ausführt — sind
  vollständig hash-gelockt. In Issue #2 dokumentiert.

### Added

- 6 Regressionstests: unterstützter Python-Bereich, Installationsargv mit `--require-hashes`
  für beide Zweige (und ohne bloßen Paketnamen), exakter Interpreter-Pin, Form und
  Abdeckung der Lock-Datei. Suite: **180 Tests**.

## [1.7.3] - 2026-11-19

### Fixed

- **API-Key nicht mehr in der Kommandozeile (Security-Review, CWE-214):** Der Key reist jetzt über
  die Umgebung des Kindprozesses — LLAMA_API_KEY für llama.cpp, MH_ONNX_API_KEY für den
  app-eigenen ONNX-Server — statt als argv-Argument. Auf Linux ist /proc/<pid>/cmdline für alle
  lokalen Benutzer lesbar, die Env nur für den Eigentümer. Mit dem echten llama-server (b12373)
  gegen ein kleines Modell verifiziert: Key nicht in cmdline, Key in der Kind-Env, ohne Key 401,
  mit Key 200 samt Antwort, falscher Key 401.
- **API-Key nicht mehr in Logs, UI und Fehlermeldungen (CWE-532):** Weil der Key nicht mehr in
  argv steht, enthalten die Start-Logzeile, das Debug-Log, die UI-Log-Anzeige und der
  Health-Fehler-Tail ihn nicht mehr. Die Zusage in logger.js („Es werden niemals
  Secrets/Tokens/API-Keys geloggt") gilt damit wieder. Das Feld argv im Server-State wurde
  entfernt — es hatte keinen Konsumenten und war eine tote Expositionsfläche.
- **ONNX-Start ohne overrides-Objekt crashte:** opts.overrides.maxTokens und opts.overrides.ep
  umgingen den Default {} und warfen einen TypeError, wenn kein overrides mitgegeben wurde.
  Beide nutzen jetzt die destructured Variable (Geschwisterpfad gleich mitgeprüft).

### Changed

- onnx_server.py liest den Key aus MH_ONNX_API_KEY; die gleichnamige CLI-Option ist entfernt
  (kein kompatibler Alt-Pfad).

### Known limitations

- Der ONNX-Bootstrap installiert onnxruntime-genai und CPython weiterhin ohne Versions-Pin und
  ohne Hash-Lock. Das ist eine bestehende Lücke (nicht durch dieses Release eingeführt). Ein Pin
  auf die neueste Version würde den System-Python-3.10-Pfad brechen, weil es dafür keine
  cp310-Wheels mehr gibt; die Entscheidung über Python-Untergrenze plus Hash-Lock ist als
  GitHub-Issue dokumentiert.

### Added

- Regressionstests: Key in der Kind-Env statt in argv (llama und ONNX, gegen ein Schein-Backend
  das die echte argv und den Env-Wert schreibt), und kein Key-Wert in Logzeilen, State-Feldern
  oder Fehlertexten. Suite: **174 Tests**.

## [1.7.2] - 2026-11-19

### Fixed

- **Lokaler API-Server startet nie mehr ohne Schlüssel (Security-Review):** Der Server läuft jetzt
  ausschließlich mit API-Key — für **llama.cpp und ONNX** an derselben Grenze durchgesetzt. Ist kein
  Key gespeichert, wird beim Laden der Einstellungen einer erzeugt und **sofort persistiert**:
  Neustarts behalten ihn, bei Agenten hinterlegte Konfigurationen bleiben gültig. Vorher startete der
  Server auf `127.0.0.1` ohne API-Key-Flag — damit konnte jeder lokale Prozess und jede Webseite, die eine
  Anfrage dorthin schickt, Inferenz auslösen und Modellantworten lesen.
- **Ein Key aus Leerzeichen gilt nicht als Key:** die Startprüfung trimmt den Wert jetzt selbst.
  Vorher rutschte ein nur aus Leerzeichen bestehender Wert als „vorhanden" durch die Prüfung.

### Changed

- Das Key-Feld im Server-Tab ist immer gefüllt; wird es geleert, entsteht ein neuer Key.
  Der Button heißt jetzt **„Key neu erzeugen"**.
- Die LAN-Warnung „ohne Key kann jedes Gerät im Netzwerk dein Modell benutzen" ist entfernt —
  dieser Zustand kann nicht mehr eintreten.
- Die Agenten-Beispiele (curl, Python, JSON) tragen immer den Key; der Ohne-Key-Platzhalter
  ist entfallen.

### Added

- `server-config.ensureKey()` (erzeugt nur wenn nötig, ersetzt einen gespeicherten Key nie) und
  Tests für Key-Erzeugung, Stabilität und Startverweigerung ohne Key. Suite: **172 Tests**.
- Runtime-Nachweis gegen die echte App: die Prozess-argv enthält den Key, und der Key bleibt über
  einen App-Neustart hinweg derselbe. Rot-Grün: auf dem Code vor diesem Release schlagen 5 der
  neuen/angepassten Tests fehl (der Server startet dort tatsächlich ohne Key).

## [1.7.1] - 2026-11-19

### Fixed

- **Integrität aller Downloads (Security-Review):** Heruntergeladene Backend-Archive, GGUF-Modelle,
  ONNX-Dateien und das uv-Archiv werden jetzt **vor dem Entpacken bzw. Umbenennen per Hash geprüft**.
  Erwartungswerte kommen aus der GitHub-Release-API (`assets[].digest`) und der HuggingFace-API
  (`lfs.sha256` für LFS-Dateien, `blobId` = Git-Blob-SHA1 für kleine Config-Dateien). Bisher wurde
  nur die Dateigröße verglichen — eine gleich große, inhaltlich andere Datei blieb unbemerkt.
  **Fail closed:** fehlt der Digest oder weicht er ab, wird die Datei verworfen (und bei Abweichung
  gelöscht, damit kein Resume sie später übernimmt). Neues Modul `electron/integrity.js`.
- **Renderer-Navigation und IPC-Absender (Security-Review):** Das Fenster beschränkt Navigationen
  jetzt per `will-navigate`/`will-frame-navigate` auf die eigene `ui/index.html`; Datei-Drops,
  Link-Klicks und iframes auf fremde Dokumente laden nicht mehr. Zusätzlich prüft **jeder** der
  36 IPC-Handler den Absender (`event.senderFrame.url`) gegen die App-Datei. Vorher bekam ein
  fremdes Dokument nach einer Navigation die komplette `window.api`-Brücke (Modelle löschen,
  Einstellungen schreiben, Backends entfernen, Server starten). Neues Modul `electron/window-guard.js`.
- **Archiv-Budgets gegen Zip-Bomben (Security-Review):** `extractZipSafe` begrenzt jetzt die
  entpackte Gesamtgröße (16 GiB) und die Eintragszahl (20 000) — geprüft gegen die deklarierte
  Größe **und** die tatsächlich geschriebenen Bytes. Dasselbe Budget gilt für `tar.gz`/`.tgz`
  (Vorabprüfung der Header-Summen). Vorher konnte ein Archiv das Installationslaufwerk füllen.
- **Hänger bei manipulierten ZIP-Headern (Security-Review, DoS):** Ist die deklarierte
  `uncompressedSize` kleiner als die real entpackten Daten, liefert yauzl weder Bytes noch einen
  Fehler und die Installation hing endlos. ModelHarbor inflatiert Deflate-Einträge jetzt selbst
  (`decompress: false` + `zlib.createInflateRaw()`), zählt die echten Bytes und bricht kontrolliert
  ab. Unbekannte Kompressionsmethoden (alles außer Store/Deflate) werden abgelehnt.

### Added

- `test/security-round3.test.js`: 22 Regressionstests mit Angriffs-Triggern, alternativen
  bösartigen Darstellungen (gleiche Größe/anderer Inhalt, lügender ZIP-Header, Präfix-Kollision
  bei der App-URL) und Gegenproben für legitimes Verhalten. Die Modell-Download-Tests fahren
  den echten Download-Pfad gegen einen lokalen HTTPS-Server. Gesamt: **170 Tests**.
- Rot-Grün-Nachweis: Auf dem Code vor diesem Release schlagen 9 der neuen Tests fehl und der
  Lying-Header-Test läuft in einen Timeout (der behobene Hänger).

## [1.7.0] - 2026-11-18

### Added

- **Neuer Menüpunkt „Server"** (zwischen „Modelle" und „Einrichtung"): stellt das geladene Modell
  als **OpenAI-kompatiblen API-Server für Agenten** bereit — analog zum lokalen Server in LM Studio.
  Modell und Preset wählen, **Server starten**, fertig.
- **Agenten-Karte mit Verbindungsdaten:** Base-URL (`http://127.0.0.1:1234/v1`), stabiler
  Modellname **`ModelHarbor`** (bleibt gleich, wenn das Modell wechselt), Endpunkt-Übersicht und
  kopierbare Beispiele für **curl**, **Python (openai-SDK)** und **JSON**. Ein Klick kopiert.
- **LAN-Schalter:** bindet den Server an `0.0.0.0` und zeigt die echten LAN-Adressen des Rechners,
  damit andere Geräte im Netz ihn nutzen können. Ohne API-Key erscheint eine sichtbare Warnung.
- **API-Key mit einem Klick erzeugen** (`mh-…`). Ist ein Key gesetzt, wird er auf allen `/v1/*`-Aufrufen
  erzwungen (401 ohne/falschen Key); `/health` bleibt für Monitoring offen. Der eingebaute Chat
  sendet den Key automatisch mit.
- **CORS umschaltbar** (alle Origins vs. nur same-origin) und **parallele Anfragen** (Slots).
  Hinweis in der UI: llama.cpp teilt das Kontextfenster auf die Slots auf.
- **Server-Log live im Tab**, Status-Anzeige (Läuft / Startet / Gestoppt), Start/Stop direkt im Tab.
  Der Chat bleibt im selben Server — ein Modellwechsel aus dem Server-Tab heraus wechselt nicht
  die Ansicht.
- **Natives Kontextfenster pro Modell:** `context_length` wird direkt aus den **GGUF-Metadaten**
  gelesen (neues Modul `electron/gguf-meta.js`, überspringt große Tokenizer-Arrays) und im
  Einstellungsdialog angezeigt. Wird das trainierte Fenster überschritten, warnt der Dialog
  sichtbar und verweist auf RoPE-Skalierung.
- **Port-Prüfung vor dem Start:** ist der Port belegt, kommt eine klare Meldung mit dem Verweis
  auf den Server-Tab statt eines stillen Ausweichens oder eines hängenden Starts.
- **Gleiche Zugangsregeln für ONNX-Modelle:** der OGA-Server bekommt jetzt `--host`, `--api-key`
  und `--cors-origins`. Damit erzwingt auch ein ONNX-Modell im LAN den API-Key (401 ohne/falschen
  Key, `/health` bleibt offen) und blockt fremde Origins bei eingeschränktem CORS mit 403.
  Vorher wäre ein ONNX-Server im LAN trotz angezeigtem Key ungeschützt gewesen.

### Fixed

- **Server-Konfiguration ging bei Teil-Änderungen verloren.** `saveSettings` ersetzte das
  `server`-Objekt durch den Teil-Patch, bevor es zusammengeführt wurde — eine Änderung von nur
  CORS setzte dadurch Port, LAN-Schalter, API-Key und Slots auf die Standardwerte zurück.
  Die vorherige Konfiguration wird jetzt vor dem Merge gesichert.
- **Chat: Enter nahm den Fokus aus dem Textfeld.** Das Eingabefeld wurde während des Streamens
  `disabled`, was den Fokus dauerhaft kostete. Es ist jetzt nur noch bei gestopptem Server
  deaktiviert und behält den Fokus beim Senden und während der Antwort.

### Tests

- Node: **148/148** (neu: 18 für GGUF-Metadaten, Server-Konfiguration, Agenten-Beispiele,
  llama-server-Flags und Port-Prüfung).
- UI-Smoke: **41/41** (neu: Navigation, Server-Tab, LAN-Schalter, Key-Erzeugung, Kopieren,
  Start mit Modellwahl, Enter-Fokus).
- ONNX-Server: **21/21** (neu: 8 für Key-Pflicht, falscher Key, offenes `/health`, CORS `*`
  vs. `localhost`, Gegenprobe ohne Origin, OPTIONS-Preflight).
- **Echter End-to-End-Nachweis** mit llama.cpp b12527 und einem realen GGUF: Start über die App,
  LAN-Erreichbarkeit über die LAN-IP, Key-Pflicht (401/200), echte Chat-Completion über LAN,
  CORS an/aus (fremde Origin wird mit 403 blockiert), modellspezifisches Kontextfenster im
  laufenden Prozess, LAN aus = nur lokal, belegter Port wird gemeldet, Konfiguration persistiert.
- Die Server-Flags wurden gegen die **echte Binary** (`--help`) und live geprüft:
  `--host`, `--port`, `--api-key`, `--cors-origins` (nicht `--cors`), `--alias`, `--parallel`.

## [1.6.0] - 2026-11-18

### Added

- **Modellspezifische Einstellungen** (Zahnrad an jeder Modellzeile und am Chat-Header beim
  geladenen Modell). Gespeichert wird pro Modell in `<userData>/model-settings.json`,
  unabhängig von den globalen Einstellungen. Leere Felder = Standard, gesetzte Felder = Override.
- **K- und V-Cache getrennt quantisierbar** — wie in LM Studio. Zur Auswahl stehen die von
  llama.cpp unterstützten Typen `f16, bf16, f32, q8_0, q5_1, q5_0, q4_1, q4_0, iq4_nl`;
  sie werden als `--cache-type-k` / `--cache-type-v` an den Server gegeben.
- **Flash-Attention pro Modell** (Auto / An / Aus → `--flash-attn auto|on|off`).
  Ein quantisierter V-Cache **erzwingt** Flash-Attention (llama.cpp-Vorgabe); der Dialog
  weist sichtbar darauf hin, statt einen Startfehler zu produzieren.
- **Live-Speicheranzeige im Dialog:** „KV-Cache bei N Tokens: ~X GB · Y % von f16“,
  aktualisiert sich sofort bei Typ- und Kontextänderung.
- **Die Fit-Bewertung berücksichtigt die Cache-Quantisierung.** q4_0/q4_0 braucht rund
  28 % des f16-Caches — ein Modell kann dadurch von „zu groß“ auf „passt“ wechseln.
- Weitere Werte pro Modell: **Kontextlänge, GPU-Layers, Batch-Größe, Micro-Batch,
  CPU-Threads, mlock, mmap aus, RoPE-Frequenzbasis/-skalierung** (Nachkommastellen erlaubt).
- Badge **„Eigene“** plus Kurzfassung (z. B. `K q4_0 · V q8_0 · FA · ctx 16384`) in der
  Modellzeile; „Auf Standard zurücksetzen“ entfernt alle Overrides des Modells.
- Vorrangregeln: **global < modellspezifisch < expliziter Aufruf**. Die Einstellungen
  hängen am Modell, nicht am Ordner — auch Modelle aus Zusatzordnern behalten sie,
  wenn sich die Ordnerreihenfolge ändert.

### Changed

- Neues Modul `electron/model-settings.js` (Schema, Validierung, Vorrang, Flags, Persistenz)
  und `ui/kvcache.js` (Cache-Typen/Bytes/Faktor als **eine** Quelle für Backend und Renderer).
- `server.buildArgs` nimmt die effektiven Werte entgegen; die alten gekoppelten
  `cacheTypeKV`-Overrides sind entfernt (K und V sind jetzt getrennt).
- `models.evaluateFit` rechnet den KV-Anteil mit dem Quantisierungsfaktor; neuer
  Export `models.kvCacheGB` als f16-Basis für die UI-Anzeige.
- Dialog-Layout: nur der Feldbereich scrollt, Kopf/KV-Anzeige/Aktionen bleiben sichtbar.
- `npm test`: **130** Unit-Tests (vorher 108; +22 für Validierung, Vorrang, Cache-Faktoren,
  Flags, Persistenz und die Verdrahtung in `buildArgs`/`evaluateFit`).
  UI-Smoke **33/33** (+5 Checks: Dialogfelder, Live-KV-Anzeige, Speichern nur ausgefüllter
  Felder, Zurücksetzen, leerer Dialog erzeugt keine Overrides).
- Echt End-to-End gegen den laufenden Electron-Prozess geprüft (**15/15**): ein Schein-Backend
  schreibt seine echte `argv` — die Kommandozeile enthält `--cache-type-k q4_0`,
  `--cache-type-v q8_0`, `--flash-attn on`, `--ctx-size 16384`, `--n-gpu-layers 24`,
  `--batch-size 512`, `--ubatch-size 128`, `--threads 6`, `--mlock`, `--no-mmap`,
  `--rope-freq-base 500000`, `--rope-freq-scale 0.5`, ohne doppelte Flags.

## [1.5.1] - 2026-11-18

### Fixed

- **Lange Herkunfts-Pfade sprengten die Modellzeile.** Der neue Zusatzordner-Pfad steht in
  der Modellzeile; ein langer, ununterbrochener Pfad (NAS-Freigabe, tiefer Ordnerbaum) hatte
  keine Umbruchstelle. `.row-sub` bricht jetzt überall um (`overflow-wrap: anywhere`).
- Doku: der Tab heißt **„Installiert“** (nicht „Lokal“) — CHANGELOG und README entsprechend
  korrigiert.

### Changed

- UI-Smoke **28/28** (+1 Check: langer Herkunftspfad bricht um, statt überzulaufen;
  Rot-Grün geprüft: ohne den CSS-Fix fällt der Check durch).

## [1.5.0] - 2026-11-18

### Added

- **Modelle aus weiteren Ordnern laden.** Unter Setup → „Weitere Modellordner“ lassen sich
  beliebige Ordner hinzufügen, die schon Modelle enthalten — z. B. eine bestehende
  LM-Studio-Sammlung, eine zweite Platte oder eine NAS-Freigabe. Die Modelle erscheinen im
  Tab „Installiert“ mit Badge **Extern** und Angabe des Herkunftsordners und lassen sich genau wie
  heruntergeladene Modelle laden.
  - Fremde Ablagen werden **zwei Ebenen tief** durchsucht (`<publisher>/<model>/<datei>.gguf`),
    der eigene Modellordner bleibt bei einer Ebene (Repo-Ordner).
  - Erkannt werden GGUF (inkl. Split-Parts, die zu einem Modell gruppiert werden) und
    ONNX-/GenAI-Ordner.
  - Die **Fit-Bewertung** (GPU / teilweise / nur RAM / zu groß) gilt auch für externe Modelle.
  - Externe Modelle werden **nie gelöscht**: die Dateien gehören nicht dieser App. Der
    Lösch-Button fehlt, und ein Löschversuch über die API wird mit klarer Meldung abgelehnt.
  - „Entfernen“ nimmt nur den Ordner aus der Liste — die Dateien bleiben unangetastet.
  - Doppelte Ordner, der Haupt-Modellordner selbst und nicht existierende Pfade werden
    abgelehnt; fehlende Ordner werden in der Liste als „nicht gefunden“ markiert.
- Neue IPC-Schnittstelle `models:sources` / `models:addSource` / `models:removeSource`
  (Ordnerwahl über den nativen Dialog, Validierung und Persistenz im Hauptprozess).
- `server:start` prüft den Modellpfad jetzt gegen **alle** eingerichteten Modellordner
  (`withinAnyRoot`), nicht mehr nur gegen den Hauptordner.

### Changed

- `models.listLocal(modelsDir, extraDirs)` ist in `modelsInDir` / `scanModelRoot` zerlegt;
  externe Modelle tragen `external`, `sourceDir`, `sourceIndex` und eine eindeutige ID
  (`ext<Index>:<pfad>/<datei>`), damit sich Ordner mit gleichen Namen nicht in die Quere kommen.
- `npm test`: **108** Unit-Tests (vorher 98; +10 für Zusatzordner, verschachtelte Ablagen,
  ONNX im Fremdordner, Split-Gruppierung, Löschschutz, `withinAnyRoot`).
  UI-Smoke **27/27** (+2 Checks: Extern-Badge mit Laden-ja/Löschen-nein, Ordner
  hinzufügen/entfernen in den Einstellungen).
- Zusätzlich echt End-to-End geprüft (reale Electron-App, echte Dateien, echte IPC):
  14/14 Checks inkl. Persistenz in `settings.json` und intakter Fremddateien nach Remove.

## [1.4.5] - 2026-11-18

### Fixed

- **ONNX-/NPU-Chat hing nach der Antwort endlos.** Der SSE-Handler sendete unter
  HTTP/1.1 `Connection: keep-alive` ohne `Content-Length` und ohne chunked
  Encoding — es gab kein Stream-Ende, der Client wartete nach `[DONE]` für immer.
  Die Antwort setzt jetzt `Connection: close` und beendet die Verbindung.
- **ONNX: Antworten wurden abgeschnitten oder blieben leer.** `max_length` ist bei
  OnnxRuntime-GenAI die **Gesamtlänge** (Prompt + neue Tokens), gesetzt wurde aber
  nur `max_tokens`. Bei langem Prompt blieb kein Platz für die Antwort. Die
  Prompt-Länge wird jetzt eingerechnet (`search_options`, rein und getestet).
- **ONNX: deterministisches Preset war nicht greedy.** `do_sample` wurde immer auf
  `True` gesetzt, auch bei `temperature: 0`. Sampling ist jetzt nur bei
  `temperature > 0` aktiv.
- **Löschen eines Modells zerstörte andere Quants.** `deleteModel` entfernte immer
  den ganzen Repo-Ordner, obwohl der Dialog nur eine Datei nannte — alle anderen
  Quantisierungen desselben Repos waren weg. Jetzt werden nur die Dateien des
  gewählten Modells (inkl. Split-Parts) gelöscht; der Ordner bleibt, außer er ist
  danach leer. ONNX-Ordner werden weiterhin als Ganzes entfernt.
- **Leere Modell-ID löschte den gesamten Modell-Ordner.** `deleteModel('')` lief
  auf das Root-Verzeichnis hinaus. Leere IDs, `.` und `..` werden jetzt abgelehnt.
- **mmproj-Dateien wurden als eigenständige Modelle gelistet.** `listLocal` filtert
  Hilfsdateien (mmproj, imatrix, README) jetzt wie schon die Repo-Dateiliste.
- **Intel-Arc-iGPU wurde als diskrete Karte behandelt.** „Intel Arc Graphics“ und
  „Arc 140V/130V“ (Core Ultra) haben keinen eigenen VRAM; nur Arc mit Modellnummer
  (A770, B580, Arc Pro …) gilt als diskret. Das Modell-Budget war sonst falsch.
- **Doppelte Abschlussmeldung bei Downloads.** Sowohl `startDownload` als auch der
  `download:progress`-Handler zeigten Toast, Refresh und Tab-Wechsel — alles
  erschien zweimal. Der Event-Handler räumt jetzt nur den Fortschrittseintrag ab.
- **Kontextgröße hatte keine wirksame Obergrenze.** Das `max`-Attribut allein hält
  keine eingetippte Zahl ab; ein zu großer `ctx` sprengt den KV-Cache. `ctx` wird
  jetzt auf 1024–131072 begrenzt, `gpuLayers` auf 0–999, und das Feld zeigt den
  tatsächlich gespeicherten Wert.
- **Unbehandelte Promise-Rejections im Renderer.** Mehrere IPC-Aufrufe ohne
  `catch` (`reveal`, `showModels`, `openExternal`, `openReleases`, Rescan, Preset,
  Ordnerwahl, Onboarding, Einstellungen) konnten als unbehandelte Rejection
  enden — u. a. wenn der neue Pfad-Guard einen Pfad ablehnt. Fehler erscheinen
  jetzt als Toast.
- **Fortschritts-Update konnte den Renderer brechen.** Der Repo-Name wurde in
  einen CSS-Selektor interpoliert; Sonderzeichen hätten ihn ungültig gemacht.
  Die Karte wird jetzt über einen Datenvergleich gesucht.

### Changed

- `npm test`: **98** Unit-Tests (vorher 88; +10 für Modellverwaltung,
  Intel-Arc-Klassifikation und den ONNX-Server). UI-Smoke **25/25** (+2 Checks:
  ctx/ngl-Obergrenzen, einfache Abschlussmeldung).
- Neuer Python-Test `scripts/test_onnx_server.py` (13 Checks, läuft ohne
  Onnxruntime/Modell und wird von `npm test` mitausgeführt, sofern python3 da ist).

## [1.4.4] - 2026-11-18

### Fixed

- **Chat-Stream: das letzte Delta ging verloren.** Die SSE-Schleife verarbeitete
  nur Zeilen mit abschließendem Newline. Endet der Stream ohne Newline (beim
  letzten `data:`-Block üblich), wurde die Zeile verworfen — betroffen war oft der
  Usage-Block (Token-Anzeige/tok/s blieb leer) oder das letzte Textstück. Neues
  `ui/sse.js` (`parseSseChunk`) wertet am Stream-Ende den Restpuffer aus und
  flusht den TextDecoder.
- **Update-Download konnte die App crashen.** `updater.downloadFile` schrieb ohne
  `error`-Handler auf den Datei-Stream; ein Schreibfehler (EISDIR, ENOSPC, EACCES)
  war ein unbehandeltes `error`-Event und beendete den Prozess. Jetzt `pipeline()`:
  Fehler jeder Stream-Stufe werden abgefangen, die Teildatei wird entfernt.
- **Update-Download hatte keinen Timeout.** Ein hängender Server ließ den Download
  endlos laufen. Neu: Inaktivitäts-Timeout (60 s ohne Daten, per Option änderbar).
- **Update-Dateiname aus dem Renderer erlaubte Pfad-Ausbruch.** `update:download`
  baute das Ziel per `path.join(userData, 'downloads', name)`; ein Name wie
  `../../../../tmp/boese.exe` schrieb außerhalb des Download-Ordners. Neues
  `electron/paths.js` (`childPath`) verwirft Verzeichnisteile und lehnt `..`/`.` ab.
- **`update:openFile` und `models:reveal` öffneten beliebige Pfade.** Beide prüfen
  den Pfad jetzt per `withinRoot()` gegen den Download- bzw. Modellordner.
- **Linux: VRAM wurde der falschen GPU zugeordnet.** Die sysfs-Suche matchte nur
  den Vendor — bei APU + diskreter Radeon-Karte bekam die dGPU den VRAM der iGPU
  und damit ein falsches Modell-Budget. Jetzt wird die PCI-Adresse der Karte mit
  dem lspci-Eintrag abgeglichen (`pciAddressMatches`).
- **VRAM-Schätzung ignorierte explizite Größenangaben.** „RTX 4060 Ti 16GB“ wurde
  als 8 GB geschätzt. Eine GB-Angabe im Gerätenamen hat jetzt Vorrang vor der
  Modell-Tabelle (Laptop-/iGPU-Ablehnung bleibt bestehen).
- **Debug-Log rotierte nur beim App-Start.** In langen Sitzungen wuchs die Datei
  unbegrenzt; die Rotation läuft jetzt auch während der Betriebzeit (150-KB-Limit).

### Changed

- `npm test`: **88** Unit-Tests (vorher 73; +15 für SSE-Restpuffer, Update-Download
  inkl. Schreibfehler/Timeout, Pfad-Guards, Log-Rotation und VRAM-Zuordnung).
  UI-Smoke **23/23**.
- Neue Module: `ui/sse.js` (SSE-Parsing, in Node testbar) und `electron/paths.js`
  (Pfad-Guards für Renderer-Werte).

## [1.4.3] - 2026-11-18

### Fixed

- **Download-Fortsetzung meldete falsche Byte-Zahlen.** Antwortet ein Server auf
  einen Range-Request mit `200` (Range ignoriert) statt `206`, wird die Zieldatei
  neu geschrieben. `downloadFile` (Modelle) und `downloadToFile` (Backends)
  zählten trotzdem ab der alten Dateigröße weiter: gemeldete Bytes > Dateigröße,
  Fortschritt über 100 % und danach die Meldung „Download unvollständig“, obwohl
  die Datei vollständig auf der Platte lag. Bei `200` beginnt der Zähler jetzt bei 0.
- **`removeBackend()` konnte Verzeichnisse außerhalb des Backend-Ordners löschen.**
  Die Prüfung war ein reiner String-Präfixvergleich (`dir.startsWith(installRoot)`)
  ohne `path.resolve()`. Eine aus dem Renderer kommende ID wie `../backends-evil`
  wurde akzeptiert und das Nachbarverzeichnis rekursiv gelöscht. Erlaubt sind
  jetzt nur bekannte Backend-IDs; zusätzlich wird das Ziel per `path.resolve()`
  gegen den Install-Root geprüft.
- **Relative Redirects brachen Downloads ab.** `downloadFile`, `downloadToFile`
  und `backends.getJson` gaben den `Location`-Header unverändert weiter; ein
  relatives Ziel (z. B. `/datei`) ist keine gültige URL. Alle drei lösen Redirects
  jetzt gegen die Ausgangs-URL auf (wie `models.getJson` es bereits tat).
- **Beenden der App konnte den Modell-Server liegenlassen.** Der `before-quit`-
  Handler war async ohne `event.preventDefault()` — Electron wartet nicht darauf.
  Der Handler hält das Beenden jetzt an, stoppt den Server und beendet danach die App.
- **`nvidia-smi`-Parsing: fehlende Zahlenwerte ergaben 0 statt „unbekannt“.**
  `vramBytes`/`vramFreeBytes` (Linux und Windows) liefern jetzt `null`, wenn eine
  Spalte nicht parsebar ist, statt `0 MB` anzuzeigen.

### Changed

- `npm test`: **73** Unit-Tests (vorher 63; +10 für Range/200-Zählung, echte
  206-Fortsetzung, relative Redirects, 416 und `removeBackend`-Traversal).
  `models.downloadFile` ist dafür exportiert.

## [1.4.2] - 2026-11-16

### Added

- **NPU-/Ryzen-AI-Modelle in den Vorschlägen.** Der Katalog enthält jetzt echte,
  per HuggingFace-API verifizierte AMD-Ryzen-AI-Repos mit `genai_config.json` im
  Repo-Root: `amd/Qwen3.5_9B_rai_1.9.0_npu` (RAI 1.9.0, ~15,4 GB), 
  `amd/Qwen3-8B-awq-quant-onnx-hybrid` (~8,8 GB) und
  `amd/Phi-4-mini-instruct-onnx-ryzenai-hybrid` (~5,1 GB). Sie sind mit
  **„Ryzen AI“** gekennzeichnet und werden als kompletter Ordner geladen
  (`onnxSub: null` = Repo-Root ohne README/LICENSE/Logs/`cache/`).
- **Zweite Suchgruppe in der HuggingFace-Suche.** Neben der GGUF-Suche läuft eine
  parallele ONNX-Suche (`filter=onnx`); Treffer mit ONNX-/NPU-Muster im Repo-Namen
  (`onnx`, `ryzenai`, `rai`, `npu`, …) erscheinen als eigene Gruppe
  „ONNX-/Ryzen-AI-Modelle (Ordner-Download)“ unter den GGUF-Treffern und haben
  einen direkten Ordner-Download-Button.
- **`estimateVramFromName()`** in `electron/hardware.js`: schätzt den typischen VRAM
  bekannter GPUs (RTX 40/30, GTX 16, RX 7000/9000, Arc A750/A770) aus dem
  Gerätenamen — Laptop-/Mobil-Varianten und integrierte Grafiken bewusst nicht.
- **Optionale erweiterte Debug-Logdatei.** Neues `electron/logger.js`; Schalter
  **„Erweitertes Log (Debug)“** in Setup → Einstellungen. Schreibt Hardware-,
  Server- und Fehlerdetails nach `<userData>/logs/modelharbor-debug.log`
  (150-KB-Rotation) — hilfreich beim Debuggen von Erkennung/Server/Downloads.

### Fixed

- **dGPU-VRAM wurde nur als 4 GB angezeigt.** Ursache war `Win32_VideoController.
  AdapterRAM` (UInt32, kappt oberhalb von 4 GB). Die Windows-Erkennung liest jetzt
  zusätzlich `HardwareInformation.qwMemorySize` (QWORD) aus der Registry
  (`HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-…}\00*`) und ordnet
  den Wert über die Treiberbeschreibung (`DriverDesc`) der passenden GPU zu. Fehlt
  ein plausibler Wert (< 1 GB bei einer diskreten Karte), greift die
  Namens-Schätzung (`vramApprox: true`). Integrierte GPUs bleiben unverändert.
- **`listLocal` erkannte Ryzen-AI-Ordner nicht.** Voraussetzung war
  `genai_config.json` **plus** `.onnx`/`.onnx.data`. Jetzt genügt eine echte große
  Modelldatei (`.onnx`, `.onnx.data`, `.fconst` oder `.state` ab 50 MB) neben
  `genai_config.json` — reine Config-Ordner bleiben weiterhin draußen.

### Changed

- Suchtreffer tragen jetzt `onnx`/`onnxSub`-Marker; ONNX-Katalogeinträge zeigen
  keine Quant-/Dateiangabe mehr, sondern ihre Kennzeichnung („NPU/ONNX“ bzw.
  „Ryzen AI“).
- `npm test`: **61** Unit-Tests (vorher 53; +8: VRAM-Schätzung, Registry-Zuordnung,
  `parseOnnxFolderFiles`, Ryzen-AI-`listLocal`); UI-Smoke **23/23**.

## [1.4.1] - 2026-11-16

### Added

- **ONNX-Katalog-Vorschläge** im Model-Download-Tab: drei kuratierte, OGA-taugliche
  Repos (Phi-3 Mini 4K, Phi-4 Mini, Llama 3.2 1B) mit `onnx:true` — sie werden wie
  andere Vorschläge angezeigt und per **Mehrfach-Download** als vollständiger
  Modellordner (`genai_config.json` + `.onnx`/`.onnx.data` + Tokenizer) geladen.
- **Python-3.12-Mitinstallation** für das `onnx`-Backend: fehlt ein passendes
  System-Python (3.10–3.12), lädt der Installer die `astral/uv`-Binary, installiert
  eine isolierte Python-3.12-Instanz und baut damit das OGA-Venv (`uv pip install
  onnxruntime-genai`). Kein manuelles Python-Setup mehr nötig.

### Fixed

- **HuggingFace-Redirects** in `getJson` (relative `location`-Pfade) — betraf
  `onnx-community/Llama-3.2-1B-ONNX`, das auf `…-Instruct-GENAI-ONNX` umleitet.
- `pickSystemPython` erkannte bei ausführbarem Test-Befehl (Exec->NULL) fälschlich
  „kein Python" — jetzt über `spawnSync`.

### Changed

- `npm test`: **53** Unit-Tests (vorher 47; +6: ONNX-Katalog, `parseOnnxFiles`,
  `uvAssetFor`); UI-Smoke weiterhin **23/23**.

## [1.4.0] - 2026-11-16

### Added

- **ONNX-/NPU-Modelle (OnnxRuntime GenAI).** ModelHarbor unterstützt jetzt zusätzlich
  zu llama.cpp/GGUF auch ONNX-Modelle: lokale ONNX-Modellordner (`genai_config.json`
  + `.onnx`) erscheinen im Modell-Fenster und werden über einen eigenen OGA-Chat-Server
  gestartet — die Chat-Oberfläche bleibt identisch (OpenAI-kompatibel, SSE-Streaming).
- **`onnx`-Backend** in der Einrichtung: legt ein Python-Venv (3.10–3.12) mit
  `onnxruntime-genai` an und startet darüber den OGA-Server. Basis für AMD-Ryzen-AI-NPU,
  Intel-OpenVINO-NPU, DirectML und CPU — ohne NPU läuft alles als CPU-Fallback.

### Fixed

- **Gemischte Responses** bei `hf`-CLI-Downloads sind hier nicht betroffen; stattdessen:
  **`node --test test/` scheiterte** in der gebündelten Node-Version — das Test-Skript nutzt
  jetzt explizite Globs (`"test/*.test.js"`). *(Hinweis aus 1.3.0, hier fixiert.)*

### Changed

- `npm test`: **47** Unit-Tests (vorher 43), davon 4 neue ONNX-/NPU-Tests
  (`listLocal`, `listInstalled`, `server.js`-Verbindung); UI-Smoke weiterhin **23/23**.
- `electron/onnx_server.py`: erweiterte OpenAI-kompatible Ausgabe (`/health`,
  `chat/completions` mit `stream:true` SSE + Usage + `[DONE]`, `stream:false` JSON).

## [1.3.0] - 2026-11-16

### Fixed

- **Download-Button reagierte nicht**, wenn ein Modell keine herunterladbare
  Datei bot („not available“) oder nicht gefunden wurde: der Katalog-Handler
  brach stillschweigend ab. Jetzt erscheint eine klare Fehlermeldung und der
  Button wird deaktiviert — auch bei fehlender `file`-Referenz im
  Dateipanel-Download.
- **AMD-integrierte GPUs und Intel-Arc-dGPUs falsch klassifiziert.** Bisher
  galt nur Intel generell als „integriert“, wodurch AMD-APU-iGPUs
  (Radeon 6xxM/7xxM/8xxM, Renoir/Phoenix/Cezanne/…) fälschlich als diskret und
  Intel-Arc-Karten fälschlich als integriert erschienen. Neue, hersteller- und
  namensbasierte Klassifikation (`isIntegrated`) korrigiert die Anzeige und den
  Hardware-Mismatch in der Einrichtung.
- **Modell-Budget basierte auf dem iGPU-VRAM** geteilter Speicher. Bei reinen
  APU-Systemen wird das Budget jetzt aus dem System-RAM berechnet und klar als
  „integrierte GPU, geteilter Speicher“ ausgewiesen.
- **Nutzbarkeit des Test-Skripts:** `npm test` nutzt jetzt explizite Glob-Pfade
  statt `node --test test/`, das in der gebündelten Node-Version fehlschlug.

### Added

- **AMD-NPUs klar benannt:** werden nicht über ROCm/llama.cpp, sondern über die
  Ryzen-AI-Software (ONNX-Runtime) angesprochen. Die Einrichtung zeigt dafür
  einen eigenen Hinweistext, statt irreführend „experimentell“ zu melden.
- 6 neue Unit-Tests zur integrated/discrete-Klassifikation
  (`test/unit.test.js`, `isIntegrated`).

### Changed

- `npm test`: 43 Unit-Tests (vorher 37) + 23 UI-Smoke-Checks, alle grün.

## [1.2.2] - 2026-11-15

### Fixed

- **`ReferenceError: activeUpdate is not defined` beim Update-Download.** Der
  IPC-Handler `update:download` nutzte die Variable `activeUpdate`, ohne sie zu
  deklarieren (nur `activeDownload` existierte). Unter `'use strict'` brach
  damit jeder Klick auf „Jetzt aktualisieren“ und „Erneut versuchen“ ab; im
  Renderer erschien „Download fehlgeschlagen: … ReferenceError: activeUpdate is
  not defined“. Die Variable ist jetzt deklariert, die Logik bleibt unverändert:
  ein zweiter paralleler Download wird wieder sauber mit „Ein Update-Download
  läuft bereits.“ abgewiesen.

### Changed

- **README komplett auf Englisch.** Struktur, Tabellen, Code-Blöcke und URLs
  unverändert; Versionstabelle auf 1.2.2 aktualisiert, Hinweis auf die
  Sprachumschaltung und den zweisprachigen Lizenztext ergänzt.

## [1.2.1] - 2026-11-15

### Added

- **Englische Oberfläche über Sprachauswahl (Deutsch/Englisch).** Die Sprache
  lässt sich beim ersten Start im Einrichtungs-Workflow und jederzeit im
  Einstellungsbereich des Setup-Views umschalten. Der Wechsel wirkt sofort
  ohne Neustart: alle statischen Texte, Dialoge, Toasts, Preset-Namen,
  Modellkarten und Fit-Badges werden neu gerendert.
- Die gewählte Sprache wird in `settings.json` (`language`) gespeichert und
  beim Start wieder geladen; unbekannte Werte fallen auf Deutsch zurück.
- Fehlermeldungen aus dem Main-Prozess (laufender Download, fehlendes Backend,
  laufender Update-Download) folgen der gewählten Sprache.

## [1.0.1] - 2026-11-14

### Security

- **Replace `extract-zip` 2.0.1** with a self-contained `yauzl`-based extractor
  (`extractZipSafe`). Every archive entry is normalized and checked against the
  target directory, symlinks and absolute paths are rejected. Closes
  CVE-2026-19693 and CVE-2026-56876 (arbitrary file writes via symlink archive
  entries).
- **Pin `minimatch` to 11.0.1** for `app-builder-lib` and `@electron/universal`
  via npm overrides. Closes CVE-2026-118764 (globparts amplification DoS) in
  the build-time dependency tree. `glob`/`@electron/asar` keep their
  unaffected 3.x line.

### Fixed

- Recognize `cudart` packages with and without a build number in the asset
  name on all platforms.
- Associate the ModelHarbor window correctly on Linux
  (`desktopName` + `syncDesktopName`); document the AppImage sandbox hint in
  the README.

### Added

- Show tokens per second after every chat response.
- README rewrite in more natural German, plus a download hint pointing to
  the GitHub Releases page.

### Changed

- Add regression tests for the safe ZIP extraction (traversal, absolute
  paths, symlinks, normalized escapes) in `test/zip-security.test.js`
  (28 tests total, all green).
- Update the README third-party component list (`yauzl` instead of
  `extract-zip`).

## [1.0.0] - 2026-11-14

### Added

- ModelHarbor 1.0.0: local AI chat models with one click.
- Hardware detection (GPU/VRAM, NPU, RAM) with per-machine backend and model
  recommendations.
- llama.cpp backend installer (official ggml-org releases) for Windows,
  Linux and macOS, incl. CUDA, Vulkan, ROCm, SYCL, OpenVINO and CPU builds.
- HuggingFace model catalog, search, split-file download with resume and
  local model management.
- Four sampling presets (Balanced, Creative, Deterministic, Code / Reasoning)
  mapped to llama-server flags.
- German UI with chat streaming, reasoning display and token usage.

### License

- ModelHarbor License 1.0: free use, distribution only under license.
