/* ModelHarbor — i18n (de/en). Klassisches Script im Renderer, CommonJS im Main-Prozess. */
(function (root) {
  'use strict';

  const DEFAULT_LANG = 'de';
  const LANGS = [
    { id: 'de', label: 'Deutsch' },
    { id: 'en', label: 'English' },
  ];

  /**
   * Nachrichten-Katalog: key -> { de, en }.
   * Platzhalter in {geschweiften Klammern} werden von t() ersetzt.
   */
  const MESSAGES = {
    /* ----------------------------- Allgemein ----------------------------- */
    'common.close': { de: 'Schließen', en: 'Close' },
    'common.cancel': { de: 'Abbrechen', en: 'Cancel' },
    'common.confirm': { de: 'Bestätigen', en: 'Confirm' },
    'common.delete': { de: 'Löschen', en: 'Delete' },
    'common.unknown': { de: 'unbekannt', en: 'unknown' },
    'common.error': { de: 'Fehler: {message}', en: 'Error: {message}' },
    'common.notifications': { de: 'Benachrichtigungen', en: 'Notifications' },
    'common.copy': { de: 'Kopieren', en: 'Copy' },

    /* ----------------------------- Navigation ----------------------------- */
    'brand.subtitle': { de: 'Lokale KI-Modelle', en: 'Local AI models' },
    'nav.chat': { de: 'Chat', en: 'Chat' },
    'nav.models': { de: 'Modelle', en: 'Models' },
    'nav.server': { de: 'Server', en: 'Server' },
    'nav.bench': { de: 'Benchmark', en: 'Benchmark' },
    'nav.setup': { de: 'Einrichtung', en: 'Setup' },
    'nav.agent': { de: 'Agent', en: 'Agent' },

    /* ----------------------------- Sidebar ----------------------------- */
    'sidebar.detecting': { de: 'Hardware wird erkannt …', en: 'Detecting hardware …' },
    'sidebar.hardware': { de: 'Hardware', en: 'Hardware' },
    'sidebar.cpuOnly': { de: 'CPU only', en: 'CPU only' },
    'sidebar.backend': { de: 'Backend', en: 'Backend' },
    'sidebar.notConfigured': { de: 'nicht eingerichtet', en: 'not configured' },
    'sidebar.backendRunning': { de: 'läuft gerade', en: 'currently running' },
    'sidebar.backendChosen': { de: 'gewählt (Server-Tab)', en: 'selected (Server tab)' },
    'sidebar.backendRecommended': { de: 'Empfehlung für diese Hardware', en: 'recommended for this hardware' },
    'sidebar.backendNotInstalled': { de: 'noch nicht installiert', en: 'not installed yet' },
    'sidebar.backendMissing': { de: 'kein Backend verfügbar', en: 'no backend available' },
    'sidebar.model': { de: 'Modell', en: 'Model' },
    'sidebar.loading': { de: 'lädt …', en: 'loading …' },
    'sidebar.noneLoaded': { de: 'keins geladen', en: 'none loaded' },

    /* ----------------------------- Chat ----------------------------- */
    'chat.noModel': { de: 'Kein Modell geladen', en: 'No model loaded' },
    'chat.modelLoading': { de: 'Modell wird geladen …', en: 'Loading model …' },
    'chat.preset': { de: 'Preset', en: 'Preset' },
    'chat.switchModel': { de: 'Modell wechseln', en: 'Switch model' },
    'chat.unloadTitle': { de: 'Modell aus dem Speicher entladen', en: 'Unload the model from memory' },
    'chat.unload': { de: 'Entladen', en: 'Unload' },
    'chat.unloading': { de: 'Entlade …', en: 'Unloading …' },
    'chat.reloadTitle': { de: 'Zuletzt geladenes Modell wieder laden', en: 'Load the most recent model again' },
    'chat.reload': { de: 'Letztes Modell laden', en: 'Load last model' },
    'chat.emptyTitle': { de: 'Noch kein Modell geladen', en: 'No model loaded yet' },
    'chat.emptyText': {
      de: 'Wähle ein Modell aus dem Katalog — ModelHarbor prüft vorher, ob es zu deiner Hardware passt.',
      en: 'Pick a model from the catalog — ModelHarbor checks first whether it fits your hardware.',
    },
    'chat.browseModels': { de: 'Modelle ansehen', en: 'Browse models' },
    'chat.inputPlaceholder': {
      de: 'Nachricht schreiben … (Enter = senden, Shift+Enter = neue Zeile)',
      en: 'Write a message … (Enter = send, Shift+Enter = new line)',
    },
    'chat.messageLabel': { de: 'Nachricht', en: 'Message' },
    'chat.loadToChat': { de: 'Modell laden, um zu chatten', en: 'Load a model to start chatting' },
    'chat.enterHint': { de: 'Enter = senden · Shift+Enter = neue Zeile', en: 'Enter = send · Shift+Enter = new line' },
    'chat.sendTitle': { de: 'Senden (Enter)', en: 'Send (Enter)' },
    'chat.stopTitle': { de: 'Antwort stoppen (Esc)', en: 'Stop response (Esc)' },
    'chat.you': { de: 'Du', en: 'You' },
    'chat.assistant': { de: 'Assistent', en: 'Assistant' },
    'chat.attachFileTitle': { de: 'Datei anhängen (Text, PDF, DOCX)', en: 'Attach a file (text, PDF, DOCX)' },
    'chat.attachImageTitle': { de: 'Bild anhängen (Vision-Modell)', en: 'Attach an image (vision model)' },
    'chat.attachNoVision': {
      de: 'Dieses Modell kann keine Bilder sehen — es fehlt ein Vision-Projektor (mmproj)',
      en: 'This model cannot see images — a vision projector (mmproj) is missing',
    },
    'chat.attachRemove': { de: 'Anhang entfernen', en: 'Remove attachment' },
    'chat.attachLimit': { de: 'Maximal {max} Anhänge pro Nachricht', en: 'At most {max} attachments per message' },
    'chat.attachDropFailed': { de: 'Datei konnte nicht gelesen werden', en: 'The file could not be read' },
    'chat.attachChars': { de: '{count} Zeichen', en: '{count} characters' },
    'chat.reasoning': { de: 'Gedankengang · {count} Zeichen', en: 'Reasoning · {count} characters' },
    'chat.serverError': { de: 'Server-Fehler {status}: {body}', en: 'Server error {status}: {body}' },
    'chat.tokenInfo': { de: '{prompt} Prompt-Token · {completion} Antwort-Token{tps}', en: '{prompt} prompt tokens · {completion} response tokens{tps}' },
    'chat.stopped': { de: '— gestoppt —', en: '— stopped —' },
    'chat.error': { de: 'Fehler: {message}', en: 'Error: {message}' },
    'chat.switchModelTitle': { de: 'Modell wechseln', en: 'Switch model' },
    'chat.switchModelMessage': {
      de: 'Es ist bereits ein Modell geladen. Entladen und das neue laden?',
      en: 'A model is already loaded. Unload it and load the new one?',
    },
    'chat.unloadAndLoad': { de: 'Entladen & laden', en: 'Unload & load' },

    /* ----------------------------- Modelle ----------------------------- */
    'models.title': { de: 'Modelle', en: 'Models' },
    'models.subtitle': { de: 'Empfehlungen passend zu deiner Hardware', en: 'Recommendations matching your hardware' },
    'models.openFolder': { de: 'Ordner öffnen', en: 'Open folder' },
    'models.tabsLabel': { de: 'Modell-Ansichten', en: 'Model views' },
    'models.tabRecommended': { de: 'Empfohlen', en: 'Recommended' },
    'models.tabSearch': { de: 'HuggingFace durchsuchen', en: 'Search HuggingFace' },
    'models.tabInstalled': { de: 'Installiert', en: 'Installed' },
    'models.searchPlaceholder': { de: 'z. B. qwen3, llama 3.1, mistral, coder …', en: 'e.g. qwen3, llama 3.1, mistral, coder …' },
    'models.searchButton': { de: 'Suchen', en: 'Search' },
    'models.searchHint': {
      de: 'Durchsucht HuggingFace nach GGUF-Modellen, sortiert nach Downloads.',
      en: 'Searches HuggingFace for GGUF models, sorted by downloads.',
    },
    'models.catalogLoading': { de: 'Katalog wird geladen …', en: 'Loading catalog …' },
    'models.catalogError': { de: 'Katalog konnte nicht geladen werden: {message}', en: 'Could not load the catalog: {message}' },
    'models.searching': { de: 'Suche …', en: 'Searching …' },
    'models.searchError': { de: 'Suche fehlgeschlagen: {message}', en: 'Search failed: {message}' },
    'models.noResults': { de: 'Keine Treffer.', en: 'No results.' },
    'models.rowMeta': { de: '{downloads} Downloads · {likes} Likes', en: '{downloads} downloads · {likes} likes' },
    'models.loadingFiles': { de: 'Lade Dateiliste …', en: 'Loading file list …' },
    'models.filePanelSub': { de: '{count} Quantisierungen · {downloads} Downloads', en: '{count} quantizations · {downloads} downloads' },
    'models.split': { de: 'mehrteilig', en: 'multi-part' },
    'models.download': { de: 'Herunterladen', en: 'Download' },
    'models.onnxFolder': { de: 'ONNX-Ordner', en: 'ONNX folder' },
    'models.onnxBadge': { de: 'NPU/ONNX', en: 'NPU/ONNX' },
    'models.groupGguf': { de: 'GGUF-Modelle (Einzeldatei)', en: 'GGUF models (single file)' },
    'models.groupOnnx': { de: 'ONNX-/Ryzen-AI-Modelle (Ordner-Download)', en: 'ONNX / Ryzen AI models (folder download)' },
    'models.onnxFiles': { de: '{count} Dateien', en: '{count} files' },
    'models.showFiles': { de: 'Dateien ansehen', en: 'Show files' },
    'models.openChat': { de: 'Chat öffnen', en: 'Open chat' },
    'models.load': { de: 'Laden', en: 'Load' },
    'models.revealTitle': { de: 'Im Ordner zeigen', en: 'Show in folder' },
    'models.externalBadge': { de: 'Extern', en: 'External' },

    /* Backend je Modell: welche Engine startet (llama.cpp vs. ONNX Runtime) */
    'backend.onnx': { de: 'ONNX Runtime', en: 'ONNX Runtime' },
    'backend.llama': { de: 'llama.cpp', en: 'llama.cpp' },
    'backend.missing': { de: 'Backend fehlt', en: 'backend missing' },
    'backend.titleLlama': {
      de: 'llama.cpp mit dem Backend „{backend}". GGUF-Modelle laufen immer über llama.cpp — welcher Build startet, entscheiden die installierten Backends und die Hardware-Empfehlung.',
      en: 'llama.cpp with the "{backend}" backend. GGUF models always run through llama.cpp — which build starts is decided by the installed backends and the hardware recommendation.',
    },
    'backend.titleOnnx': {
      de: 'ONNX Runtime (GenAI). ONNX-Modelle laufen nicht über llama.cpp, sie brauchen das ONNX-Backend.',
      en: 'ONNX Runtime (GenAI). ONNX models do not run through llama.cpp — they need the ONNX backend.',
    },
    'backend.titleMissing': {
      de: 'Für dieses Modell ist kein passendes Backend installiert. Installiere es in der Einrichtung.',
      en: 'No matching backend is installed for this model. Install it in Setup.',
    },
    'server.backend': { de: 'Backend', en: 'Backend' },
    'server.backendHint': {
      de: 'Welche Engine beim Start läuft. GGUF-Modelle laufen immer über llama.cpp — hier wählst du die Variante.',
      en: 'Engine used when the model starts. GGUF models always run on llama.cpp — this picks the variant.',
    },
    'server.backendAuto': { de: 'Automatisch (Empfehlung: {name})', en: 'Automatic (recommended: {name})' },
    'server.backendAutoNone': { de: 'keine Empfehlung', en: 'no recommendation' },
    'server.backendNone': { de: 'Kein Backend installiert', en: 'No backend installed' },
    'server.backendOnnx': { de: 'ONNX Runtime (fest)', en: 'ONNX Runtime (fixed)' },
    'server.backendOnnxHint': {
      de: 'ONNX-Modelle laufen immer über ONNX Runtime — keine andere Wahl möglich.',
      en: 'ONNX models always run on ONNX Runtime — no other choice possible.',
    },
    'server.backendRunning': { de: 'Läuft mit Backend', en: 'Running on backend' },
    'server.backendSaved': { de: 'Backend gespeichert', en: 'Backend saved' },
    'server.restartToApply': {
      de: 'Die Wahl greift beim nächsten Serverstart.',
      en: 'The choice applies on the next server start.',
    },

    /* ----------------------------- Benchmark ----------------------------- */
    'bench.title': { de: 'Benchmark', en: 'Benchmark' },
    'bench.subtitle': {
      de: 'Prompt-Verarbeitung und Token-Geschwindigkeit des laufenden Modells messen',
      en: 'Measure prompt processing and token speed of the running model',
    },
    'bench.run': { de: 'Benchmark starten', en: 'Run benchmark' },
    'bench.stop': { de: 'Abbrechen', en: 'Cancel' },
    'bench.current': { de: 'Aktuelles Modell', en: 'Current model' },
    'bench.needModel': {
      de: 'Kein Modell geladen — lade zuerst ein Modell, dann messen.',
      en: 'No model loaded — load a model first, then measure.',
    },
    'bench.hint': {
      de: 'Drei Lastfälle laufen nacheinander (kaltes Sampling, fester Seed): kurzer, mittlerer und langer Prompt. Prefill = Prompt-Verarbeitung, Gen = Token-Ausgabe.',
      en: 'Three workloads run one after another (deterministic sampling, fixed seed): short, medium and long prompt. Prefill = prompt processing, Gen = token output.',
    },
    'bench.case': { de: 'Lastfall', en: 'Workload' },
    'bench.case.short': { de: 'Kurz', en: 'Short' },
    'bench.case.medium': { de: 'Mittel', en: 'Medium' },
    'bench.case.long': { de: 'Lang', en: 'Long' },
    'bench.promptTokens': { de: 'Prompt-Token', en: 'Prompt tokens' },
    'bench.completionTokens': { de: 'Antwort-Token', en: 'Completion tokens' },
    'bench.ttft': { de: 'TTFT (ms)', en: 'TTFT (ms)' },
    'bench.prefill': { de: 'Prefill', en: 'Prefill' },
    'bench.gen': { de: 'Generierung', en: 'Generation' },
    'bench.history': { de: 'Verlauf', en: 'History' },
    'bench.when': { de: 'Zeitpunkt', en: 'When' },
    'bench.model': { de: 'Modell', en: 'Model' },
    'bench.backend': { de: 'Backend', en: 'Backend' },
    'bench.empty': {
      de: 'Noch keine Messungen — starte den ersten Benchmark.',
      en: 'No measurements yet — run the first benchmark.',
    },
    'bench.clear': { de: 'Verlauf löschen', en: 'Clear history' },
    'bench.cleared': { de: 'Verlauf gelöscht', en: 'History cleared' },
    'bench.remove': { de: 'Eintrag löschen', en: 'Delete entry' },
    'bench.saved': { de: 'Gespeichert: {gen} tok/s im Durchschnitt', en: 'Saved: {gen} tok/s on average' },
    'bench.failed': { de: 'Benchmark fehlgeschlagen: {message}', en: 'Benchmark failed: {message}' },
    'bench.aborted': { de: 'Benchmark abgebrochen', en: 'Benchmark cancelled' },
    'bench.progress': { de: 'Läuft: {name} ({done}/{total}) …', en: 'Running: {name} ({done}/{total}) …' },
    'bench.finishing': { de: 'Werte werden gespeichert …', en: 'Saving results …' },
    'bench.prefillShort': { de: 'Prefill', en: 'Prefill' },

    /* ----------------------------- Agent (Mini-Agent / Computer-Nutzung) ----------------------------- */
    'agent.title': { de: 'Agent', en: 'Agent' },
    'agent.subtitle': {
      de: 'Das Modell bedient den PC — du sagst in Sprache, was passieren soll, das Modell führt es lokal aus.',
      en: 'The model operates the PC — you say in natural language what should happen, the model runs it locally.',
    },
    'agent.statusTitle': { de: 'Status', en: 'Status' },
    'agent.readyTitle': { de: 'So funktioniert der Mini-Agent', en: 'How the mini-agent works' },
    'agent.readyText': {
      de: 'Ein Mini-Agent verbindet das lokale Modell mit dem Rechner: Du beschreibst die Aufgabe in einem Satz, das Modell zerlegt sie in einzelne Schritte und steuert den PC dafür. Es macht Screenshots vom Bildschirm, klickt, tippt und öffnet Programme — so wie ein Mensch am Schreibtisch, nur auf Basis deiner Anweisung.',
      en: 'A mini-agent connects the local model with the computer: you describe the task in a sentence, the model breaks it into single steps and operates the PC for it. It takes screenshots of the screen, clicks, types and opens programs — like a human at a desk, but driven by your instruction.',
    },
    'agent.how1Title': { de: '1 · Aufgabe in Sprache', en: '1 · Task in natural language' },
    'agent.how1Text': {
      de: 'Du schreibst z. B. „Öffne den Taschenrechner und rechne 12 mal 47“. Das Modell braucht dafür kein fertiges Skript — es versteht den Wunsch direkt.',
      en: 'You type e.g. “Open the calculator and compute 12 times 47”. The model needs no pre-made script — it understands the request directly.',
    },
    'agent.how2Title': { de: '2 · Modell plant Schritte', en: '2 · Model plans steps' },
    'agent.how2Text': {
      de: 'Das Modell überlegt, welche Aktionen nötig sind (Programm starten, Fenster finden, klicken, eingeben) und wählt dafür Werkzeuge aus.',
      en: 'The model works out which actions are needed (start a program, find a window, click, type) and picks tools for them.',
    },
    'agent.how3Title': { de: '3 · Ausführung auf dem PC', en: '3 · Execution on the PC' },
    'agent.how3Text': {
      de: 'Der Agent macht einen Screenshot, erkennt die Bildschirminhalte und führt die Aktion aus. Nach jedem Schritt prüft er das Ergebnis per neuem Screenshot, bis die Aufgabe erledigt ist.',
      en: 'The agent takes a screenshot, recognizes the screen content and performs the action. After each step it re-checks the result with a new screenshot until the task is done.',
    },
    'agent.how4Title': { de: '4 · Bericht', en: '4 · Report' },
    'agent.how4Text': {
      de: 'Zum Schluss fasst das Modell zusammen, was es getan hat — und du kannst nachjustieren oder abbrechen.',
      en: 'Finally the model summarizes what it did — and you can adjust or cancel.',
    },
    'agent.requirementsTitle': { de: 'Anforderungen', en: 'Requirements' },
    'agent.requirement1': {
      de: 'Vision-fähiges Modell (kann Screenshots „sehen“) — sonst erkennt es den Bildschirm nicht.',
      en: 'A vision-capable model (can “see” screenshots) — otherwise it cannot read the screen.',
    },
    'agent.requirement2': {
      de: 'Tool-/Function-Calling oder strukturierte JSON-Ausgabe, damit es Aktionen ansteuern kann.',
      en: 'Tool/function calling or structured JSON output so it can drive actions.',
    },
    'agent.requirement3': {
      de: 'Großzügiger Kontext (mind. 8k, besser 16k+), damit mehrere Screenshots und die Aufgabe in den Kontext passen.',
      en: 'A generous context (at least 8k, better 16k+) so several screenshots and the task fit into context.',
    },
    'agent.requirement4': {
      de: 'Genügend VRAM/RAM, damit das Modell flüssig antwortet — Computer-Nutzung ist eine Kette vieler Einzelschritte.',
      en: 'Enough VRAM/RAM so the model responds fluidly — computer use is a long chain of small steps.',
    },
    'agent.modelsTitle': { de: 'Geeignete Modell-Klassen', en: 'Suitable model classes' },
    'agent.modelsHint': {
      de: 'Die Eignung hängt von deiner Hardware ab (VRAM und Arbeitsspeicher), nicht nur vom Modellnamen. Diese Tabelle sortiert die Klassen danach, was wofür reicht.',
      en: 'Suitability depends on your hardware (VRAM and system RAM), not just the model name. This table sorts the classes by what works for which setup.',
    },
    'agent.modelsColClass': { de: 'Modell-Klasse', en: 'Model class' },
    'agent.modelsColNeeds': { de: 'Braucht', en: 'Needs' },
    'agent.modelsColFits': { de: 'Läuft gut ab', en: 'Runs well from' },
    'agent.modelsColNote': { de: 'Hinweis', en: 'Note' },
    'agent.model.mid': { de: 'Mittelgroß · 7–9B', en: 'Mid-size · 7–9B' },
    'agent.model.midNeeds': { de: '8 GB VRAM', en: '8 GB VRAM' },
    'agent.model.midFits': { de: '12 GB VRAM', en: '12 GB VRAM' },
    'agent.model.midNote': {
      de: 'Gut für Alltag und einfache PC-Aufgaben. Läuft schnell und zuverlässig.',
      en: 'Great for everyday use and simple PC tasks. Fast and reliable.',
    },
    'agent.model.large': { de: 'Groß · 14–32B (aktiv ~3–9B)', en: 'Large · 14–32B (active ~3–9B)' },
    'agent.model.largeNeeds': { de: '12–16 GB VRAM oder 32 GB RAM', en: '12–16 GB VRAM or 32 GB RAM' },
    'agent.model.largeFits': { de: '16 GB VRAM', en: '16 GB VRAM' },
    'agent.model.largeNote': {
      de: 'Bessere Planung und Schrittfolgen — spürbar stärker beim Zerlegen komplexer Aufgaben.',
      en: 'Better planning and step sequencing — noticeably stronger at breaking down complex tasks.',
    },
    'agent.model.moe': { de: 'MoE · große Klasse (z. B. 30B A3B)', en: 'MoE · large class (e.g. 30B A3B)' },
    'agent.model.moeNeeds': { de: '16–24 GB VRAM', en: '16–24 GB VRAM' },
    'agent.model.moeFits': { de: '24 GB VRAM', en: '24 GB VRAM' },
    'agent.model.moeNote': {
      de: 'Hohe Qualität, aber nur wenige aktive Parameter je Token — sehr gut, wenn der Speicher es hergibt.',
      en: 'High quality but few active parameters per token — excellent if memory allows.',
    },
    'agent.model.small': { de: 'Klein · ≤4B', en: 'Small · ≤4B' },
    'agent.model.smallNeeds': { de: '4–6 GB VRAM oder CPU', en: '4–6 GB VRAM or CPU' },
    'agent.model.smallFits': { de: '8 GB VRAM', en: '8 GB VRAM' },
    'agent.model.smallNote': {
      de: 'Nur für sehr einfache, stark strukturierte Aufgaben — stolpert über unerwartete Bildschirme.',
      en: 'Only for very simple, strongly structured tasks — stumbles on unexpected screens.',
    },
    'agent.model.yourHardware': { de: 'Deine Hardware', en: 'Your hardware' },
    'agent.model.noneDetected': { de: 'keine GPU erkannt', en: 'no GPU detected' },
    'agent.model.cpuOnly': { de: 'nur CPU (langsam)', en: 'CPU only (slow)' },
    'agent.model.recommend': { de: 'Empfehlung für dich', en: 'Recommended for you' },
    'agent.model.recommendHint': {
      de: 'Fasse dich fürs Ausprobieren an die kleinere Klasse — Computer-Nutzung ist iterativ, schnell schlägt groß am Anfang.',
      en: 'Stick to the smaller class to start — computer use is iterative, and speed beats size at first.',
    },
    'agent.visionTitle': { de: 'Vision-Hinweis', en: 'Vision note' },
    'agent.visionText': {
      de: 'Computer-Nutzung ist ohne Vision nicht möglich: Das Modell muss den Bildschirm sehen. Modelle ohne Vision-Projektor (mmproj) können höchstens Dateien lesen oder Befehle ausgeben, aber nicht den Bildschirm bedienen.',
      en: 'Computer use is impossible without vision: the model must see the screen. Models without a vision projector (mmproj) can at most read files or issue commands, but cannot operate the screen.',
    },
    'agent.toolsTitle': { de: 'Werkzeuge, die der Agent bekommt', en: 'Tools the agent is given' },
    'agent.toolsText': {
      de: 'Screenshot, Klick, Text eingeben, Tasten drücken, Dateien/Ordner öffnen, Terminal-Befehle, Fenster steuern und Zwischenablage. Diese Bausteine werden vom Modell per Function-Calling angesteuert.',
      en: 'Screenshot, click, type, key press, open files/folders, run terminal commands, manage windows and the clipboard. The model drives these via function calling.',
    },
    'agent.hardwareTitle': { de: 'Hardware-Klassen', en: 'Hardware tiers' },
    'agent.hardware.gpu8': { de: '8 GB GPU', en: '8 GB GPU' },
    'agent.hardware.gpu8Rec': { de: '7–9B mit Vision', en: '7–9B with vision' },
    'agent.hardware.gpu12': { de: '12 GB GPU', en: '12 GB GPU' },
    'agent.hardware.gpu12Rec': { de: '8B schnell / 14–32B mit Offload', en: '8B fast / 14–32B with offload' },
    'agent.hardware.gpu16': { de: '16 GB GPU', en: '16 GB GPU' },
    'agent.hardware.gpu16Rec': { de: '14–32B flüssig', en: '14–32B fluid' },
    'agent.hardware.gpu24': { de: '24 GB GPU', en: '24 GB GPU' },
    'agent.hardware.gpu24Rec': { de: 'Große MoE-Klasse', en: 'Large MoE class' },
    'agent.hardware.ram32': { de: '32 GB RAM, keine GPU', en: '32 GB RAM, no GPU' },
    'agent.hardware.ram32Rec': { de: '7–9B im RAM (langsam, aber möglich)', en: '7–9B in RAM (slow, but possible)' },

    'models.externalTitle': {
      de: 'Aus einem zusätzlichen Ordner — laden ja, löschen nein',
      en: 'From an additional folder — load yes, delete no',
    },
    'models.fromFolder': { de: 'aus {dir}', en: 'from {dir}' },
    'ms.button': { de: 'Einstellungen', en: 'Settings' },
    'ms.title': { de: 'Modell-Einstellungen', en: 'Model settings' },
    'ms.hint': {
      de: 'Gilt nur für dieses Modell. Änderungen werden beim nächsten Laden angewendet.',
      en: 'Applies to this model only. Changes take effect on the next load.',
    },
    'ms.hintLoaded': {
      de: 'Dieses Modell ist gerade geladen — zum Anwenden bitte neu laden.',
      en: 'This model is currently loaded — reload it to apply changes.',
    },
    'ms.ctx': { de: 'Kontextfenster', en: 'Context window' },
    'ms.ctxHint': { de: 'Tokens, die das Modell gleichzeitig „sieht“', en: 'Tokens the model can see at once' },
    'ms.nativeCtx': { de: 'Kontextfenster des Modells: {ctx} Tokens', en: 'Model context window: {ctx} tokens' },
    'ms.nativeCtxUnknown': {
      de: 'Kontextfenster des Modells nicht auslesbar',
      en: 'Model context window could not be read',
    },
    'ms.ctxExceeds': {
      de: 'Über dem trainierten Kontextfenster ({ctx} Tokens) — Qualität kann leiden; RoPE-Skalierung kann helfen.',
      en: 'Beyond the trained context window ({ctx} tokens) — quality may suffer; RoPE scaling can help.',
    },
    'ms.gpuLayers': { de: 'GPU-Layers', en: 'GPU layers' },
    'ms.gpuLayersHint': { de: '999 = alles auf die GPU', en: '999 = everything on the GPU' },
    'ms.flashAttn': { de: 'Flash-Attention', en: 'Flash attention' },
    'ms.flashAttnHint': {
      de: 'Schneller und weniger Speicher; für quantisierten V-Cache erforderlich',
      en: 'Faster and less memory; required for a quantized V cache',
    },
    'ms.auto': { de: 'Auto', en: 'Auto' },
    'ms.on': { de: 'An', en: 'On' },
    'ms.off': { de: 'Aus', en: 'Off' },
    'ms.cacheSection': { de: 'KV-Cache-Quantisierung', en: 'KV cache quantization' },
    'ms.cacheHint': {
      de: 'Kleinerer Cache = mehr Kontext im selben Speicher. Geringe Qualitätseinbußen möglich.',
      en: 'Smaller cache = more context in the same memory. Slight quality loss possible.',
    },
    'ms.cacheK': { de: 'K-Cache', en: 'K cache' },
    'ms.cacheV': { de: 'V-Cache', en: 'V cache' },
    'ms.vNeedsFa': {
      de: 'Quantisierter V-Cache erzwingt Flash-Attention (llama.cpp-Vorgabe).',
      en: 'A quantized V cache forces flash attention (llama.cpp requirement).',
    },
    'ms.kvEstimate': {
      de: 'KV-Cache bei {ctx} Tokens: ~{gb} GB · {pct} % von f16',
      en: 'KV cache at {ctx} tokens: ~{gb} GB · {pct} % of f16',
    },
    'ms.advanced': { de: 'Erweitert', en: 'Advanced' },
    'ms.batchSize': { de: 'Batch-Größe', en: 'Batch size' },
    'ms.ubatchSize': { de: 'Micro-Batch', en: 'Micro batch' },
    'ms.threads': { de: 'CPU-Threads', en: 'CPU threads' },
    'ms.mlock': { de: 'Modell im RAM halten (mlock)', en: 'Keep model in RAM (mlock)' },
    'ms.backend': { de: 'Standard-Backend', en: 'Default backend' },
    'ms.backendHint': { de: 'Für dieses Modell beim Start verwenden (statt der Empfehlung)', en: 'Use for this model on start (instead of the recommendation)' },
    'ms.backendAuto': { de: 'Auto (Empfehlung)', en: 'Auto (recommended)' },
    'ms.noMmap': { de: 'mmap deaktivieren', en: 'Disable mmap' },
    'ms.ropeFreqBase': { de: 'RoPE-Frequenzbasis', en: 'RoPE frequency base' },
    'ms.ropeFreqScale': { de: 'RoPE-Frequenzskalierung', en: 'RoPE frequency scale' },
    'ms.default': { de: 'Standard', en: 'Default' },
    'ms.save': { de: 'Speichern', en: 'Save' },
    'ms.reset': { de: 'Auf Standard zurücksetzen', en: 'Reset to defaults' },
    'ms.saved': {
      de: 'Modell-Einstellungen gespeichert — gelten beim nächsten Laden',
      en: 'Model settings saved — applied on the next load',
    },
    'ms.savedLoaded': {
      de: 'Gespeichert. Modell neu laden, um die Einstellungen anzuwenden.',
      en: 'Saved. Reload the model to apply the settings.',
    },
    'ms.resetDone': { de: 'Modell-Einstellungen zurückgesetzt', en: 'Model settings reset' },
    'ms.badgeTitle': { de: 'Eigene Einstellungen: {summary}', en: 'Custom settings: {summary}' },
    'ms.custom': { de: 'Eigene', en: 'Custom' },
    'server.title': { de: 'Server', en: 'Server' },
    'server.subtitle': {
      de: 'Lokaler API-Server für Agenten und andere Apps — OpenAI-kompatibel',
      en: 'Local API server for agents and other apps — OpenAI compatible',
    },
    'server.running': { de: 'Läuft', en: 'Running' },
    'server.stopped': { de: 'Gestoppt', en: 'Stopped' },
    'server.starting': { de: 'Startet …', en: 'Starting …' },
    'server.model': { de: 'Modell', en: 'Model' },
    'server.modelPlaceholder': { de: 'Modell wählen …', en: 'Choose a model …' },
    'server.noModels': {
      de: 'Noch keine Modelle vorhanden — erst eines herunterladen oder einen Ordner hinzufügen.',
      en: 'No models yet — download one or add a folder first.',
    },
    'server.preset': { de: 'Preset', en: 'Preset' },
    'server.ctx': { de: 'Kontextgröße (Token)', en: 'Context size (tokens)' },
    'server.ctxHint': { de: 'Für dieses Modell beim Start (0 = automatisch aus dem Modell)', en: 'For this model on start (0 = automatic from model)' },
    'server.start': { de: 'Server starten', en: 'Start server' },
    'server.stop': { de: 'Server stoppen', en: 'Stop server' },
    'server.access': { de: 'Zugang', en: 'Access' },
    'server.port': { de: 'Port', en: 'Port' },
    'server.portHint': { de: 'Feste Adresse für Agenten (1024–65535)', en: 'Stable address for agents (1024–65535)' },
    'server.lan': { de: 'Im LAN erreichbar', en: 'Reachable on the LAN' },
    'server.lanHint': {
      de: 'Bindet an 0.0.0.0 — andere Geräte im Netzwerk können zugreifen',
      en: 'Binds to 0.0.0.0 — other devices on the network can connect',
    },
    'server.apiKey': { de: 'API-Key', en: 'API key' },
    'server.apiKeyHint': { de: 'Immer aktiv — der Server startet nie ohne Key. Chat und Agenten benutzen ihn automatisch.', en: 'Always on — the server never starts without a key. Chat and agents use it automatically.' },
    'server.apiKeyPlaceholder': { de: 'Leer lassen = neuen Key erzeugen', en: 'Leave empty to generate a new key' },
    'server.generateKey': { de: 'Key neu erzeugen', en: 'Regenerate key' },
    'server.cors': { de: 'CORS erlauben', en: 'Allow CORS' },
    'server.corsHint': {
      de: 'Ein = jede Webseite darf zugreifen (Standard). Origins unten eintragen, um das zu begrenzen.',
      en: 'On = any website may access (default). List origins below to restrict that.',
    },
    'server.corsOrigins': { de: 'Erlaubte Origins', en: 'Allowed origins' },
    'server.corsOriginsHint': {
      de: 'Kommagetrennt; leer = alle Origins. Nur nötig, wenn Browser-Anwendungen zugreifen sollen.',
      en: 'Comma separated; empty = all origins. Only needed for browser-based clients.',
    },
    'server.corsOriginsPlaceholder': { de: 'https://app.example, http://192.0.2.50:3000', en: 'https://app.example, http://192.0.2.50:3000' },
    'server.revealKey': { de: 'Key anzeigen', en: 'Show key' },
    'server.hideKey': { de: 'Key verbergen', en: 'Hide key' },
    'server.restartRequired': {
      de: 'Gespeicherte Einstellungen sind noch nicht aktiv — der Server läuft weiter mit der alten Konfiguration.',
      en: 'Saved settings are not active yet — the server keeps running with the old configuration.',
    },
    'server.restartNow': { de: 'Jetzt neu starten', en: 'Restart now' },
    'server.restartedToast': {
      de: 'Server mit der neuen Konfiguration neu gestartet',
      en: 'Server restarted with the new configuration',
    },
    'server.parallel': { de: 'Parallele Anfragen', en: 'Parallel requests' },
    'server.parallelHint': { de: 'Gleichzeitige Slots für mehrere Agenten — das Kontextfenster wird auf die Slots aufgeteilt', en: 'Concurrent slots for several agents — the context window is split across slots' },
    'server.applyHint': {
      de: 'Port, LAN, Key, CORS und Slots wirken beim nächsten Start des Servers.',
      en: 'Port, LAN, key, CORS and slots take effect on the next server start.',
    },
    'server.agents': { de: 'Für Agenten', en: 'For agents' },
    'server.agentsHint': {
      de: 'Base-URL, Modellname und Key in deinen Agenten eintragen — die API ist OpenAI-kompatibel.',
      en: 'Put base URL, model name and key into your agent — the API is OpenAI compatible.',
    },
    'server.baseUrl': { de: 'Base-URL (lokal)', en: 'Base URL (local)' },
    'server.baseUrlLan': { de: 'Base-URL (LAN)', en: 'Base URL (LAN)' },
    'server.modelName': { de: 'Modellname', en: 'Model name' },
    'server.modelNameHint': { de: 'Bleibt gleich, auch wenn du das Modell wechselst', en: 'Stays the same when you switch models' },
    'server.endpoints': { de: 'Endpunkte', en: 'Endpoints' },
    'server.exampleCurl': { de: 'Beispiel: curl', en: 'Example: curl' },
    'server.examplePython': { de: 'Beispiel: Python (OpenAI-SDK)', en: 'Example: Python (OpenAI SDK)' },
    'server.exampleJson': { de: 'Agenten-Konfiguration (JSON)', en: 'Agent configuration (JSON)' },
    'server.copy': { de: 'Kopieren', en: 'Copy' },
    'server.copied': { de: 'Kopiert', en: 'Copied' },
    'server.logs': { de: 'Server-Log', en: 'Server log' },
    'server.logsEmpty': { de: 'Noch keine Ausgaben', en: 'No output yet' },
    'server.notRunningHint': {
      de: 'Server ist gestoppt — die Adressen gelten erst nach dem Start.',
      en: 'Server is stopped — the addresses apply once it is started.',
    },
    'server.started': { de: 'Server läuft auf Port {port}', en: 'Server running on port {port}' },
    'server.stoppedToast': { de: 'Server gestoppt', en: 'Server stopped' },
    'server.configSaved': {
      de: 'Server-Konfiguration gespeichert — wirkt beim nächsten Start',
      en: 'Server configuration saved — applies on the next start',
    },
    'server.keyGenerated': { de: 'Neuer API-Key erzeugt', en: 'New API key generated' },
    'server.selectModelFirst': { de: 'Bitte zuerst ein Modell wählen', en: 'Please choose a model first' },
    'server.chatUsesSame': {
      de: 'Chat und Agenten teilen sich diesen Server — ein Modell, eine Adresse.',
      en: 'Chat and agents share this server — one model, one address.',
    },
    'models.folder': { de: 'Ordner', en: 'Folder' },
    'models.localEmpty': {
      de: 'Noch keine Modelle heruntergeladen.<br>Stöbere im Katalog oder auf HuggingFace.',
      en: 'No models downloaded yet.<br>Browse the catalog or search HuggingFace.',
    },
    'models.localError': { de: 'Lokale Modelle konnten nicht gelesen werden: {message}', en: 'Could not read local models: {message}' },
    'models.deleteTitle': { de: 'Modell wirklich löschen?', en: 'Really delete this model?' },

    /* ----------------------------- Setup ----------------------------- */
    'setup.title': { de: 'Einrichtung', en: 'Setup' },
    'setup.subtitle': { de: 'Hardware prüfen, Backend wählen, Speicher festlegen', en: 'Check hardware, pick a backend, set memory' },
    'setup.checkUpdates': { de: 'Nach Updates suchen', en: 'Check for updates' },
    'setup.rescan': { de: 'Neu erkennen', en: 'Detect again' },
    'setup.welcomeTitle': { de: 'Willkommen bei ModelHarbor', en: 'Welcome to ModelHarbor' },
    'setup.welcomeText': {
      de: 'Wähle zuerst die Sprache der Oberfläche. Du kannst sie später jederzeit in den Einstellungen ändern.',
      en: 'First pick the interface language. You can change it later at any time in the settings.',
    },
    'setup.welcomeContinue': { de: 'Weiter', en: 'Continue' },
    'setup.yourSystem': { de: 'Dein System', en: 'Your system' },
    'setup.system': { de: 'System', en: 'System' },
    'setup.threads': { de: '{count} Threads', en: '{count} threads' },
    'setup.cpu': { de: 'Prozessor', en: 'Processor' },
    'setup.cores': { de: '{count} Kerne', en: '{count} cores' },
    'setup.memory': { de: 'Arbeitsspeicher', en: 'Memory' },
    'setup.freeMem': { de: '{size} GB frei', en: '{size} GB free' },
    'setup.graphics': { de: 'Grafik', en: 'Graphics' },
    'setup.vram': { de: '{label} VRAM', en: '{label} VRAM' },
    'setup.estimated': { de: '(geschätzt)', en: '(estimated)' },
    'setup.driver': { de: 'Treiber {version}', en: 'driver {version}' },
    'setup.noGpu': { de: 'Keine GPU erkannt', en: 'No GPU detected' },
    'setup.noGpuHint': { de: 'Modelle laufen im Arbeitsspeicher (langsamer).', en: 'Models run in system memory (slower).' },
    'setup.npuFound': { de: 'NPU gefunden:', en: 'NPU found:' },
    'setup.npuOpenvino': {
      de: 'Ein OpenVINO-Backend kann sie für kleine Modelle nutzen — als experimentelle Option unten verfügbar.',
      en: 'An OpenVINO backend can use it for small models — available as an experimental option below.',
    },
    'setup.npuUnusable': {
      de: 'Für llama.cpp ist sie nicht nutzbar; Chats laufen über GPU/CPU.',
      en: 'It cannot be used by llama.cpp; chats run on GPU/CPU.',
    },
    'setup.npuRyzenai': {
      de: 'AMD-NPUs laufen nicht über ROCm/llama.cpp, sondern über die Ryzen-AI-Software (ONNX-Runtime). Hierfür gibt es bei llama.cpp keine Modelle — Chats laufen über GPU/CPU.',
      en: 'AMD NPUs do not run via ROCm/llama.cpp but via Ryzen AI software (ONNX Runtime). No llama.cpp models for it — chats run on GPU/CPU.',
    },
    'setup.backendSection': { de: 'Backend (llama.cpp)', en: 'Backend (llama.cpp)' },
    'setup.recommendedBadge': { de: 'Empfohlen', en: 'Recommended' },
    'setup.experimentalBadge': { de: 'experimentell', en: 'experimental' },
    'setup.installedBadge': { de: 'installiert', en: 'installed' },
    'setup.install': { de: 'Installieren', en: 'Install' },
    'setup.remove': { de: 'Entfernen', en: 'Remove' },
    'setup.recommendation': { de: 'Empfehlung für deine Hardware: {name}', en: 'Recommended for your hardware: {name}' },
    'setup.recommendationMeta': { de: '{reason} · {size} Download', en: '{reason} · {size} download' },
    'setup.releaseInfo': { de: 'llama.cpp {tag} · {count} installiert', en: 'llama.cpp {tag} · {count} installed' },
    'setup.backendListLoading': { de: 'Backend-Liste wird geladen …', en: 'Loading backend list …' },
    'setup.backendListError': { de: 'Backend-Liste nicht verfügbar: {message}', en: 'Backend list unavailable: {message}' },
    'setup.removeBackendTitle': { de: 'Backend entfernen?', en: 'Remove backend?' },
    'setup.removeBackendMessage': { de: 'Backend {id} wirklich entfernen?', en: 'Really remove backend {id}?' },
    'setup.settings': { de: 'Einstellungen', en: 'Settings' },
    'setup.language': { de: 'Sprache / Language', en: 'Sprache / Language' },
    'setup.languageHint': { de: 'Sprache der Oberfläche — wirkt sofort', en: 'Interface language — applies immediately' },
    'setup.modelsDir': { de: 'Modellordner', en: 'Model folder' },
    'setup.modelsDirHint': { de: 'Hierhin werden GGUF-Dateien geladen', en: 'GGUF files are downloaded here' },
    'setup.extraDirs': { de: 'Weitere Modellordner', en: 'Additional model folders' },
    'setup.extraDirsHint': {
      de: 'Modelle aus anderen Ordnern laden (z. B. LM Studio, zweite Platte). Sie werden angezeigt und nutzbar, aber nicht gelöscht.',
      en: 'Load models from other folders (e.g. LM Studio, second drive). They are listed and usable, but never deleted.',
    },
    'setup.addSource': { de: 'Ordner hinzufügen', en: 'Add folder' },
    'setup.removeSource': { de: 'Entfernen', en: 'Remove' },
    'setup.noSources': { de: 'Keine weiteren Ordner eingetragen', en: 'No additional folders yet' },
    'setup.sourceMissing': { de: 'nicht gefunden', en: 'not found' },
    'setup.sourceModels': { de: '{count} Modelle', en: '{count} models' },
    'setup.change': { de: 'Ändern', en: 'Change' },
    'setup.open': { de: 'Öffnen', en: 'Open' },
    'setup.ctxLabel': { de: 'Kontextgröße', en: 'Context size' },
    'setup.ctxHint': {
      de: 'Tokens, die das Modell gleichzeitig „sieht“ — höher = mehr VRAM',
      en: 'Tokens the model “sees” at once — higher = more VRAM',
    },
    'setup.gpuLayersLabel': { de: 'GPU-Layers', en: 'GPU layers' },
    'setup.gpuLayersHint': {
      de: '999 = alles auf die GPU. Bei Speicherproblemen reduzieren.',
      en: '999 = everything to the GPU. Reduce if memory is tight.',
    },
    'setup.debugLogLabel': { de: 'Erweitertes Log (Debug)', en: 'Extended log (debug)' },
    'setup.debugLogHint': {
      de: 'Erweiterte Debug-Meldungen (Hardware, Server, Downloads) nach <userData>/logs/modelharbor-debug.log.',
      en: 'Extended debug messages (hardware, server, downloads) to <userData>/logs/modelharbor-debug.log.',
    },

    /* ----------------------------- Dialoge / Update ----------------------------- */
    'dialog.confirmTitle': { de: 'Sicher?', en: 'Are you sure?' },
    'update.available': { de: 'Update verfügbar', en: 'Update available' },
    'update.subtitle': { de: 'Version {version} ist verfügbar — du hast {current}.', en: 'Version {version} is available — you have {current}.' },
    'update.thisVersion': { de: 'diese Version', en: 'this version' },
    'update.noNotes': { de: 'Release-Notes findest du auf der Releases-Seite.', en: 'Release notes are available on the releases page.' },
    'update.downloading': { de: 'Wird heruntergeladen …', en: 'Downloading …' },
    'update.loading': { de: 'Lädt …', en: 'Loading …' },
    'update.done': { de: 'Fertig: {name}', en: 'Done: {name}' },
    'update.later': { de: 'Später', en: 'Later' },
    'update.releasesPage': { de: 'Zur Releases-Seite', en: 'Go to releases page' },
    'update.openFile': { de: 'Datei öffnen', en: 'Open file' },
    'update.updateNow': { de: 'Jetzt aktualisieren', en: 'Update now' },
    'update.retry': { de: 'Erneut versuchen', en: 'Try again' },
    'update.downloadFailed': { de: 'Download fehlgeschlagen: {message}', en: 'Download failed: {message}' },
    'update.progressOf': { de: '{done} von {total}', en: '{done} of {total}' },

    /* ----------------------------- Toasts ----------------------------- */
    'toast.copied': { de: 'In die Zwischenablage kopiert', en: 'Copied to clipboard' },
    'toast.copyFailed': { de: 'Kopieren fehlgeschlagen', en: 'Copy failed' },
    'toast.noModelPath': { de: 'Modellpfad fehlt', en: 'Model path is missing' },
    'toast.loading': { de: 'Lade {file} …', en: 'Loading {file} …' },
    'toast.ready': { de: 'Bereit: {file}', en: 'Ready: {file}' },
    'toast.loadFailed': { de: 'Modell konnte nicht geladen werden', en: 'Could not load the model' },
    'toast.unloading': { de: 'Modell wird entladen …', en: 'Unloading model …' },
    'toast.unloaded': { de: 'Modell entladen — bereit zum Neuladen', en: 'Model unloaded — ready to reload' },
    'toast.unloadFailed': { de: 'Entladen fehlgeschlagen: {message}', en: 'Unload failed: {message}' },
    'toast.upToDate': { de: 'Du bist aktuell (v{version}).', en: 'You are up to date (v{version}).' },
    'toast.updateCheckFailed': { de: 'Update-Check fehlgeschlagen: {message}', en: 'Update check failed: {message}' },
    'toast.rescanning': { de: 'Erkenne Hardware neu …', en: 'Detecting hardware again …' },
    'toast.preset': { de: 'Preset: {name}', en: 'Preset: {name}' },
    'toast.modelMissing': { de: 'Modell ist lokal nicht gefunden — bitte neu herunterladen.', en: 'Model not found locally — please download it again.' },
    'toast.modelDeleted': { de: 'Modell gelöscht', en: 'Model deleted' },
    'toast.backendInstalled': { de: 'Backend installiert: {id}', en: 'Backend installed: {id}' },
    'toast.modelsDirChanged': { de: 'Modellordner geändert', en: 'Model folder changed' },
    'toast.sourceAdded': {
      de: 'Modellordner hinzugefügt — {count} Modelle gefunden',
      en: 'Model folder added — {count} models found',
    },
    'toast.sourceRemoved': {
      de: 'Ordner aus der Liste entfernt (Dateien bleiben erhalten)',
      en: 'Folder removed from the list (files are kept)',
    },
    'toast.ctx': { de: 'Kontext: {value} Tokens', en: 'Context: {value} tokens' },
    'toast.gpuLayers': { de: 'GPU-Layers: {value}', en: 'GPU layers: {value}' },
    'toast.debugLog': { de: 'Erweitertes Log: {value}', en: 'Extended log: {value}' },
    'toast.downloadDone': { de: 'Download abgeschlossen', en: 'Download complete' },
    'toast.downloadFailed': { de: 'Download fehlgeschlagen', en: 'Download failed' },
    'toast.downloadFinished': { de: 'Fertig: {file} ({size})', en: 'Done: {file} ({size})' },
    'toast.onnxDownloadFinished': { de: 'ONNX-Modell bereit: {file} ({size}, {files} Dateien)', en: 'ONNX model ready: {file} ({size}, {files} files)' },
    'toast.modelUnavailable': { de: 'Modell nicht gefunden: {repo}', en: 'Model not found: {repo}' },
    'toast.fileUnavailable': { de: '{repo}: keine herunterladbare Datei verfügbar (Verbindung oder Verfügbarkeit prüfen)', en: '{repo}: no downloadable file available (check connection or availability)' },
    'toast.welcome': { de: 'Willkommen! Richte zuerst ein Backend für deine Hardware ein.', en: 'Welcome! First set up a backend for your hardware.' },
    'toast.startError': { de: 'Startfehler: {message}', en: 'Startup error: {message}' },
    'toast.languageChanged': { de: 'Sprache: {language}', en: 'Language: {language}' },

    /* ----------------------------- Presets ----------------------------- */
    'preset.balanced.name': { de: 'Balanced', en: 'Balanced' },
    'preset.balanced.desc': {
      de: 'Standard für Alltag, Fragen und Erklärungen. Guter Mix aus Fakten und Formulierung.',
      en: 'Everyday default for questions and explanations. A good mix of facts and phrasing.',
    },
    'preset.creative.name': { de: 'Kreativ', en: 'Creative' },
    'preset.creative.desc': {
      de: 'Mehr Vielfalt und überraschende Formulierungen — für Geschichten, Ideen, Brainstorming.',
      en: 'More variety and surprising phrasing — for stories, ideas and brainstorming.',
    },
    'preset.deterministic.name': { de: 'Deterministisch', en: 'Deterministic' },
    'preset.deterministic.desc': {
      de: 'Greedy-Decoding: gleiche Frage → gleiche Antwort. Für Fakten, Extraktion, Tests.',
      en: 'Greedy decoding: same question → same answer. For facts, extraction and tests.',
    },
    'preset.code.name': { de: 'Code / Reasoning', en: 'Code / Reasoning' },
    'preset.code.desc': {
      de: 'Kühles Sampling mit Wiederholungsbremse — für Programmierung, Mathe und Logik.',
      en: 'Cool sampling with a repetition brake — for programming, math and logic.',
    },

    /* ----------------------------- Fit-Badges ----------------------------- */
    'fit.gpu.label': { de: 'Passt in den VRAM', en: 'Fits in VRAM' },
    'fit.gpu.detail': {
      de: '~{need} GB von {vram} GB VRAM — läuft komplett auf der GPU ({gpu}).',
      en: '~{need} GB of {vram} GB VRAM — runs entirely on the GPU ({gpu}).',
    },
    'fit.hybrid.label': { de: 'Teilweise auf GPU', en: 'Partly on GPU' },
    'fit.hybrid.detail': {
      de: '~{need} GB — zu groß für die {vram} GB VRAM, aber mit Offload auf den Arbeitsspeicher nutzbar (langsamer).',
      en: '~{need} GB — too large for {vram} GB VRAM, but usable with offload to system memory (slower).',
    },
    'fit.ram.label': { de: 'Läuft im Arbeitsspeicher', en: 'Runs in system memory' },
    'fit.ram.detail': {
      de: '~{need} GB — ohne GPU-Beschleunigung, spürbar langsamer.',
      en: '~{need} GB — without GPU acceleration, noticeably slower.',
    },
    'fit.tooBig.label': { de: 'Zu groß', en: 'Too large' },
    'fit.tooBig.detail': {
      de: '~{need} GB benötigt, aber nur {available} GB verfügbar. Nimm einen kleineren Quant oder ein kleineres Modell.',
      en: '~{need} GB needed, but only {available} GB available. Pick a smaller quant or a smaller model.',
    },

    /* ----------------------------- Fehler (Main-Prozess) ----------------------------- */
    'error.downloadRunning': {
      de: 'Es läuft bereits ein Download. Bitte warten, bis er fertig ist.',
      en: 'A download is already running. Please wait until it has finished.',
    },
    'error.noBackend': {
      de: 'Kein Backend installiert. Bitte zuerst im Setup ein Backend einrichten.',
      en: 'No backend installed. Please set up a backend in the setup first.',
    },
    'error.updateRunning': { de: 'Ein Update-Download läuft bereits.', en: 'An update download is already running.' },
    'error.downloadIncomplete': {
      de: 'Download unvollständig: {got} GB von {expected} GB — bitte erneut starten (wird fortgesetzt).',
      en: 'Download incomplete: {got} GB of {expected} GB — please start again (it will resume).',
    },
    'error.noFreePort': { de: 'Kein freier Port gefunden', en: 'No free port available' },
    'error.portInUse': {
      de: 'Port {port} ist bereits belegt. Bitte im Server-Tab einen anderen Port wählen.',
      en: 'Port {port} is already in use. Please pick another port in the Server tab.',
    },
    'error.onnxBackendMissing': { de: 'ONNX-Backend (Python-Venv) ist nicht installiert. Installiere es in der Einrichtung.', en: 'ONNX backend (Python venv) is not installed. Install it in Setup.' },
    'error.onnxPythonMissing': { de: 'ONNX-Backend braucht Python 3.11–3.12 — konnte auch Python 3.12 (uv) nicht installieren.', en: 'ONNX backend requires Python 3.11–3.12 — installing Python 3.12 (uv) failed too.' },
    'error.onnxIntelMacUnsupported': { de: 'Das ONNX-Backend braucht einen Apple-Silicon-Mac. Für Intel-Macs veröffentlicht onnxruntime-genai keine Pakete mehr — nutze dort das llama.cpp-Backend.', en: 'The ONNX backend requires an Apple Silicon Mac. onnxruntime-genai no longer publishes packages for Intel Macs — use the llama.cpp backend there.' },
    'error.onnxSubMissing': { de: '{repo}: kein ONNX-Unterordner (onnxSub) angegeben.', en: '{repo}: no ONNX subfolder (onnxSub) given.' },
    'error.onnxFilesMissing': { de: '{repo}: im Ordner {sub} wurden keine ONNX-Modelldateien gefunden.', en: '{repo}: no ONNX model files found in folder {sub}.' },
    'error.onnxDownloadIncomplete': {
      de: '{file}: Download unvollständig ({got} MB von {expected} MB) — bitte erneut starten (wird fortgesetzt).',
      en: '{file}: download incomplete ({got} MB of {expected} MB) — please start again (it will resume).',
    },
    'error.uvAssetMissing': { de: 'uv-Release enthält kein Asset {asset}.', en: 'uv release has no asset {asset}.' },
    'error.uvBinaryMissing': { de: 'uv-Binary wurde im entpackten Archiv nicht gefunden.', en: 'uv binary was not found in the extracted archive.' },
    'error.serverExited': { de: 'Serverprozess ist beendet', en: 'Server process has exited' },
    'error.modelLoadFailed': {
      de: 'Modell konnte nicht geladen werden (letzter Status: {status}).\n{tail}',
      en: 'Could not load the model (last status: {status}).\n{tail}',
    },
    'error.modelAlreadyRunning': {
      de: 'Es läuft bereits ein Modell. Bitte zuerst stoppen.',
      en: 'A model is already running. Please stop it first.',
    },
    'error.backendMissing': { de: 'Backend fehlt: {path}', en: 'Backend missing: {path}' },
    'error.modelFileMissing': { de: 'Modelldatei fehlt: {path}', en: 'Model file missing: {path}' },
    'error.hfRestricted': {
      de: 'Dieses Modell ist bei HuggingFace eingeschränkt (Login/AGB nötig). Bitte ein anderes Modell wählen.',
      en: 'This model is restricted on HuggingFace (login/terms required). Please choose another model.',
    },
    'error.hfInvalidResponse': { de: 'Ungültige Antwort von HuggingFace', en: 'Invalid response from HuggingFace' },
    'error.hfTimeout': { de: 'Zeitüberschreitung bei HuggingFace', en: 'Timeout while contacting HuggingFace' },
    'error.downloadRefused': {
      de: 'Download verweigert — dieses Repo ist bei HuggingFace eingeschränkt.',
      en: 'Download refused — this repo is restricted on HuggingFace.',
    },
    'error.downloadFailedHttp': { de: 'Download fehlgeschlagen: HTTP {status}', en: 'Download failed: HTTP {status}' },
    'error.downloadTimeout': { de: 'Zeitüberschreitung beim Download', en: 'Timeout during download' },
    'error.fileNotInRepo': { de: 'Datei {file} wurde im Repo nicht gefunden', en: 'File {file} was not found in the repo' },
    'error.invalidPath': { de: 'Ungültiger Pfad', en: 'Invalid path' },
    'error.digestMissing': {
      de: 'Keine Prüfsumme für {file} verfügbar — Download abgelehnt (wird nicht entpackt oder gestartet).',
      en: 'No checksum available for {file} — download rejected (not extracted or started).',
    },
    'error.digestMismatch': {
      de: 'Prüfsumme von {file} stimmt nicht — Datei verworfen. Bitte erneut herunterladen.',
      en: 'Checksum mismatch for {file} — file discarded. Please download again.',
    },
    'error.archiveTooLarge': {
      de: 'Archiv überschreitet das Limit von {limit} entpackter Daten — Entpacken abgebrochen.',
      en: 'Archive exceeds the {limit} unpacked-size limit — extraction aborted.',
    },
    'error.archiveTooManyEntries': {
      de: 'Archiv enthält mehr als {max} Einträge — Entpacken abgebrochen.',
      en: 'Archive contains more than {max} entries — extraction aborted.',
    },
    'error.archiveUnsupportedMethod': {
      de: 'Nicht unterstützte ZIP-Kompressionsmethode ({method}) — Archiv abgelehnt.',
      en: 'Unsupported ZIP compression method ({method}) — archive rejected.',
    },
    'error.serverKeyRequired': {
      de: 'Server startet nicht ohne API-Key — es wurde keiner erzeugt. Bitte die Einrichtung erneut öffnen.',
      en: 'The server will not start without an API key — none was generated. Please reopen setup.',
    },
    'error.untrustedSender': {
      de: 'IPC-Aufruf aus einer nicht vertrauenswürdigen Quelle abgelehnt.',
      en: 'IPC call from an untrusted source rejected.',
    },
    'error.externalModelDelete': {
      de: 'Modelle aus zusätzlichen Ordnern werden hier nicht gelöscht — bitte im ursprünglichen Ordner entfernen.',
      en: 'Models from additional folders are not deleted here — remove them in their original folder.',
    },
    'error.modelPathOutside': {
      de: 'Modellpfad liegt außerhalb der eingerichteten Modellordner.',
      en: 'Model path is outside the configured model folders.',
    },
    'error.sourceInvalid': {
      de: 'Ordner existiert nicht oder ist kein Verzeichnis.',
      en: 'Folder does not exist or is not a directory.',
    },
    'error.sourceDuplicate': { de: 'Dieser Ordner ist bereits eingetragen.', en: 'This folder is already listed.' },
    'error.sourceIsModelsDir': {
      de: 'Das ist bereits der Haupt-Modellordner.',
      en: 'This is already the main model folder.',
    },
    'error.githubInvalidJson': { de: 'Ungültige JSON-Antwort von GitHub', en: 'Invalid JSON response from GitHub' },
    'error.githubTimeout': { de: 'Zeitüberschreitung bei GitHub', en: 'Timeout while contacting GitHub' },
    'error.noReleaseList': { de: 'GitHub-API lieferte keine Release-Liste', en: 'GitHub API returned no release list' },
    'error.noLlamaBuild': {
      de: 'Kein llama.cpp-Build mit Binärdateien gefunden',
      en: 'No llama.cpp build with binaries found',
    },
    // PrismML Fehler (ggml-org/llama.cpp Fork mit Bonsai)
    'error.noPrismReleaseList': {
      de: 'GitHub-API lieferte keine PrismML-Release-Liste',
      en: 'GitHub API returned no PrismML release list',
    },
    'error.noPrismReleaseBuild': {
      de: 'Kein PrismML-Build mit Binärdateien gefunden (ggml-org/llama.cpp Fork)',
      en: 'No PrismML build with binaries found (ggml-org/llama.cpp fork)',
    },
    'error.assetMissing': {
      de: 'Asset für {label} fehlt im Release {tag} ({match})',
      en: 'Asset for {label} is missing in release {tag} ({match})',
    },
    'error.backendUnknown': { de: 'Unbekanntes Backend: {id}', en: 'Unknown backend: {id}' },
    'error.platformMismatch': {
      de: '{label} passt nicht zu dieser Plattform ({platform}/{arch})',
      en: '{label} does not match this platform ({platform}/{arch})',
    },
    'error.serverNotFound': {
      de: 'llama-server wurde im entpackten Paket nicht gefunden',
      en: 'llama-server was not found in the extracted package',
    },
    'error.invalidDownloadUrl': { de: 'Ungültige Download-URL', en: 'Invalid download URL' },
    'error.updateDownloadFailed': { de: 'Download fehlgeschlagen (HTTP {status})', en: 'Download failed (HTTP {status})' },

    /* ----------------------------- Hardware-Notizen ----------------------------- */
    'hw.note.virtualGpu': {
      de: 'Virtuelle Grafikkarte erkannt ({name}) — keine GPU-Beschleunigung verfügbar.',
      en: 'Virtual graphics card detected ({name}) — no GPU acceleration available.',
    },
    'hw.note.accelDevice': {
      de: 'NPU-Beschleuniger im System: /dev/accel/{list}',
      en: 'NPU accelerator present: /dev/accel/{list}',
    },
    'hw.note.appleNeuralEngine': {
      de: 'Apple Neural Engine ist vorhanden, wird von llama.cpp aber nicht unterstützt (Metal/GPU ist der richtige Weg).',
      en: 'An Apple Neural Engine is present, but llama.cpp does not support it (Metal/GPU is the right path).',
    },

    /* ----------------------------- Hardware-Empfehlungen ----------------------------- */
    'reason.darwin.apple': {
      de: 'Apple Silicon mit Metal — schnellster Weg auf dem Mac',
      en: 'Apple Silicon with Metal — the fastest route on a Mac',
    },
    'reason.darwin.intel': {
      de: 'Intel-Mac: CPU-Backend (Metal nur eingeschränkt)',
      en: 'Intel Mac: CPU backend (Metal only partially supported)',
    },
    'reason.win.nvidiaCuda': {
      de: 'NVIDIA-GPU erkannt — CUDA ist deutlich schneller als Vulkan',
      en: 'NVIDIA GPU detected — CUDA is clearly faster than Vulkan',
    },
    'reason.win.vulkanNvidia': {
      de: 'Vulkan: nur ~36 MB Download, funktioniert auf NVIDIA/AMD/Intel',
      en: 'Vulkan: only ~36 MB download, works on NVIDIA/AMD/Intel',
    },
    'reason.win.amdVulkan': {
      de: 'AMD-GPU auf Windows: Vulkan ist der stabile Weg',
      en: 'AMD GPU on Windows: Vulkan is the stable route',
    },
    'reason.win.amdRocm': {
      de: 'ROCm/HIP-Build für AMD unter Windows — experimentell, Treiber müssen passen',
      en: 'ROCm/HIP build for AMD on Windows — experimental, drivers must match',
    },
    'reason.win.intelVulkan': {
      de: 'Intel-GPU/Arc: Vulkan ist der stabile Weg',
      en: 'Intel GPU/Arc: Vulkan is the stable route',
    },
    'reason.win.intelNpu': {
      de: 'Intel-NPU erkannt: OpenVINO kann die NPU nutzen — nur kleine Modelle, experimentell',
      en: 'Intel NPU detected: OpenVINO can use the NPU — small models only, experimental',
    },
    'reason.win.noGpu': { de: 'Keine nutzbare GPU erkannt — CPU-Backend', en: 'No usable GPU detected — CPU backend' },
    'reason.win.armCpu': { de: 'Windows on ARM: CPU-Backend für ARM64', en: 'Windows on ARM: CPU backend for ARM64' },
    'reason.win.armVulkan': {
      de: 'Windows on ARM mit Adreno/Qualcomm-GPU',
      en: 'Windows on ARM with Adreno/Qualcomm GPU',
    },
    'reason.win.cudaOption': {
      de: 'CUDA-Build als Option, falls später eine NVIDIA-Karte dazukommt',
      en: 'CUDA build as an option in case an NVIDIA card is added later',
    },
    'reason.win.cpuFallback': {
      de: 'CPU-Fallback (langsam, aber funktioniert immer)',
      en: 'CPU fallback (slow, but always works)',
    },
    'reason.linux.nvidiaCuda': {
      de: 'NVIDIA-GPU erkannt — CUDA ist deutlich schneller als Vulkan',
      en: 'NVIDIA GPU detected — CUDA is clearly faster than Vulkan',
    },
    'reason.linux.vulkanNvidia': {
      de: 'Vulkan: nur ~35 MB, treiberunabhängig',
      en: 'Vulkan: only ~35 MB, driver independent',
    },
    'reason.linux.amdRocm': {
      de: 'AMD-GPU + ROCm-Runtime erkannt — schnellster Weg',
      en: 'AMD GPU + ROCm runtime detected — fastest route',
    },
    'reason.linux.amdVulkan': {
      de: 'AMD-GPU: Vulkan ist ohne ROCm-Installation der einfachste Weg',
      en: 'AMD GPU: Vulkan is the simplest route without installing ROCm',
    },
    'reason.linux.intelVulkan': { de: 'Intel-GPU: Vulkan', en: 'Intel GPU: Vulkan' },
    'reason.linux.intelSycl': {
      de: 'Intel oneAPI/SYCL (Arc-GPUs) — experimentell',
      en: 'Intel oneAPI/SYCL (Arc GPUs) — experimental',
    },
    'reason.linux.intelNpu': {
      de: 'Intel-NPU erkannt: OpenVINO kann die NPU nutzen — nur kleine Modelle, experimentell',
      en: 'Intel NPU detected: OpenVINO can use the NPU — small models only, experimental',
    },
    'reason.linux.noGpu': { de: 'Keine nutzbare GPU erkannt — CPU-Backend', en: 'No usable GPU detected — CPU backend' },
    'reason.linux.cpuFallback': { de: 'CPU-Fallback', en: 'CPU fallback' },
    'reason.linux.armCpu': { de: 'Linux on ARM64: CPU-Backend', en: 'Linux on ARM64: CPU backend' },
    'reason.linux.armVulkan': {
      de: 'Linux on ARM64 mit Vulkan-GPU',
      en: 'Linux on ARM64 with a Vulkan GPU',
    },
    'reason.fallback': { de: 'Standard-Fallback', en: 'Default fallback' },

    /* ----------------------------- Inhalte aus dem Main-Prozess (nur Englisch) ----------------------------- */
    'modelBlurb.ggml-org/gemma-3-1b-it-GGUF': { en: "Runs on practically any hardware. Ideal for trying things out." },
    'modelBlurb.Qwen/Qwen2.5-0.5B-Instruct-GGUF': { en: "Very small and fast — good for weak devices and tests." },
    'modelBlurb.Qwen/Qwen3-1.7B-GGUF': { en: "Compact with a thinking mode. Solid for 4–8 GB VRAM." },
    'modelBlurb.Qwen/Qwen3-4B-GGUF': { en: "Best trade-off between quality and size for 8 GB graphics cards." },
    'modelBlurb.Qwen/Qwen3-8B-GGUF': { en: "The standard for 12 GB cards. Strong German, good reasoning." },
    'modelBlurb.Qwen/Qwen3-14B-GGUF': { en: "Clearly stronger — needs 12–16 GB VRAM or plenty of RAM." },
    'modelBlurb.Qwen/Qwen3-30B-A3B-GGUF': { en: "Great quality, but only 3B parameters active per token — fast when it fits in memory." },
    'modelBlurb.unsloth/Llama-3.2-3B-Instruct-GGUF': { en: "Meta Llama, compact and quick. A good alternative to Qwen 3 4B." },
    'modelBlurb.unsloth/Llama-3.1-8B-Instruct-GGUF': { en: "The classic among open 8B models." },
    'modelBlurb.google/gemma-3-4b-it-qat-q4_0-gguf': { en: "Quantized by Google (QAT) — good quality at only 2.9 GB." },
    'modelBlurb.google/gemma-3-12b-it-qat-q4_0-gguf': { en: "Google's 12B class, QAT-quantized down to 7.5 GB." },
    'modelBlurb.Qwen/Qwen2.5-Coder-7B-Instruct-GGUF': { en: "Specialized in programming — combine it with the “Code” preset." },
    'modelBlurb.bartowski/Mistral-7B-Instruct-v0.3-GGUF': { en: "Solid all-purpose model with good English." },
    'modelBlurb.bartowski/DeepSeek-R1-Distill-Qwen-7B-GGUF': { en: "Thinks in steps — strong at math and logic, slower in everyday use." },
    'modelBlurb.microsoft/Phi-3-mini-4k-instruct-onnx': { en: "Native OGA (GenAI). The starting point for ONNX/NPU." },
    'modelBlurb.microsoft/Phi-4-mini-instruct-onnx': { en: "Current Phi, OGA int4 for CPU/NPU." },
    'modelBlurb.onnx-community/Llama-3.2-1B-ONNX': { en: "Smallest OGA model — runs anywhere, including the NPU." },
    'modelBlurb.amd/Qwen3.5_9B_rai_1.9.0_npu': { en: "AMD Ryzen AI build (RAI 1.9.0) for NPU/iGPU — genai_config.json in the repo root, ~15 GB folder download." },
    'modelBlurb.amd/Qwen3-8B-awq-quant-onnx-hybrid': { en: "AMD ONNX build for Ryzen AI (hybrid of NPU and iGPU/CPU), ~8.8 GB folder download." },
    'modelBlurb.amd/Phi-4-mini-instruct-onnx-ryzenai-hybrid': { en: "Compact Ryzen AI hybrid build of Phi-4 Mini — the smallest entry into NPU acceleration." },
    'backendNote.win-cuda-12.4': { en: "Fastest route for NVIDIA on Windows. Requires a current NVIDIA driver." },
    'backendNote.win-cuda-13.5': { en: "Newest CUDA version — only makes sense with a very recent driver." },
    'backendNote.win-vulkan': { en: "Works on all GPUs, small download. A little slower than CUDA/ROCm." },
    'backendNote.win-rocm': { en: "AMD acceleration on Windows. Driver compatibility is delicate — Vulkan is the safe route." },
    'backendNote.win-sycl': { en: "For Intel Arc / integrated Intel GPUs. Requires the Intel driver." },
    'backendNote.win-openvino': { en: "Can use the Intel NPU (Core Ultra). Small models only, experimental." },
    'backendNote.win-cpu-x64': { en: "Always works, even without a GPU. Slow but reliable." },
    'backendNote.win-cpu-arm64': { en: "For Windows on ARM." },
    'backendNote.win-vulkan-arm64': { en: "For Windows-on-ARM devices with an Adreno/Qualcomm GPU." },
    'backendNote.win-cuda-13.5-arm64': { en: "NVIDIA on Windows ARM64." },
    'backendNote.linux-cuda-12.8': { en: "Fastest route for NVIDIA on Linux." },
    'backendNote.linux-vulkan': { en: "Universal, small download, driver independent." },
    'backendNote.linux-rocm': { en: "AMD acceleration on Linux. Requires the ROCm runtime/driver." },
    'backendNote.linux-sycl-fp16': { en: "For Intel Arc on Linux. Requires the oneAPI runtime." },
    'backendNote.linux-openvino': { en: "Can use the Intel NPU. Small models only, experimental." },
    'backendNote.linux-cpu': { en: "Always works, even without a GPU." },
    'backendNote.linux-cpu-arm64': { en: "For ARM64 Linux (Raspberry Pi, Jetson, servers)." },
    'backendNote.linux-vulkan-arm64': { en: "Vulkan on ARM64." },
    'backendNote.macos-arm64': { en: "Metal backend for M1/M2/M3/M4 — GPU and unified memory are used." },
    // PrismML llama.cpp Fork (Bonsai/Q2_0/PTQ1_0) — eigene Backend-IDs
    'backendNote.linux-prism-cuda-12.4': { en: "PrismML CUDA 12.4 for Bonsai models. Fastest NVIDIA route on Linux." },
    'backendNote.linux-prism-cuda-12.8': { en: "PrismML CUDA 12.8 for Bonsai models." },
    'backendNote.linux-prism-cuda-13.3': { en: "PrismML CUDA 13.3 for Bonsai models (newest CUDA)." },
    'backendNote.linux-prism-vulkan': { en: "PrismML Vulkan — universal, driver independent." },
    'backendNote.linux-prism-cpu': { en: "PrismML CPU — always works." },
    'backendNote.win-prism-vulkan': { en: "PrismML Vulkan for Windows — universal GPU support." },
    'backendNote.win-prism-cpu': { en: "PrismML CPU for Windows." },
    'backendNote.macos-prism-arm64': { en: "PrismML Metal for M1/M2/M3/M4." },
    'backendNote.macos-x64': { en: "For Intel Macs. Metal support is limited there." },
  };

  function modelBlurb(repo, fallback) {
    return t(`modelBlurb.${repo}`, null, fallback);
  }

  function backendNote(id, fallback) {
    return t(`backendNote.${id}`, null, fallback);
  }

  /** Empfehlungsbegründungen kommen bereits übersetzt aus dem Main-Prozess. */
  function reasonText(reason, fallback) {
    return reason || fallback || '';
  }

  let lang = DEFAULT_LANG;

  function normalizeLang(value) {
    return LANGS.some((l) => l.id === value) ? value : DEFAULT_LANG;
  }

  function setLang(next) {
    lang = normalizeLang(next);
    return lang;
  }

  function getLang() { return lang; }

  /** BCP-47-Locale für Datums-/Zahlenformatierung. */
  function locale() { return lang === 'en' ? 'en-US' : 'de-DE'; }

  /** Zahl in der aktiven Sprache formatieren. */
  function num(value) { return Number(value).toLocaleString(locale()); }

  function interpolate(text, vars) {
    if (!vars) return text;
    return String(text).replace(/\{(\w+)\}/g, (m, name) => (vars[name] != null ? String(vars[name]) : m));
  }

  /**
   * Übersetzt einen Schlüssel. Fällt auf Deutsch und danach auf `fallback` zurück.
   * @param {string} key
   * @param {object} [vars]
   * @param {string} [fallback]
   */
  function t(key, vars, fallback) {
    const entry = MESSAGES[key];
    let text = entry ? (entry[lang] != null ? entry[lang] : entry[DEFAULT_LANG]) : null;
    if (text == null) text = fallback != null ? fallback : key;
    return interpolate(text, vars);
  }

  const I18N = {
    DEFAULT_LANG,
    LANGS,
    MESSAGES,
    normalizeLang,
    setLang,
    getLang,
    locale,
    num,
    t,
    modelBlurb,
    backendNote,
    reasonText,
  };

  root.I18N = I18N;
  if (typeof module !== 'undefined' && module.exports) module.exports = I18N;
})(typeof globalThis !== 'undefined' ? globalThis : this);
