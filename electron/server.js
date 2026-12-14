'use strict';
/**
 * server.js — verwaltet den llama-server-Prozess (Start, Health-Check, Stop, Logs).
 */
const { spawn } = require('child_process');
const net = require('net');
const path = require('path');
const i18n = require('../ui/i18n');
const fs = require('fs');
const http = require('http');
const { samplingArgs, getPreset } = require('./presets');
const scfg = require('./server-config');
const { findVisionProjector } = require('./models');
const slender = require('./slender-engine');

let proc = null;
// SlenderEngine läuft als Python-Prozess, der seinerseits das Engine-Binary
// startet. Nur diese Engine wird als Prozessgruppe gestartet, damit ein Stop
// auch das Kind (VRAM!) sicher mitnimmt.
let procGroup = false;
let state = {
  running: false,
  starting: false,
  pid: null,
  port: null,
  host: null,
  corsOrigins: '',
  parallel: null,
  apiKey: '',
  lan: false,
  model: null,
  preset: null,
  startedAt: null,
  // Gestartete Engine: 'llama' (llama.cpp/ONNX) oder 'slender'.
  engine: null,
  // Bilder (Vision) kann der Server nur anbieten, wenn neben dem Modell ein
  // mmproj-Projektor liegt — das UI sperrt den Bild-Anhang sonst.
  vision: false,
  error: null,
  // Grund, falls die LoRA-Skalierung nach dem Start nicht gesetzt werden konnte.
  loraWarning: null,
};
let logs = [];
const MAX_LOGS = 500;
let listeners = { log: [], state: [] };

function on(event, fn) { (listeners[event] || (listeners[event] = [])).push(fn); }
function emit(event, payload) { for (const fn of listeners[event] || []) { try { fn(payload); } catch { /* ignore */ } } }
function pushLog(line, stream = 'out') {
  const entry = { t: Date.now(), stream, line };
  logs.push(entry);
  if (logs.length > MAX_LOGS) logs = logs.slice(-MAX_LOGS);
  emit('log', entry);
}
function setState(patch) {
  state = { ...state, ...patch };
  emit('state', state);
}
function getState() { return { ...state, logs: logs.slice(-200) }; }

/**
 * Sucht einen freien Port. `host` muss die Adresse sein, an die der Server
 * später wirklich bindet: ein auf der LAN-IP belegter Port ist bei einer
 * Prüfung gegen 127.0.0.1 unsichtbar.
 */
function freePort(start = 9931, host = '127.0.0.1') {
  return new Promise((resolve, reject) => {
    let port = start;
    let attempts = 0;
    const tryPort = () => {
      if (attempts++ > 60) { reject(new Error(i18n.t('error.noFreePort'))); return; }
      const srv = net.createServer();
      srv.once('error', () => { try { srv.close(); } catch { /* ignore */ } port++; tryPort(); });
      srv.once('listening', () => {
        srv.close(() => resolve(port));
      });
      srv.listen(port, host);
    };
    tryPort();
  });
}

function httpGet(url, timeoutMs = 2000) {
  return new Promise((resolve) => {
    const req = http.get(url, { timeout: timeoutMs }, (res) => {
      let body = '';
      res.on('data', (c) => { body += c; });
      res.on('end', () => resolve({ status: res.statusCode, body }));
    });
    req.on('timeout', () => { req.destroy(); resolve({ status: 0, body: '' }); });
    req.on('error', () => resolve({ status: 0, body: '' }));
  });
}

/** JSON-POST an den lokalen llama-server. Auth-Header nur, wenn ein Key gesetzt ist. */
function httpPostJson(url, payload, { apiKey = '', timeoutMs = 4000 } = {}) {
  return new Promise((resolve) => {
    let data;
    try { data = JSON.stringify(payload); } catch { resolve({ status: 0, body: '' }); return; }
    const target = new URL(url);
    const headers = { 'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(data) };
    if (apiKey) headers.Authorization = 'Bearer ' + apiKey;
    const req = http.request({
      hostname: target.hostname,
      port: target.port,
      path: target.pathname,
      method: 'POST',
      headers,
      timeout: timeoutMs,
    }, (res) => {
      let body = '';
      res.on('data', (c) => { body += c; });
      res.on('end', () => resolve({ status: res.statusCode, body }));
    });
    req.on('timeout', () => { req.destroy(); resolve({ status: 0, body: '' }); });
    req.on('error', () => resolve({ status: 0, body: '' }));
    req.write(data);
    req.end();
  });
}

/**
 * Setzt die Skalierung der LoRA-Adapter am laufenden Server (POST /lora-adapters).
 * Die Adapter selbst kommen per `--lora` mit; ihre Skalierung ist nur über diese
 * Laufzeit-API setzbar — `--lora-scaled` kann keine Windows-Pfade tragen.
 */
async function applyLoraScales(port, apiKey, payload, timeoutMs = 4000) {
  if (!Array.isArray(payload) || !payload.length) return { ok: true, skipped: true };
  const res = await httpPostJson(`http://127.0.0.1:${port}/lora-adapters`, payload, { apiKey, timeoutMs });
  if (res.status !== 200) throw new Error(i18n.t('error.loraScale', { status: res.status || 0 }));
  return { ok: true, skipped: false };
}

async function waitForHealth(port, { timeoutMs = 180000, onTick } = {}) {
  const start = Date.now();
  let lastStatus = 0;
  while (Date.now() - start < timeoutMs) {
    if (!proc) throw new Error(i18n.t('error.serverExited'));
    const res = await httpGet(`http://127.0.0.1:${port}/health`);
    lastStatus = res.status;
    if (res.status === 200) return true;
    if (onTick) onTick({ elapsedMs: Date.now() - start, status: res.status });
    await new Promise((r) => setTimeout(r, 700));
  }
  const tail = logs.slice(-12).map((l) => l.line).join('\n');
  throw new Error(i18n.t('error.modelLoadFailed', { status: lastStatus, tail }));
}

/**
 * Health-Check für SlenderEngine. `/health` antwortet dort schon VOR dem
 * Modell mit HTTP 200 und `loaded: false` — bereit ist die Engine erst bei
 * `loaded: true` (state `ready`). `state: "error"` bricht sofort ab, statt die
 * vollen 4 Minuten zu warten.
 */
async function waitForSlenderHealth(port, { timeoutMs = 240000, onTick } = {}) {
  const start = Date.now();
  let last = { state: 'unreachable', status: 0 };
  while (Date.now() - start < timeoutMs) {
    if (!proc) throw new Error(i18n.t('error.serverExited'));
    const res = await httpGet(`http://127.0.0.1:${port}/health`);
    last = slender.parseHealth(res.status, res.body);
    if (last.state === 'ready') return true;
    if (last.state === 'error') {
      const tail = logs.slice(-12).map((l) => l.line).join('\n');
      throw new Error(i18n.t('slender.startFailed', { state: last.engineState || 'error', tail }));
    }
    if (onTick) onTick({ elapsedMs: Date.now() - start, status: res.status, state: last });
    await new Promise((r) => setTimeout(r, 700));
  }
  const tail = logs.slice(-12).map((l) => l.line).join('\n');
  throw new Error(i18n.t('error.modelLoadFailed', { status: last.status || 0, tail }));
}

/**
 * Startzeile fürs Log: Geheimnisse maskieren. Bei SlenderEngine steht der
 * API-Key in argv (`--api-key`), und das Log landet in der Oberfläche und in
 * der Logdatei — dort hat er nichts verloren.
 */
function redactArgs(args) {
  const out = [];
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--api-key' && i + 1 < args.length) { out.push(args[i], '***'); i++; continue; }
    out.push(args[i]);
  }
  return out;
}

/** Kindprozess starten und an Logs/State hängen — gemeinsamer Pfad für alle Engines. */
function launch(executable, args, { cwd, env, detached = false }) {
  procGroup = false;
  const p = spawn(executable, args, { cwd, env, windowsHide: true, detached });
  if (detached) procGroup = true;
  const handleChunk = (stream) => (chunk) => {
    const text = chunk.toString();
    for (const line of text.split(/\r?\n/)) {
      if (line.trim()) pushLog(line.trimEnd(), stream);
    }
  };
  p.stdout.on('data', handleChunk('out'));
  p.stderr.on('data', handleChunk('err'));
  p.on('error', (err) => {
    logger.error('server spawn/process error', err);
    pushLog(`Prozessfehler: ${err.message}`, 'err');
    setState({ starting: false, running: false, error: err.message });
    proc = null;
    procGroup = false;
  });
  p.on('exit', (code, signal) => {
    pushLog(`Prozess beendet (${code === null ? 'Signal' : 'Code'} ${code === null ? signal : code})`, 'info');
    setState({ running: false, starting: false, pid: null, vision: false, error: code ? `Server beendet mit Code ${code}` : null });
    proc = null;
    procGroup = false;
  });
  proc = p;
  return p;
}

function buildArgs({ serverPath, modelPath, presetId, overrides = {}, ctx, gpuLayers, threads, port, hw, resolved = null, serverConfig = null }) {
  const preset = getPreset(presetId);
  const sampling = { ...preset.sampling, ...(overrides.sampling || {}) };
  const ms = require('./model-settings');
  const sc = serverConfig || {};
  // Effektive Werte: global < modellspezifisch < expliziter Aufruf.
  const r = resolved || ms.resolve({ global: { ctx, gpuLayers, threads }, call: overrides });
  const args = [
    '--model', modelPath,
    // Stabiler Alias: Agenten konfigurieren einmal „ModelHarbor“ und können
    // das Modell wechseln, ohne ihre Konfiguration anzufassen.
    '--alias', overrides.alias || 'ModelHarbor',
    '--host', sc.host || '127.0.0.1',
    '--port', String(port),
    '--ctx-size', String(r.ctx),
    '--n-gpu-layers', String(r.gpuLayers === undefined ? 'all' : r.gpuLayers),
    '--fit', 'on',
    '--jinja',
    '--no-perf',
    // Ohne dieses Flag liefert llama-server unter GET / seine eigene Web-UI
    // aus — auch bei --host 0.0.0.0 und ohne API-Key. ModelHarbor hat seine
    // eigene Oberfläche; die fremde UI ist nur unnötige Angriffsfläche.
    '--no-webui',
  ];
  // Server-Zugang für Agenten: API-Key, CORS, parallele Slots.
  // Kein simples --cors in llama.cpp: CORS läuft über --cors-origins
  // (Standard * = alle Origins; „localhost“ = nur same-origin).
  // Eine eigene Origin-Liste (corsOrigins) hat Vorrang; sonst gilt der
  // cors-Schalter wie bisher (false → localhost, true → kein Flag).
  // Der Key wandert NICHT in die Kommandozeile: /proc/<pid>/cmdline ist auf
  // Linux für alle lokalen Benutzer lesbar. llama-server liest ihn aus der
  // Env-Variable LLAMA_API_KEY (startServer setzt sie nur für den Kindprozess).
  const corsOrigins = scfg.effectiveCorsOrigins(sc);
  if (corsOrigins) args.push('--cors-origins', corsOrigins);
  if (sc.parallel) args.push('--parallel', String(sc.parallel));
  const cpuCount = (require('os').cpus() || []).length || 4;
  const t = r.threads || Math.max(2, cpuCount - 1);
  args.push('--threads', String(t));
  // Flash-Attention + getrennte K/V-Cache-Quantisierung, Batch, mlock/mmap, RoPE.
  // PrismML-Backends (Ordnerpfad enthält '-prism-') brauchen --load-mode statt
  // --mlock/--no-mmap (der PrismML-llama.cpp-Fork hat diese Flags entfernt).
  const prism = /-prism-|prism/i.test(serverPath || '');
  args.push(...ms.llamaArgs(r, { prism }));
  // mmproj automatisch, wenn neben dem Modell vorhanden — nur damit kann das
  // Modell Bilder sehen.
  let vision = false;
  try {
    const dir = path.dirname(modelPath);
    const mm = findVisionProjector(dir);
    if (mm) { args.push('--mmproj', path.join(dir, mm)); vision = true; }
  } catch { /* ignore */ }
  args.push(...samplingArgs(sampling));
  return { args, preset, sampling, vision };
}

/** Prüft, ob ein fester Port frei ist — Agenten brauchen eine stabile Adresse. */
function assertPortFree(port, host = '127.0.0.1') {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.once('error', () => {
      try { srv.close(); } catch { /* ignore */ }
      reject(new Error(i18n.t('error.portInUse', { port })));
    });
    srv.once('listening', () => srv.close(() => resolve(true)));
    srv.listen(port, host);
  });
}

const logger = require('./logger');

async function startServer(opts) {
  if (state.running || state.starting) {
    throw new Error(i18n.t('error.modelAlreadyRunning'));
  }
  // Engine-Auswahl aus dem Modell-Profil: SlenderEngine hat einen eigenen
  // Startpfad (Python-Server) und braucht kein llama.cpp-Backend.
  if (opts.resolved && opts.resolved.engine === slender.ENGINE_ID) {
    return startSlenderEngine(opts);
  }
  const { serverPath, modelPath, presetId = 'balanced', overrides = {}, hw } = opts;
  if (!fs.existsSync(serverPath)) throw new Error(i18n.t('error.backendMissing', { path: serverPath }));
  if (!fs.existsSync(modelPath)) throw new Error(i18n.t('error.modelFileMissing', { path: modelPath }));

  const sc = { ...(opts.serverConfig || {}) };
  // Nie ohne Key starten: der Server wäre sonst für jeden lokalen Prozess und
  // jede Webseite offen, die 127.0.0.1 anfragt. Gilt für llama UND ONNX.
  // Trimmen, weil ein Key aus Leerzeichen sonst als "vorhanden" durchrutscht.
  sc.apiKey = String(sc.apiKey || '').trim();
  if (!sc.apiKey) throw new Error(i18n.t('error.serverKeyRequired'));
  const host = sc.host || '127.0.0.1';
  const fixedPort = opts.port || sc.port || null;
  // Fester Port (Server-Tab): nicht still ausweichen, sondern klar melden.
  if (fixedPort) await assertPortFree(fixedPort, host);
  const port = fixedPort || await freePort(9931, host);
  const ctx = (opts.resolved && opts.resolved.ctx) || overrides.ctx || 8192;
  const gpuLayers = opts.resolved ? opts.resolved.gpuLayers
    : (overrides.gpuLayers !== undefined ? overrides.gpuLayers : 999);
  const { args: _b, preset, sampling, vision: llamaVision } = buildArgs({ serverPath, modelPath, presetId, overrides, ctx, gpuLayers, threads: overrides.threads, port, hw, resolved: opts.resolved || null, serverConfig: sc });

  // ONNX-Modellordner (GenAI): statt llama-server den OGA-Chat-Server starten.
  // Erkennung: Modellpfad ist ein Verzeichnis mit genai_config.json.
  const isOnnx = (() => {
    try { return fs.statSync(modelPath).isDirectory() && fs.existsSync(path.join(modelPath, 'genai_config.json')); }
    catch { return false; }
  })();
  let executable = serverPath;
  let args = _b;
  const env = { ...process.env, LD_LIBRARY_PATH: [path.dirname(serverPath), process.env.LD_LIBRARY_PATH].filter(Boolean).join(':') };
  if (isOnnx) {
    const py = opts.onnxPython;
    if (!py || !fs.existsSync(py)) {
      throw new Error(i18n.t('error.onnxBackendMissing'));
    }
    executable = py;
    // Key über Env statt argv — der app-eigene ONNX-Server liest MH_ONNX_API_KEY.
    env.MH_ONNX_API_KEY = sc.apiKey;
    const maxTok = Math.max(256, Number(overrides.maxTokens || ctx || 8192));
    args = [
      path.join(__dirname, 'onnx_server.py'),
      '--model-dir', modelPath,
      '--host', host,
      '--port', String(port),
      // Gleiche Zugangsregeln wie beim llama-Server: Key-Pflicht (via Env) und CORS.
      '--cors-origins', sc.cors === false ? 'localhost' : '*',
      '--ep', overrides.ep || 'cpu',
      '--max-tokens', String(maxTok),
    ];
    env.LD_LIBRARY_PATH = process.env.LD_LIBRARY_PATH || '';
  } else {
    // Nur der Kindprozess bekommt den Key; process.env bleibt unverändert.
    env.LLAMA_API_KEY = sc.apiKey;
  }

  logs = [];
  // Merken, womit der Prozess wirklich läuft: Bindung, Port, Key, CORS und
  // parallele Slots stecken in argv/Env und ändern sich nicht im Betrieb.
  // Das UI vergleicht damit die gespeicherte Konfiguration (restartRequired).
  const effectiveCors = isOnnx
    ? (sc.cors === false ? 'localhost' : '*')
    : scfg.effectiveCorsOrigins(sc);
  const effectiveParallel = sc.parallel ? Number(sc.parallel) : null;
  setState({
    running: false, starting: true, pid: null, port, host, corsOrigins: effectiveCors,
    parallel: effectiveParallel, apiKey: sc.apiKey || '', lan: host !== '127.0.0.1',
    model: modelPath, preset: presetId, startedAt: null,
    // ONNX-Server kann keine Bilder; llama.cpp nur mit mmproj-Projektor.
    vision: isOnnx ? false : llamaVision,
    error: null,
  });
  logger.debug(`startServer mode=${isOnnx ? 'onnx' : 'llama'} executable=${path.basename(executable)} argv=${redactArgs(args).join(' ')}`);
  pushLog(`Starte: ${path.basename(executable)} ${redactArgs(args).join(' ')}`, 'info');

  const launched = launch(executable, args, { cwd: path.dirname(executable), env });

  setState({ pid: launched.pid, engine: 'llama' });

  try {
    await waitForHealth(port, {
      timeoutMs: 240000,
      onTick: (t) => {
        if (t.elapsedMs % 5000 < 800) pushLog(`Warte auf Modell-Ladevorgang … ${(t.elapsedMs / 1000).toFixed(0)}s (HTTP ${t.status})`, 'info');
      },
    });
  } catch (e) {
    logger.error(`server health-check fehlgeschlagen nach ${port}`, e);
    await stopServer();
    setState({ error: e.message });
    throw e;
  }

  setState({ running: true, starting: false, startedAt: Date.now(), preset: presetId, sampling });
  logger.info(`model ready on port ${port}`);
  pushLog('Modell geladen — Chat ist bereit.', 'info');

  // LoRA-Skalierung nachziehen: die Adapter stecken schon in der argv, ihre
  // Skalierung setzt nur die Laufzeit-API (POST /lora-adapters). Ein Fehler
  // kippt den Start nicht — das Modell läuft dann mit Skalierung 1.0 weiter,
  // die Oberfläche warnt aber sichtbar.
  let loraWarning = null;
  const loraPayload = isOnnx ? null : require('./model-settings').loraScalePayload(opts.resolved || {});
  if (loraPayload) {
    try {
      await applyLoraScales(port, sc.apiKey, loraPayload);
      pushLog(`LoRA: ${loraPayload.length} Adapter aktiv — Skalierung gesetzt`, 'info');
    } catch (e) {
      loraWarning = e.message;
      logger.error('LoRA-Skalierung fehlgeschlagen', e);
      pushLog(`LoRA-Skalierung nicht gesetzt: ${e.message}`, 'err');
    }
  }
  setState({ loraWarning });
  return { port, pid: proc.pid, model: modelPath, preset: presetId, host, apiKey: sc.apiKey || '', lan: host !== '127.0.0.1', vision: isOnnx ? false : llamaVision };
}

/**
 * Startpfad für SlenderEngine (`python -m server` im gewählten Engine-Root).
 *
 * Bewusst getrennt von llama.cpp: eigene Flags, eigener Health-Check und
 * eigene Prozessgruppe. Der Engine-Root kommt ausschließlich aus der globalen
 * Einstellung `slenderRoot` (Main-Dialog), nie aus Modell-Einstellungen — sonst
 * könnte ein Renderer beliebigen Python-Code ausführen.
 */
async function startSlenderEngine(opts) {
  const { modelPath, presetId = 'balanced', overrides = {}, resolved = {} } = opts;
  const sc = { ...(opts.serverConfig || {}) };
  // Gleiche Mindestabsicherung wie bei llama.cpp: nie ohne API-Key starten.
  sc.apiKey = String(sc.apiKey || '').trim();
  if (!sc.apiKey) throw new Error(i18n.t('error.serverKeyRequired'));
  const host = sc.host || '127.0.0.1';
  if (!slender.isLoopbackHost(host)) throw new Error(i18n.t('slender.localOnly', { host }));

  // SlenderEngine lädt GGUF-Dateien; ONNX-Ordner und Verzeichnisse sind hier
  // grundsätzlich falsch. Klar melden statt später im Engine-Log zu rätseln.
  let st = null;
  try { st = fs.statSync(modelPath); } catch { st = null; }
  if (!st || !st.isFile() || !/\.gguf$/i.test(modelPath)) {
    throw new Error(i18n.t('slender.ggufOnly', { path: modelPath }));
  }

  const root = slender.inspectRoot(opts.slenderRoot);
  if (!root.ok) {
    throw new Error(i18n.t('slender.invalidRoot', {
      path: String(opts.slenderRoot || ''),
      missing: root.missing.join(', '),
    }));
  }

  const ms = require('./model-settings');
  const unsupported = slender.unsupportedSettings(resolved, { defaultCache: ms.DEFAULT_CACHE });
  if (unsupported.length) {
    throw new Error(i18n.t('slender.unsupported', { keys: unsupported.join(', ') }));
  }

  const fixedPort = opts.port || sc.port || null;
  if (fixedPort) await assertPortFree(fixedPort, host);
  const port = fixedPort || await freePort(9931, host);
  const ctx = resolved.ctx || overrides.ctx || 8192;

  // Vision: liegt ein Projektor neben dem Modell, wird er explizit übergeben.
  // Ohne Projektor bleibt `vision` false (UI sperrt Bild-Anhänge) — die
  // Auto-Discovery der Engine könnte sonst etwas laden, das die UI nicht kennt.
  let mmproj = null;
  try {
    const dir = path.dirname(modelPath);
    const mm = findVisionProjector(dir);
    if (mm) mmproj = path.join(dir, mm);
  } catch { /* ignore */ }

  const apiKey = sc.apiKey || '';
  const args = slender.buildArgs({
    modelPath, port, host, ctx,
    apiKey,
    loras: resolved.loraAdapters,
    binDir: root.binDir,
    mmprojPath: mmproj,
  });

  logs = [];
  setState({
    running: false, starting: true, pid: null, port, host,
    // SlenderEngine kennt weder CORS- noch Parallel-Flags: Starlette sendet
    // keine CORS-Header (Browser blockt Cross-Origin), Slots regelt die Engine.
    corsOrigins: '', parallel: null, apiKey, lan: false,
    model: modelPath, preset: presetId, startedAt: null,
    vision: !!mmproj, error: null, loraWarning: null,
  });
  logger.debug(`startSlender root=${root.root} python=${root.python} argv=${redactArgs(args).join(' ')}`);
  pushLog(`Starte: ${path.basename(root.python)} ${redactArgs(args).join(' ')}`, 'info');

  const env = { ...process.env, PYTHONUNBUFFERED: '1' };
  const launched = launch(root.python, args, {
    cwd: root.root,
    env,
    // Eigene Prozessgruppe, damit ein Stop auch das Engine-Binary mitnimmt.
    detached: process.platform !== 'win32',
  });
  setState({ pid: launched.pid, engine: slender.ENGINE_ID });

  try {
    await waitForSlenderHealth(port, {
      timeoutMs: 240000,
      onTick: (t) => {
        if (t.elapsedMs % 5000 < 800) {
          const s = (t.state && (t.state.engineState || t.state.state)) || 'loading';
          pushLog(`Warte auf SlenderEngine … ${(t.elapsedMs / 1000).toFixed(0)}s (HTTP ${t.status}, ${s})`, 'info');
        }
      },
    });
  } catch (e) {
    logger.error(`slender health-check fehlgeschlagen auf ${port}`, e);
    await stopServer();
    setState({ error: e.message });
    throw e;
  }

  const loraCount = Array.isArray(resolved.loraAdapters) ? resolved.loraAdapters.length : 0;
  setState({
    running: true, starting: false, startedAt: Date.now(),
    preset: presetId, sampling: getPreset(presetId).sampling, loraWarning: null,
  });
  logger.info(`slender ready on port ${port}`);
  pushLog(loraCount
    ? `SlenderEngine bereit — ${loraCount} LoRA-Adapter gestapelt.`
    : 'SlenderEngine bereit — Chat ist verfügbar.', 'info');
  return {
    port, pid: launched.pid, model: modelPath, preset: presetId,
    host, apiKey, lan: false, vision: !!mmproj,
    engine: slender.ENGINE_ID, loraAdapters: resolved.loraAdapters || [],
  };
}

async function stopServer() {
  if (!proc) {
    setState({ running: false, starting: false, pid: null, vision: false });
    return { stopped: true, alreadyStopped: true };
  }
  const p = proc;
  const pid = p.pid;
  pushLog('Stoppe Server …', 'info');
  return new Promise((resolve) => {
    let done = false;
    const finish = (how) => {
      if (done) return;
      done = true;
      proc = null;
      procGroup = false;
      setState({ running: false, starting: false, pid: null, vision: false });
      resolve({ stopped: true, how });
    };
    // SlenderEngine: Python-Server + Engine-Kind in einer eigenen Prozessgruppe —
    // sonst bliebe das Engine-Binary nach einem SIGKILL am VRAM hängen.
    const groupKill = procGroup && process.platform !== 'win32';
    const signal = (sig) => {
      if (groupKill) {
        try { process.kill(-pid, sig); return; } catch { /* Gruppe schon weg */ }
      }
      p.kill(sig);
    };
    const timer = setTimeout(() => {
      try {
        if (process.platform === 'win32') {
          spawn('taskkill', ['/pid', String(pid), '/T', '/F'], { windowsHide: true });
        } else {
          signal('SIGKILL');
        }
      } catch { /* ignore */ }
      finish('kill');
    }, 8000);
    p.once('exit', () => { clearTimeout(timer); finish('sigterm'); });
    try {
      if (process.platform === 'win32') {
        spawn('taskkill', ['/pid', String(pid), '/T'], { windowsHide: true });
      } else {
        signal('SIGTERM');
      }
    } catch {
      clearTimeout(timer);
      finish('error');
    }
  });
}

module.exports = {
  startServer, startSlenderEngine, stopServer, getState, on, freePort, assertPortFree,
  buildArgs, waitForHealth, waitForSlenderHealth, redactArgs, cleanupOrphans,
  applyLoraScales, httpPostJson,
};

/**
 * Beendet llama-server-Prozesse, die zu unserem Backend-Verzeichnis gehören
 * (z. B. nach einem Absturz der App liegengeblieben sind).
 */
async function cleanupOrphans(backendsDir) {
  const { execFile } = require('child_process');
  const killed = [];
  try {
    if (process.platform === 'win32') {
      const out = await new Promise((resolve) => {
        execFile('powershell.exe', ['-NoProfile', '-Command',
          "Get-CimInstance Win32_Process -Filter \"Name='llama-server.exe'\" | Select-Object ProcessId,ExecutablePath | ConvertTo-Json -Compress"],
        { timeout: 10000, windowsHide: true }, (err, stdout) => resolve(err ? '' : String(stdout || '')));
      });
      if (!out.trim()) return killed;
      let list = [];
      try { const p = JSON.parse(out.trim()); list = Array.isArray(p) ? p : [p]; } catch { return killed; }
      for (const p of list) {
        if (p && p.ExecutablePath && p.ExecutablePath.toLowerCase().startsWith(backendsDir.toLowerCase())) {
          try { process.kill(p.ProcessId, 'SIGKILL'); killed.push(p.ProcessId); } catch { /* ignore */ }
        }
      }
    } else {
      const out = await new Promise((resolve) => {
        execFile('ps', ['-eo', 'pid=,args='], { timeout: 8000 }, (err, stdout) => resolve(err ? '' : String(stdout || '')));
      });
      for (const line of out.split('\n')) {
        const m = line.trim().match(/^(\d+)\s+(.+)$/);
        if (!m) continue;
        const pid = Number(m[1]);
        const args = m[2];
        if (!args.includes('llama-server')) continue;
        if (!args.includes(backendsDir)) continue;
        if (pid === process.pid) continue;
        try { process.kill(pid, 'SIGKILL'); killed.push(pid); } catch { /* ignore */ }
      }
    }
  } catch { /* Aufräumen ist best effort */ }
  return killed;
}