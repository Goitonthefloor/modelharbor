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
    'nav.images': { de: 'Bilder', en: 'Images' },
    'nav.server': { de: 'Server', en: 'Server' },
    'nav.bench': { de: 'Benchmark', en: 'Benchmark' },
    'nav.setup': { de: 'Einrichtung', en: 'Setup' },
    'nav.agent': { de: 'Agent', en: 'Agent' },

    /* ----------------------------- Bilder ----------------------------- */
    'img.title': { de: 'Bildgenerierung', en: 'Image generation' },
    'img.subtitle': {
      de: 'Lokale Bildmodelle, Workflows und Engines — passend zu deiner Hardware.',
      en: 'Local image models, workflows and engines — matched to your hardware.',
    },
    'img.refresh': { de: 'Aktualisieren', en: 'Refresh' },
    'img.hwHint': {
      de: 'Empfohlen für {gpu} mit {vram} GB VRAM.',
      en: 'Recommended for {gpu} with {vram} GB VRAM.',
    },
    'img.hwCpu': { de: 'Keine diskrete GPU erkannt — CPU-Betrieb.', en: 'No discrete GPU detected — CPU mode.' },

    /* ----------------------------- Modus / Tela ----------------------------- */
    'img.mode.aria': { de: 'Art der Generierung wählen', en: 'Choose generation type' },
    'img.mode.images': { de: 'Bilder', en: 'Images' },
    'img.mode.imagesSub': { de: 'SD · ComfyUI · MiniMax H3', en: 'SD · ComfyUI · MiniMax H3' },
    'img.mode.tela': { de: 'Tela Video', en: 'Tela Video' },
    'img.mode.telaSub': { de: 'MiniMax H3 · Video + Audio', en: 'MiniMax H3 · Video + Audio' },
    'img.mode.imagesNote': {
      de: 'Bilder über die gewählte Engine — SD, ComfyUI oder MiniMax H3. Für Video schalten Sie auf „Tela Video“.',
      en: 'Images with the selected engine — SD, ComfyUI or MiniMax H3. Switch to “Tela Video” for video.',
    },
    'img.mode.telaNote': {
      de: 'Video über den tela-Client und das MiniMax-H3-Fl2VA-Modell: H.264-MP4 direkt in der App, Audio wird mit erzeugt.',
      en: 'Video via the tela client and the MiniMax-H3 FL2VA model: H.264 MP4 right in the app, audio generated alongside.',
    },
    'img.tela.title': { de: 'Tela-Video', en: 'Tela Video' },
    'img.tela.hint': {
      de: 'Engine und Modell laden, dann im Prompt-Panel rendern. Nichts wird ohne Klick heruntergeladen.',
      en: 'Load engine and model, then render in the prompt panel. Nothing downloads without a click.',
    },
    'img.tela.engine': { de: 'Engine', en: 'Engine' },
    'img.tela.engineReady': { de: 'Tela-Client installiert', en: 'tela client installed' },
    'img.tela.engineMissing': { de: 'Tela-Client nicht installiert', en: 'tela client not installed' },
    'img.tela.modelReady': { de: 'Modell auf der Platte', en: 'Model on disk' },
    'img.tela.modelMissing': { de: 'Modell noch nicht heruntergeladen', en: 'Model not downloaded yet' },
    'img.tela.loaded': { de: 'geladen', en: 'loaded' },
    'img.tela.hardware': {
      de: 'Diese Rechner reicht nicht für Tela. Benötigt werden eine NVIDIA-GPU mit mindestens 12 GB VRAM und mindestens 32 GB RAM.',
      en: 'This machine is not enough for Tela. It needs an NVIDIA GPU with at least 12 GB VRAM and at least 32 GB RAM.',
    },
    'img.models.telaTitle': { de: 'Tela-Modelle', en: 'Tela models' },
    'img.models.telaHint': {
      de: 'Video-Modelle für die tela-Engine. Laden und direkt rendern.',
      en: 'Video models for the tela engine. Load one and render directly.',
    },
    'img.prompt.telaModeHint': {
      de: 'Im Tela-Modus wird ein Tela-Video-Modell benötigt. Wähle es unten im Modell-Panel und lade es.',
      en: 'Tela mode needs a Tela video model. Choose one below in the model panel and load it.',
    },

    'img.engine.title': { de: 'Engines', en: 'Engines' },
    'img.engine.hint': {
      de: 'Eine Engine wird nur auf Klick heruntergeladen. Modelle kommen erst danach dazu — nichts davon passiert beim Setup oder App-Start.',
      en: 'An engine is downloaded only on click. Models are added afterwards — nothing happens during setup or app start.',
    },
    'img.engine.install': { de: 'Herunterladen', en: 'Download' },
    'img.engine.remove': { de: 'Entfernen', en: 'Remove' },
    'img.engine.installed': { de: 'Installiert', en: 'Installed' },
    'img.engine.notInstalled': { de: 'Nicht installiert', en: 'Not installed' },
    'img.engine.installing': { de: 'Wird geladen …', en: 'Downloading...' },
    'img.engine.extracting': { de: 'Wird entpackt …', en: 'Extracting...' },
    'img.engine.recommended': { de: 'Empfohlen', en: 'Recommended' },
    'img.engine.unavailable': { de: 'Für diese Plattform nicht verfügbar', en: 'Not available on this platform' },
    'img.engine.size': { de: 'ca. {mb} MB', en: 'about {mb} MB' },
    'img.engine.noDownload': { de: 'ComfyUI wird nicht heruntergeladen.', en: 'ComfyUI is not downloaded.' },
    'img.engine.cancel': { de: 'Download abbrechen', en: 'Cancel download' },
    'img.engine.sdCpp.desc': {
      de: 'C++-Vulkan-Server ohne Python. Z-Image, Qwen-Image, FLUX, SDXL und SD 1.5 laufen direkt auf der GPU.',
      en: 'C++ Vulkan server without Python. Z-Image, Qwen-Image, FLUX, SDXL and SD 1.5 run directly on the GPU.',
    },
    'img.engine.sdCpp.use': {
      de: 'Beste Wahl für schnelle, aktuelle Bilder auf normalen Gaming-GPUs ab etwa 6 GB VRAM.',
      en: 'Best choice for fast, current images on normal gaming GPUs from about 6 GB VRAM.',
    },
    'img.engine.sdCpp.note': {
      de: 'Läuft nur auf 127.0.0.1; der Server wird mit dem Modell gestartet und beim Entladen beendet.',
      en: 'Runs on 127.0.0.1 only; the server starts with the model and stops on unload.',
    },
    'img.engine.ncnn.name': { de: 'MiniMax H3 (ncnn/Vulkan)', en: 'MiniMax H3 (ncnn/Vulkan)' },
    'img.engine.ncnn.desc': {
      de: 'MiniMax H3 Image als schlanke Vulkan-CLI. 6-Schritt-Modus, läuft auch mit 2 GB VRAM — dafür ein sehr großer Download.',
      en: 'MiniMax H3 Image as a lean Vulkan CLI. 6-step mode, runs with 2 GB VRAM — at the cost of a very large download.',
    },
    'img.engine.ncnn.use': {
      de: 'Für kleine GPUs oder wenn H3 gewünscht ist. Experimentell: CLI ohne Server, Fortschritt nur pro Bild.',
      en: 'For small GPUs or when H3 is wanted. Experimental: CLI without a server, progress only per image.',
    },
    'img.engine.ncnn.note': {
      de: 'Der Download umfasst das Modell (ca. 93 GB). Ohne die optionalen fixed-build-Dateien.',
      en: 'The download includes the model (about 93 GB). Without the optional fixed-build files.',
    },
    'img.engine.tela.desc': {
      de: 'MiniMax-H3-Video mit dem offenen CLI-Client tela. T2V über das FL2VA-Basismodell, Audio wird direkt mit erzeugt.',
      en: 'MiniMax-H3 video via the open tela CLI client. T2V with the FL2VA base model, audio generated alongside.',
    },
    'img.engine.tela.use': {
      de: 'Für höhere Videoauflösung und echten 16:9-Kurzfilm (ca. 10,9 GB Diffusion + 25 GB Textcoder).',
      en: 'For higher video resolution and real 16:9 short clips (about 10.9 GB diffusion plus 25 GB text encoder).',
    },
    'img.engine.tela.note': {
      de: 'Vom Release-Paket geliefertes Binärprogramm (Linux x64 tar.gz / Windows x64 zip), ca. 620 MB.',
      en: 'Binary shipped by the release package (Linux x64 tar.gz / Windows x64 zip), about 620 MB.',
    },
    'img.why.tela': {
      de: 'Weiches und variabel skalierbares Videomodell mit eigener VAE- und Textencoder-Pipeline; funktioniert ohne ComfyUI.',
      en: 'Flexible, scalable video model with its own VAE and text encoder pipeline; no ComfyUI required.',
    },
    'img.model.telaFl2va': {
      de: 'MiniMax H3 FL2VA (INT4) als T2V-Video; 1280×704, bis 30 Schritte, inklusive Audio.',
      en: 'MiniMax H3 FL2VA (INT4) as T2V video; 1280×704, up to 30 steps, audio included.',
    },
    'img.badge.video': { de: 'Video', en: 'Video' },
    'img.prompt.frames': { de: 'Frames (Video)', en: 'Frames (video)' },
    'img.prompt.audio': { de: 'Audio', en: 'Audio' },
    'img.prompt.audioHint': { de: 'Audio erzeugen oder deaktivieren; ohne Referenzdatei.', en: 'Generate or disable audio; no reference file.' },
    'img.prompt.audioGenerate': { de: 'Automatisch erzeugen', en: 'Generate automatically' },
    'img.prompt.audioNone': { de: 'Deaktivieren', en: 'Disable' },
    'img.prompt.videoHint': { de: 'Video läuft direkt im selben Fenster; Ladezeiten deutlich länger als bei Bildern.', en: 'Video renders in the same window; load times are much longer than for images.' },
    'img.gallery.video': { de: 'Video', en: 'Video' },
    'img.gallery.videoMeta': {
      de: 'Video · {width}×{height} · {frames} Frames · {seed}',
      en: 'Video · {width}×{height} · {frames} frames · seed {seed}',
    },
    'img.engine.comfy.name': { de: 'ComfyUI', en: 'ComfyUI' },
    'img.engine.comfy.desc': {
      de: 'Anbindung an eine vorhandene ComfyUI-Installation. Kein Download in ModelHarbor, keine externe Oberfläche.',
      en: 'Connects to an existing ComfyUI installation. No download in ModelHarbor, no external UI.',
    },
    'img.engine.comfy.use': {
      de: 'Für Nutzer, die ComfyUI bereits laufen haben — lokal oder auf einem anderen Rechner im LAN.',
      en: 'For users who already run ComfyUI — locally or on another machine in the LAN.',
    },
    'img.engine.comfy.note': {
      de: 'Nur die API wird genutzt; Prompts, Optionen und Galerie bleiben in ModelHarbor.',
      en: 'Only the API is used; prompts, options and gallery stay in ModelHarbor.',
    },
    'img.engine.comfy.url': { de: 'Server-URL', en: 'Server URL' },
    'img.engine.comfy.connect': { de: 'Verbinden', en: 'Connect' },
    'img.engine.comfy.connecting': { de: 'Verbinde …', en: 'Connecting...' },
    'img.engine.comfy.online': { de: 'Online', en: 'Online' },
    'img.engine.comfy.offline': { de: 'Nicht erreichbar', en: 'Unreachable' },
    'img.engine.comfy.dir': { de: 'Lokaler ComfyUI-Ordner', en: 'Local ComfyUI folder' },
    'img.engine.comfy.start': { de: 'Lokal starten', en: 'Start locally' },
    'img.engine.comfy.starting': { de: 'Starte ComfyUI …', en: 'Starting ComfyUI...' },
    'img.engine.comfy.ckpt': { de: 'Checkpoint', en: 'Checkpoint' },
    'img.engine.comfy.noCkpt': { de: 'Keine Checkpoints gefunden.', en: 'No checkpoints found.' },
    'img.engine.comfy.connectFirst': {
      de: 'Zuerst ComfyUI verbinden, dann Checkpoint wählen.',
      en: 'Connect ComfyUI first, then choose a checkpoint.',
    },

    'img.models.title': { de: 'Modelle für deine Hardware', en: 'Models for your hardware' },
    'img.models.hint': {
      de: 'Fit, Downloadgröße und empfohlene Schritte beziehen sich auf {gpu} mit {vram} GB VRAM.',
      en: 'Fit, download size and recommended steps refer to {gpu} with {vram} GB VRAM.',
    },
    'img.models.count': { de: '{count} Modelle', en: '{count} models' },
    'img.filter.content': { de: 'Inhalt', en: 'Content' },
    'img.filter.engine': { de: 'Engine', en: 'Engine' },
    'img.filter.all': { de: 'Alle', en: 'All' },
    'img.filter.standard': { de: 'Normal', en: 'Standard' },
    'img.filter.uncensored': { de: 'Uncensored', en: 'Uncensored' },
    'img.filter.allEngines': { de: 'Alle Engines', en: 'All engines' },
    'img.filter.search': { de: 'Suchen', en: 'Search' },
    'img.filter.searchPlaceholder': { de: 'Modellname oder Familie', en: 'Model name or family' },
    'img.filter.none': { de: 'Kein Modell passt zum Filter.', en: 'No model matches the filter.' },

    'img.adult.badge': { de: '18+', en: '18+' },
    'img.adult.gate': {
      de: 'Ich bin 18+ und möchte unzensierte Modelle sehen',
      en: 'I am 18+ and want to see uncensored models',
    },
    'img.adult.hint': {
      de: 'Unzensierte Modelle sind ausgeblendet, bis du bestätigst, dass du 18+ bist.',
      en: 'Uncensored models stay hidden until you confirm that you are 18+.',
    },
    'img.adult.hintOn': {
      de: 'Unzensierte Modelle sind sichtbar. Du kannst die Bestätigung jederzeit zurücknehmen.',
      en: 'Uncensored models are visible. You can revoke this confirmation at any time.',
    },
    'img.adult.required': { de: 'Bitte zuerst bestätigen, dass du 18+ bist.', en: 'Please confirm that you are 18+ first.' },

    'img.runtime.vulkan': { de: 'Vulkan', en: 'Vulkan' },
    'img.runtime.ncnn': { de: 'ncnn', en: 'ncnn' },
    'img.runtime.comfy': { de: 'ComfyUI', en: 'ComfyUI' },
    'img.runtime.tela': { de: 'tela', en: 'tela' },
    'img.why.sdCppVulkan': {
      de: 'Deine GPU hat genug VRAM — die eingebaute Vulkan-Engine rendert lokal, ohne Zusatzsoftware.',
      en: 'Your GPU has enough VRAM — the built-in Vulkan engine renders locally, no extra software.',
    },
    'img.why.ncnnLowVram': {
      de: 'Wenig VRAM erkannt — die sparsame ncnn-Engine passt am besten.',
      en: 'Little VRAM detected — the frugal ncnn engine fits best.',
    },
    'img.why.comfyRemote': {
      de: 'ComfyUI ist erreichbar — vorhandene Checkpoints lassen sich direkt nutzen.',
      en: 'ComfyUI is reachable — existing checkpoints can be used directly.',
    },
    'img.badge.current': { de: 'Aktuell', en: 'Current' },
    'img.badge.fast': { de: 'Schnell', en: 'Fast' },
    'img.badge.smallest': { de: 'Kleinstes', en: 'Smallest' },
    'img.badge.textStrong': { de: 'Starke Text-Treue', en: 'Strong text fidelity' },
    'img.badge.lowVram': { de: '2 GB VRAM', en: '2 GB VRAM' },
    'img.badge.adult': { de: '18+', en: '18+' },
    'img.badge.experimental': { de: 'Experimentell', en: 'Experimental' },
    'img.badge.recommended': { de: 'Empfohlen', en: 'Recommended' },
    'img.meta.size': { de: 'Download', en: 'Download' },
    'img.meta.vram': { de: 'VRAM', en: 'VRAM' },
    'img.meta.ram': { de: 'RAM', en: 'RAM' },
    'img.meta.quality': { de: 'Qualität', en: 'Quality' },
    'img.meta.speed': { de: 'Tempo', en: 'Speed' },

    'img.fit.gpu': { de: 'Passt vollständig in die GPU', en: 'Fits fully in GPU' },
    'img.fit.hybrid': { de: 'Teilweise GPU, Rest RAM', en: 'Partial GPU, rest RAM' },
    'img.fit.ram': { de: 'Nur RAM/CPU', en: 'RAM/CPU only' },
    'img.fit.tooBig': { de: 'Zu groß für diesen Rechner', en: 'Too big for this machine' },
    'img.fit.too-big': { de: 'Zu groß für diesen Rechner', en: 'Too big for this machine' },
    'img.fit.too-bigDetail': {
      de: 'Braucht ca. {needVram} GB VRAM oder {needRam} GB RAM; hier nicht sinnvoll.',
      en: 'Needs about {needVram} GB VRAM or {needRam} GB RAM; not sensible here.',
    },
    'img.fit.unknown': { de: 'Unbekannt', en: 'Unknown' },
    'img.fit.gpuDetail': {
      de: '{needVram} GB VRAM empfohlen, {vram} GB vorhanden.',
      en: '{needVram} GB VRAM recommended, {vram} GB available.',
    },
    'img.fit.hybridDetail': {
      de: '{needVram} GB VRAM empfohlen, {vram} GB vorhanden. Der Rest läuft über RAM ({ram} GB) — deutlich langsamer.',
      en: '{needVram} GB VRAM recommended, {vram} GB available. The rest runs from RAM ({ram} GB) — much slower.',
    },
    'img.fit.ramDetail': {
      de: 'Zu wenig VRAM. Auch mit {ram} GB RAM nur CPU-Betrieb — sehr langsam.',
      en: 'Not enough VRAM. Even with {ram} GB RAM this runs on CPU only — very slow.',
    },
    'img.fit.tooBigDetail': {
      de: 'Braucht ca. {needVram} GB VRAM oder {needRam} GB RAM; hier nicht sinnvoll.',
      en: 'Needs about {needVram} GB VRAM or {needRam} GB RAM; not sensible here.',
    },
    'img.fit.unknownDetail': { de: 'Keine Fit-Daten vorhanden.', en: 'No fit data available.' },
    'img.fit.disk': { de: 'Zusätzlich {needDisk} GB Platte frei nötig.', en: 'Additionally {needDisk} GB free disk required.' },

    'img.model.zImageTurbo': {
      de: 'Aktuelles Turbo-Modell: starke Qualität, wenige Schritte, gute Hardware-Auslastung. Standard für die meisten Gaming-PCs.',
      en: 'Current turbo model: strong quality, few steps, good hardware use. The default for most gaming PCs.',
    },
    'img.model.qwenImage': {
      de: 'Qwen-Image 2.1 Turbo: sehr gute Bildqualität und Textverständnis, braucht mehr VRAM.',
      en: 'Qwen-Image 2.1 Turbo: very good image quality and text understanding, needs more VRAM.',
    },
    'img.model.fluxSchnell': {
      de: 'FLUX.1 schnell: starke Prompt-Treue, 4 Schritte — aber groß und VRAM-hungrig.',
      en: 'FLUX.1 schnell: strong prompt fidelity, 4 steps — but large and VRAM-hungry.',
    },
    'img.model.sdxlTurbo': {
      de: 'SDXL Turbo: bewährt, schnell, wenige Schritte, viele Checkpoints und LoRAs.',
      en: 'SDXL Turbo: proven, fast, few steps, many checkpoints and LoRAs.',
    },
    'img.model.sd15': {
      de: 'SD 1.5: kompakt, läuft fast überall — ältere Ästhetik.',
      en: 'SD 1.5: compact, runs almost anywhere — older look.',
    },
    'img.model.minimaxH3': {
      de: 'MiniMax H3 Image: 6-Schritt-Modell mit sehr niedrigem VRAM-Bedarf, experimentelle ncnn-CLI, großer Download.',
      en: 'MiniMax H3 Image: 6-step model with very low VRAM use, experimental ncnn CLI, large download.',
    },
    'img.model.pony': {
      de: 'Pony V6 XL (uncensored): Anime/Illustration, explizite Inhalte möglich, 18+.',
      en: 'Pony V6 XL (uncensored): anime/illustration, explicit content possible, 18+.',
    },
    'img.model.zImageNsfw': {
      de: 'Z-Image NSFW v2 (uncensored): fotorealistisch, explizite Inhalte, 18+.',
      en: 'Z-Image NSFW v2 (uncensored): photorealistic, explicit content, 18+.',
    },
    'img.model.qwenUncensored': {
      de: 'Qwen-Image 2.1 Uncensored (uncensored): textstark, explizite Inhalte, 18+.',
      en: 'Qwen-Image 2.1 Uncensored (uncensored): strong text, explicit content, 18+.',
    },

    'img.wf.label.fast': { de: 'Schnell', en: 'Fast' },
    'img.wf.label.balanced': { de: 'Ausgewogen', en: 'Balanced' },
    'img.wf.label.quality': { de: 'Qualität', en: 'Quality' },
    'img.wf.zImage.fast': { de: '6 Schritte, 768 px, schnellster Durchlauf.', en: '6 steps, 768 px, fastest run.' },
    'img.wf.zImage.balanced': { de: '9 Schritte, 1024 px, guter Kompromiss.', en: '9 steps, 1024 px, good compromise.' },
    'img.wf.zImage.quality': { de: '12 Schritte, 1280 px, feinste Details.', en: '12 steps, 1280 px, finest detail.' },
    'img.wf.qwen.fast': { de: '8 Schritte, 768 px.', en: '8 steps, 768 px.' },
    'img.wf.qwen.balanced': { de: '8 Schritte, 1024 px.', en: '8 steps, 1024 px.' },
    'img.wf.qwen.quality': { de: '8 Schritte, 1280 px.', en: '8 steps, 1280 px.' },
    'img.wf.flux.fast': { de: '4 Schritte, 768 px.', en: '4 steps, 768 px.' },
    'img.wf.flux.balanced': { de: '4 Schritte, 1024 px.', en: '4 steps, 1024 px.' },
    'img.wf.flux.quality': { de: '4 Schritte, 1280 px.', en: '4 steps, 1280 px.' },
    'img.wf.tela.fast': { de: '20 Schritte, 1280×704, Video.', en: '20 steps, 1280×704, video.' },
    'img.wf.tela.balanced': { de: '25 Schritte, 1280×704, Video.', en: '25 steps, 1280×704, video.' },
    'img.wf.tela.quality': { de: '30 Schritte, 1280×704, Video.', en: '30 steps, 1280×704, video.' },
    'img.wf.sdxlTurbo.fast': { de: '1 Schritt, 768 px.', en: '1 step, 768 px.' },
    'img.wf.sdxlTurbo.balanced': { de: '2 Schritte, 1024 px.', en: '2 steps, 1024 px.' },
    'img.wf.sdxlTurbo.quality': { de: '4 Schritte, 1024 px.', en: '4 steps, 1024 px.' },
    'img.wf.sd15.fast': { de: '15 Schritte, 512 px.', en: '15 steps, 512 px.' },
    'img.wf.sd15.balanced': { de: '24 Schritte, 512 px.', en: '24 steps, 512 px.' },
    'img.wf.sd15.quality': { de: '32 Schritte, 640 px.', en: '32 steps, 640 px.' },
    'img.wf.h3.fast': { de: '6 Schritte, 768 px.', en: '6 steps, 768 px.' },
    'img.wf.h3.balanced': { de: '6 Schritte, 1024 px.', en: '6 steps, 1024 px.' },
    'img.wf.h3.quality': { de: '6 Schritte, 1280 px.', en: '6 steps, 1280 px.' },
    'img.wf.pony.fast': { de: '20 Schritte, 768 px.', en: '20 steps, 768 px.' },
    'img.wf.pony.balanced': { de: '28 Schritte, 1024 px.', en: '28 steps, 1024 px.' },
    'img.wf.pony.quality': { de: '36 Schritte, 1024 px.', en: '36 steps, 1024 px.' },

    'img.prompt.title': { de: 'Prompt', en: 'Prompt' },
    'img.prompt.hint': {
      de: 'Wird aktiv, sobald ein Modell geladen ist. Formuliere, was du sehen willst — je konkreter, desto besser.',
      en: 'Becomes active once a model is loaded. Describe what you want to see — the more specific, the better.',
    },
    'img.prompt.placeholder': {
      de: 'Zum Beispiel: eine junge Frau im Sommerkleid auf einer Wiese, goldenes Abendlicht, detailliertes Foto',
      en: 'For example: a young woman in a summer dress in a meadow, golden evening light, detailed photo',
    },
    'img.prompt.negative': { de: 'Negativ-Prompt', en: 'Negative prompt' },
    'img.prompt.negativePlaceholder': {
      de: 'Was nicht vorkommen soll, etwa: unscharf, verzerrte Anatomie, Wasserzeichen',
      en: 'What should not appear, e.g. blurry, distorted anatomy, watermark',
    },
    'img.prompt.workflow': { de: 'Workflow', en: 'Workflow' },
    'img.prompt.options': { de: 'Optionen', en: 'Options' },
    'img.prompt.advanced': { de: 'Erweitert', en: 'Advanced' },
    'img.prompt.steps': { de: 'Schritte', en: 'Steps' },
    'img.prompt.cfg': { de: 'CFG', en: 'CFG' },
    'img.prompt.sampler': { de: 'Sampler', en: 'Sampler' },
    'img.prompt.scheduler': { de: 'Scheduler', en: 'Scheduler' },
    'img.prompt.width': { de: 'Breite', en: 'Width' },
    'img.prompt.height': { de: 'Höhe', en: 'Height' },
    'img.prompt.seed': { de: 'Seed', en: 'Seed' },
    'img.prompt.random': { de: 'Zufall', en: 'Random' },
    'img.prompt.batch': { de: 'Anzahl', en: 'Batch' },
    'img.prompt.ramBudget': { de: 'RAM-Budget (MB)', en: 'RAM budget (MB)' },
    'img.prompt.vramBudget': { de: 'VRAM-Budget (MB)', en: 'VRAM budget (MB)' },
    'img.prompt.gpuId': { de: 'GPU', en: 'GPU' },
    'img.prompt.rough': { de: 'Schneller Entwurfsmodus', en: 'Fast draft mode' },
    'img.prompt.generate': { de: 'Bild erzeugen', en: 'Generate image' },
    'img.prompt.cancel': { de: 'Abbrechen', en: 'Cancel' },
    'img.prompt.load': { de: 'Modell laden', en: 'Load model' },
    'img.prompt.loading': { de: 'Modell wird geladen …', en: 'Loading model...' },
    'img.prompt.unload': { de: 'Entladen', en: 'Unload' },
    'img.prompt.loaded': { de: 'Geladen', en: 'Loaded' },
    'img.prompt.lastUsed': { de: 'Zuletzt verwendet', en: 'Last used' },
    'img.job.speed': { de: '{n} Schritte/s', en: '{n} it/s' },
    'img.prompt.noModel': { de: 'Noch kein Modell geladen.', en: 'No model loaded yet.' },
    'img.prompt.readyHint': {
      de: 'Modell bereit. Prompt und Optionen stehen zur Verfügung.',
      en: 'Model ready. Prompt and options are available.',
    },
    'img.prompt.needModelHint': {
      de: 'Lade zuerst ein installiertes Modell über „Modell laden“ — erst dann erscheint der Prompt-Bereich.',
      en: 'Load an installed model with "Load model" first — the prompt area appears only after that.',
    },
    'img.prompt.fixedSteps': { de: 'Dieses Modell nutzt feste {steps} Schritte.', en: 'This model uses fixed {steps} steps.' },
    'img.prompt.seedHint': { de: 'Leer oder -1 für zufälligen Seed.', en: 'Empty or -1 for a random seed.' },
    'img.prompt.negativeHint': {
      de: 'Nur nötig, wenn das Modell Negativ-Prompts unterstützt.',
      en: 'Only needed if the model supports negative prompts.',
    },
    'img.prompt.cta': { de: 'Prompt-Bereich freischalten', en: 'Unlock prompt area' },

    'img.gallery.title': { de: 'Galerie', en: 'Gallery' },
    'img.gallery.empty': {
      de: 'Noch keine Bilder. Erzeugte Bilder landen automatisch hier.',
      en: 'No images yet. Generated images are stored here automatically.',
    },
    'img.gallery.loading': { de: 'Galerie wird geladen …', en: 'Loading gallery...' },
    'img.gallery.reveal': { de: 'Im Ordner zeigen', en: 'Show in folder' },
    'img.gallery.delete': { de: 'Löschen', en: 'Delete' },
    'img.gallery.reuse': { de: 'Prompt übernehmen', en: 'Reuse prompt' },
    'img.gallery.meta': { de: 'Seed {seed} · {width}×{height}', en: 'Seed {seed} · {width}×{height}' },

    'img.paths.title': { de: 'Ordner', en: 'Folders' },
    'img.paths.models': { de: 'Modelle', en: 'Models' },
    'img.paths.backends': { de: 'Engines', en: 'Engines' },
    'img.paths.images': { de: 'Bilder', en: 'Images' },
    'img.paths.change': { de: 'Ändern', en: 'Change' },
    'img.paths.free': { de: '{gb} GB frei', en: '{gb} GB free' },
    'img.paths.hint': {
      de: 'Downloads landen in diesen Ordnern. Änderungen gelten für neue Downloads.',
      en: 'Downloads go into these folders. Changes apply to new downloads.',
    },

    'img.webOnly': { de: 'Bildgenerierung ist nur in der Desktop-App verfügbar.', en: 'Image generation is available in the desktop app only.' },
    'img.webOnlyHint': {
      de: 'Die Web-Oberfläche kann keine lokalen Engines starten. Öffne ModelHarbor als App.',
      en: 'The web interface cannot start local engines. Open ModelHarbor as a desktop app.',
    },
    'img.noEngine': { de: 'Keine Engine installiert.', en: 'No engine installed.' },
    'img.download.title': { de: 'Download', en: 'Download' },
    'img.download.engineHint': { de: 'Engine wird heruntergeladen und entpackt.', en: 'Engine is being downloaded and extracted.' },
    'img.download.files': { de: '{done} von {total} Dateien', en: '{done} of {total} files' },
    'img.download.cancel': { de: 'Abbrechen', en: 'Cancel' },
    'img.toast.downloadStarted': { de: 'Download gestartet.', en: 'Download started.' },
    'img.toast.engineInstalled': { de: 'Engine installiert.', en: 'Engine installed.' },
    'img.toast.engineRemoved': { de: 'Engine entfernt.', en: 'Engine removed.' },
    'img.toast.modelReady': { de: 'Modell heruntergeladen.', en: 'Model downloaded.' },
    'img.toast.modelDeleted': { de: 'Modelldateien gelöscht.', en: 'Model files deleted.' },
    'img.toast.loaded': { de: 'Modell geladen.', en: 'Model loaded.' },
    'img.toast.unloaded': { de: 'Modell entladen.', en: 'Model unloaded.' },
    'img.toast.deleted': { de: 'Bild gelöscht.', en: 'Image deleted.' },
    'img.toast.saved': { de: 'Gespeichert.', en: 'Saved.' },
    'img.confirm.engineRemove': {
      de: 'Engine „{name}“ wirklich entfernen? Die Dateien werden gelöscht, Modelle bleiben erhalten.',
      en: 'Remove engine "{name}"? Its files are deleted, models are kept.',
    },
    'img.confirm.modelDelete': {
      de: 'Modell „{name}“ wirklich löschen? Die heruntergeladenen Dateien werden entfernt.',
      en: 'Delete model "{name}"? The downloaded files are removed.',
    },
    'img.confirm.imageDelete': { de: 'Dieses Bild löschen?', en: 'Delete this image?' },

    'img.error.load': { de: 'Laden fehlgeschlagen: {message}', en: 'Loading failed: {message}' },
    'img.error.generate': { de: 'Erzeugen fehlgeschlagen: {message}', en: 'Generation failed: {message}' },
    'img.error.aborted': { de: 'Abgebrochen.', en: 'Cancelled.' },
    'img.error.timeout': { de: 'Zeitüberschreitung.', en: 'Timed out.' },
    'img.error.busy': { de: 'Es läuft bereits ein Auftrag.', en: 'A job is already running.' },
    'img.error.notReady': { de: 'Zuerst ein Modell laden.', en: 'Load a model first.' },
    'img.error.promptEmpty': { de: 'Bitte einen Prompt eingeben.', en: 'Please enter a prompt.' },
    'img.error.promptLong': { de: 'Der Prompt ist zu lang (max. {max} Zeichen).', en: 'The prompt is too long (max {max} characters).' },
    'img.error.adult': { de: 'Bitte zuerst bestätigen, dass du 18+ bist.', en: 'Please confirm that you are 18+ first.' },
    'img.error.modelUnknown': { de: 'Unbekanntes Modell: {id}', en: 'Unknown model: {id}' },
    'img.error.engineUnknown': { de: 'Unbekannte Engine: {id}', en: 'Unknown engine: {id}' },
    'img.error.modelMissing': {
      de: '„{name}“ ist noch nicht heruntergeladen.',
      en: '"{name}" is not downloaded yet.',
    },
    'img.error.fileMissing': { de: 'Datei fehlt: {file}', en: 'File missing: {file}' },
    'img.error.incomplete': { de: 'Download unvollständig.', en: 'Download incomplete.' },
    'img.error.modelTooBig': {
      de: 'Für dieses Modell fehlt Speicher: {detail}',
      en: 'Not enough memory for this model: {detail}',
    },
    'img.error.engineMissing': {
      de: 'Die Engine ist nicht installiert. Lade sie zuerst oben unter Engines.',
      en: 'The engine is not installed. Download it under Engines first.',
    },
    'img.error.engineAsset': {
      de: 'Kein passendes Engine-Paket für diese Plattform gefunden.',
      en: 'No suitable engine package found for this platform.',
    },
    'img.error.engineBinary': { de: 'Programm „{file}“ fehlt im Paket.', en: 'Program "{file}" is missing from the package.' },
    'img.error.engineExit': { de: 'Engine beendet (Code {code}): {detail}', en: 'Engine exited (code {code}): {detail}' },
    'img.error.engineBusy': { de: 'Die Engine führt gerade einen Auftrag aus.', en: 'The engine is busy with a job.' },
    'img.error.comfyUrl': { de: 'Ungültige ComfyUI-URL.', en: 'Invalid ComfyUI URL.' },
    'img.error.comfyDir': { de: 'Ungültiger ComfyUI-Ordner (main.py fehlt).', en: 'Invalid ComfyUI folder (main.py missing).' },
    'img.error.comfyPython': {
      de: 'Kein Python für den lokalen ComfyUI-Start gefunden. Bitte ComfyUI selbst starten und verbinden.',
      en: 'No Python found to start ComfyUI locally. Start ComfyUI yourself and connect.',
    },
    'img.error.comfyOffline': { de: 'ComfyUI ist nicht erreichbar.', en: 'ComfyUI is unreachable.' },
    'img.error.comfyCheckpoint': { de: 'Bitte einen Checkpoint wählen.', en: 'Please choose a checkpoint.' },
    'img.error.comfyNoDownload': { de: 'ComfyUI wird nicht über ModelHarbor heruntergeladen.', en: 'ComfyUI is not downloaded through ModelHarbor.' },
    'img.error.comfyNoPrompt': { de: 'ComfyUI meldet einen Prompt-Fehler: {detail}', en: 'ComfyUI reports a prompt error: {detail}' },
    'img.error.comfyNoImage': { de: 'ComfyUI lieferte kein Bild.', en: 'ComfyUI returned no image.' },
    'img.error.comfyNodes': { de: 'ComfyUI meldet fehlende Nodes: {detail}', en: 'ComfyUI reports missing nodes: {detail}' },
    'img.error.comfyLoad': { de: 'Checkpoint-Liste nicht lesbar: {detail}', en: 'Cannot read checkpoint list: {detail}' },
    'img.error.imageMissing': { de: 'Bild nicht gefunden.', en: 'Image not found.' },
    'img.error.imageTooBig': { de: 'Bild ist zu groß.', en: 'Image is too large.' },
    'img.error.jobGone': { de: 'Der Auftrag existiert nicht mehr.', en: 'The job no longer exists.' },
    'img.error.modelLoaded': { de: 'Modell ist geladen — bitte zuerst entladen.', en: 'Model is loaded — unload it first.' },
    'img.error.engineInUse': { de: 'Engine wird gerade verwendet.', en: 'Engine is in use.' },
    'img.error.downloadRunning': { de: 'Es läuft bereits ein Download.', en: 'A download is already running.' },
    'img.error.emptyResponse': { de: 'Leere Antwort von der Engine.', en: 'Empty response from the engine.' },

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
    'sidebar.theme': { de: 'Erscheinungsbild', en: 'Appearance' },
    'sidebar.themeLight': { de: 'Hell', en: 'Light' },
    'sidebar.themeDark': { de: 'Dunkel', en: 'Dark' },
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
    'ms.nCpuMoe': { de: 'MoE-Layer auf der CPU', en: 'MoE layers on the CPU' },
    'ms.nCpuMoeHint': {
      de: 'Erste N Experten-Layer im RAM statt im VRAM (0 = aus)',
      en: 'First N expert layers in RAM instead of VRAM (0 = off)',
    },
    'models.more': { de: 'Weitere Aktionen', en: 'More actions' },
    'ms.engineLabel': { de: 'Inferenz-Engine', en: 'Inference engine' },
    'ms.localEngine': { de: 'Nur lokal. Wähle eine vertrauenswürdige SlenderEngine-Installation mit .venv und Build. Der Ordner gilt sofort für alle Modelle.', en: 'Local only. Select a trusted SlenderEngine installation with .venv and build. This folder applies immediately to all models.' },
    'ms.noRoot': { de: 'Installation fehlt', en: 'Installation required' },
    'ms.pickRoot': { de: 'Ordner wählen', en: 'Choose folder' },
    'ms.loraSection': { de: 'LoRA-Adapter', en: 'LoRA adapters' },
    'ms.loraHint': {
      de: 'Nur GGUF-Adapter für genau dieses Basismodell verwenden. Bei Qwen müssen auch Version und Modellgröße stimmen.',
      en: 'Use GGUF adapters trained for this exact base model. For Qwen, match the version and model size too.',
    },
    'ms.loraEmpty': { de: 'Keine Adapter — das Modell läuft unverändert.', en: 'No adapters — the model runs unchanged.' },
    'ms.loraAdd': { de: 'Adapter hinzufügen', en: 'Add adapter' },
    'ms.loraScale': { de: 'Stärke', en: 'Strength' },
    'ms.loraScaleHint': {
      de: 'Wie stark der Adapter wirkt (1 = volle Wirkung, 0 = aus)',
      en: 'How strongly the adapter applies (1 = full effect, 0 = off)',
    },
    'ms.loraRemove': { de: 'Adapter entfernen', en: 'Remove adapter' },
    'ms.loraMax': { de: 'Mehr als {max} Adapter gehen nicht.', en: 'No more than {max} adapters.' },
    'ms.loraPickTitle': { de: 'LoRA-Adapter wählen', en: 'Choose a LoRA adapter' },
    'ms.loraScaleFailed': {
      de: 'Adapter sind geladen, aber die Stärke ließ sich nicht setzen — es gilt 1.0. Details im Server-Log.',
      en: 'Adapters are loaded, but the strength could not be set — 1.0 is used. See the server log.',
    },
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
    'server.tokenCounter': { de: 'Token-Durchsatz', en: 'Token Throughput' },
    'server.prefillTps': { de: 'Prefill', en: 'Prefill' },
    'server.decodeTps': { de: 'Decode', en: 'Decode' },
    'server.tokenStatsEmpty': { de: 'Noch keine Messung — starte eine Chat-Anfrage.', en: 'No measurement yet — send a chat request.' },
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
    'models.localFilter': { de: 'Installiert filtern …', en: 'Filter installed …' },
    'models.localNoResults': {
      de: 'Keine Treffer für „{q}“.',
      en: 'No matches for “{q}”.',
    },
    'models.catalogFilter': { de: 'Katalog filtern …', en: 'Filter catalog …' },
    'models.catalogNoResults': {
      de: 'Keine Treffer für „{q}“ im Katalog.',
      en: 'No matches for “{q}” in the catalog.',
    },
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
    'error.loraMissing': {
      de: 'LoRA-Adapter fehlt oder ist keine Datei: {path}',
      en: 'LoRA adapter is missing or not a file: {path}',
    },
    'error.loraScale': {
      de: 'LoRA-Skalierung nicht gesetzt (HTTP {status}). Der Server läuft mit Stärke 1.0 weiter.',
      en: 'LoRA scaling was not applied (HTTP {status}). The server keeps running with strength 1.0.',
    },
    'error.slenderRootMissing': {
      de: 'Kein SlenderEngine-Ordner gewählt. Bitte in den Einstellungen den SlenderEngine-Ordner auswählen.',
      en: 'No SlenderEngine folder selected. Choose the SlenderEngine directory in settings.',
    },
    'slender.dirTitle': {
      de: 'SlenderEngine-Ordner wählen (mit venv und gebauter Engine)',
      en: 'Select SlenderEngine folder (with venv and built engine)',
    },
    'slender.invalidRoot': {
      de: 'Kein gültiger SlenderEngine-Ordner: {path}. Fehlt: {missing}. Erwartet werden server/__main__.py, ein venv (.venv oder venv) und ein gebautes Binary unter build/<preset>/.',
      en: 'Not a valid SlenderEngine root: {path}. Missing: {missing}. Expected: server/__main__.py, a venv (.venv or venv), and a built binary under build/<preset>/.',
    },
    'slender.ggufOnly': {
      de: 'SlenderEngine läuft nur mit GGUF-Dateien. {path} ist keine .gguf-Datei.',
      en: 'SlenderEngine only runs GGUF model files. {path} is not a .gguf file.',
    },
    'slender.unsupported': {
      de: 'Diese Einstellungen gelten nur für llama.cpp und werden von SlenderEngine nicht unterstützt: {keys}. Bitte zurücksetzen oder die Engine auf llama stellen.',
      en: 'These settings only apply to llama.cpp and are not supported by SlenderEngine: {keys}. Reset them or switch the engine back to llama.',
    },
    'slender.localOnly': {
      de: 'SlenderEngine läuft nur lokal (127.0.0.1). Host {host} ist im Server-Profil nicht erlaubt.',
      en: 'SlenderEngine only runs locally (127.0.0.1). Host {host} is not allowed in the server settings.',
    },
    'slender.startFailed': {
      de: 'SlenderEngine meldet einen Fehler (Status {state}). {tail}',
      en: 'SlenderEngine reported an error (state {state}). {tail}',
    },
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
    'error.invalidEngine': {
      de: 'Unbekannte Engine „{engine}“. Erlaubt sind: llama, slender.',
      en: 'Unknown engine "{engine}". Allowed values: llama, slender.',
    },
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

    'download.hub.title': { de: 'Downloads', en: 'Downloads' },
    'download.hub.aria': { de: 'Downloads anzeigen', en: 'Show downloads' },
    'download.hub.count': { de: '{count} Downloads', en: '{count} downloads' },
    'download.hub.update': { de: 'App-Update', en: 'App update' },
    'download.hub.backend': { de: 'Backend', en: 'Backend' },
    'download.hub.engine': { de: 'Bild-Engine', en: 'Image engine' },
    'download.hub.imageModel': { de: 'Bildmodell', en: 'Image model' },
    'download.hub.dismiss': { de: 'Download schließen', en: 'Dismiss download' },
    'download.hub.close': { de: 'Schließen', en: 'Close' },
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
