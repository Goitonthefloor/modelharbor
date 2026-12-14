'use strict';
/**
 * slender-engine.js — Startparameter für SlenderEngine (`python -m server`).
 *
 * SlenderEngine ist eine eigene Engine für Qwen-GGUF mit gestapelten,
 * skalierten GGUF-LoRAs — kein llama.cpp-Fork mit denselben Flags. Deshalb
 * gibt es hier eine eigene, explizite Flag-Liste: llama.cpp-Flags werden nie
 * weitergereicht, und eine Einstellung, die diese Engine nicht kennt, wird
 * auch nie stillschweigend verschluckt (siehe `unsupportedSettings`).
 *
 * Reine Logik (kein Electron, kein spawn, keine Netzwerkaufrufe) — damit
 * direkt mit `node --test` testbar.
 *
 * CLI-Referenz (nur die hier genutzten Flags, verifiziert gegen
 * rafid-dev/SlenderEngine, `server/app.py::parse_args`):
 *   -m/--model PATH        GGUF-Datei (auch Shard 00001-of-NNNNN)
 *   --host ADDR            Bind-Adresse (Standard 127.0.0.1)
 *   --port N               Port
 *   --max-context N        Kontextfenster
 *   --lora PATH[:SCALE]    wiederholbar; stapelt Adapter in Reihenfolge
 *   --mmproj PATH          Vision-Projektor erzwingen (sonst Auto-Discovery)
 *   --bin-dir DIR          Verzeichnis mit dem `slenderengine`-Binary
 *   --api-key KEY          Bearer/x-api-key für alle /v1/*-Routen
 */
const fs = require('fs');
const path = require('path');

const ENGINE_ID = 'slender';
/** Endung des Engine-Binaries — Windows braucht `.exe`. */
const BINARY_NAMES = process.platform === 'win32'
  ? ['slenderengine.exe']
  : ['slenderengine', 'slenderengine.exe'];

/**
 * Nur Loopback. SlenderEngine hat Admin-Routen ohne eigene Absicherung
 * (`POST /v1/engine/load`, `/v1/engine/unload`, `/v1/engine/restart`); die sind
 * zwar an den API-Key gebunden, aber eine Bindung an 0.0.0.0 ist für diese
 * Engine nicht vorgesehen. LAN → klarer Fehler statt stiller Freigabe.
 */
function isLoopbackHost(host) {
  const h = String(host === undefined || host === null ? '' : host).trim().toLowerCase()
    .replace(/^\[/, '').replace(/\]$/, '');
  return h === '127.0.0.1' || h === 'localhost' || h === '::1' || h === '0:0:0:0:0:0:0:1';
}

function isFile(p) {
  try { return fs.statSync(p).isFile(); } catch { return false; }
}

/** Python-Interpreter des Engine-venv — `.venv` vor `venv`, POSIX vor Windows. */
function pythonCandidates(root) {
  return [
    path.join(root, '.venv', 'bin', 'python3'),
    path.join(root, '.venv', 'bin', 'python'),
    path.join(root, 'venv', 'bin', 'python3'),
    path.join(root, 'venv', 'bin', 'python'),
    path.join(root, '.venv', 'Scripts', 'python.exe'),
    path.join(root, 'venv', 'Scripts', 'python.exe'),
  ];
}

/**
 * Sucht das gebaute Engine-Binary unter `<root>/build/<preset>/`; MSVC legt es
 * zusätzlich unter `Release/` ab. Ergebnis ist das Verzeichnis für `--bin-dir`,
 * damit der Server das Binary nicht über PATH raten muss.
 */
function findEngineBinary(root) {
  const buildDir = path.join(root, 'build');
  let entries = [];
  try { entries = fs.readdirSync(buildDir, { withFileTypes: true }); } catch { return null; }
  const dirs = entries.filter((e) => e.isDirectory()).map((e) => e.name).sort();
  for (const name of dirs) {
    const dir = path.join(buildDir, name);
    for (const bin of BINARY_NAMES) {
      if (isFile(path.join(dir, bin))) return { binDir: dir, binary: path.join(dir, bin) };
      const release = path.join(dir, 'Release');
      if (isFile(path.join(release, bin))) return { binDir: release, binary: path.join(release, bin) };
    }
  }
  return null;
}

/**
 * Prüft einen Engine-Root: absoluter Pfad, `server/__main__.py` (für
 * `python -m server`), venv-Python und gebautes Binary. `missing` nennt genau
 * die fehlenden Teile, damit die Oberfläche sagen kann, was fehlt.
 */
function inspectRoot(root) {
  const out = { ok: false, root: '', python: null, binDir: null, binary: null, missing: [] };
  const raw = typeof root === 'string' ? root.trim() : '';
  if (!raw) { out.missing.push('root'); return out; }
  if (!path.isAbsolute(raw)) { out.missing.push('absolute'); return out; }
  const abs = path.resolve(raw);
  out.root = abs;
  let st = null;
  try { st = fs.statSync(abs); } catch { st = null; }
  if (!st || !st.isDirectory()) { out.missing.push('root'); return out; }
  // `python -m server` braucht das Package mit __main__.py im Arbeitsverzeichnis.
  if (!isFile(path.join(abs, 'server', '__main__.py'))) out.missing.push('server');
  const python = pythonCandidates(abs).find(isFile) || null;
  if (!python) out.missing.push('venv');
  const bin = findEngineBinary(abs);
  if (!bin) out.missing.push('build');
  out.python = python;
  if (bin) { out.binDir = bin.binDir; out.binary = bin.binary; }
  out.ok = out.missing.length === 0;
  return out;
}

/**
 * Skalierung als kurzer, stabiler String (0.35, 1, 1.25). Kein Exponential-
 * format: der Engine-Parser liest den Suffix als Float, alles andere wäre
 * unnötiges Risiko.
 */
function formatScale(scale) {
  const n = Number(scale);
  if (!Number.isFinite(n)) return '1';
  return String(Number(n.toFixed(4)));
}

/**
 * LoRA-Spezifikationen für `--lora`: `PATH:SCALE`. Der Engine-Parser nimmt den
 * LETZTEN ':' und akzeptiert den Suffix nur als reinen Float — ein
 * Windows-Laufwerksbuchstabe (`C:\…`) bleibt damit unangetastet, weil vor ihm
 * immer noch `:scale` steht.
 */
function loraSpecs(loras) {
  const list = Array.isArray(loras) ? loras : [];
  const out = [];
  for (const entry of list) {
    if (!entry || typeof entry !== 'object') continue;
    const p = String(entry.path === undefined || entry.path === null ? '' : entry.path).trim();
    if (!p) continue;
    out.push(`${p}:${formatScale(entry.scale)}`);
  }
  return out;
}

/**
 * argv für `spawn(python, buildArgs(...))`.
 * `binDir` wird explizit gesetzt (kein PATH-Raten); Vision nur, wenn ein
 * Projektor neben dem Modell gefunden wurde — sonst entscheidet die
 * Auto-Discovery der Engine.
 */
function buildArgs({ modelPath, port, host = '127.0.0.1', ctx, apiKey, loras = [], binDir, mmprojPath }) {
  const args = [
    '-m', 'server',
    '--model', String(modelPath),
    '--host', String(host || '127.0.0.1'),
    '--port', String(port),
    '--max-context', String(ctx),
  ];
  // Key gehört zur Engine-CLI (`--api-key`); ein Env-Fallback existiert dort
  // nicht. Er steht damit in /proc/<pid>/cmdline — siehe docs/slender-engine.md.
  if (apiKey) args.push('--api-key', String(apiKey));
  if (binDir) args.push('--bin-dir', String(binDir));
  for (const spec of loraSpecs(loras)) args.push('--lora', spec);
  if (mmprojPath) args.push('--mmproj', String(mmprojPath));
  return args;
}

/**
 * Einstellungen, die SlenderEngine NICHT kennt, aber im Modell-Profil gesetzt
 * sind. Sie werden nicht still verworfen: der Start bricht mit klarer Meldung
 * ab, bis der Nutzer sie zurücksetzt. Nicht gesetzte (Standard-)Werte zählen
 * nicht — `gpuLayers 999` und `cacheType f16` sind llama.cpp-Defaults.
 */
function unsupportedSettings(r = {}, { defaultCache = 'f16' } = {}) {
  const out = [];
  const set = (v) => v !== null && v !== undefined;
  if (r.flashAttn === true || r.flashAttn === false) out.push('flashAttn');
  if (r.mlock) out.push('mlock');
  if (r.noMmap) out.push('noMmap');
  if (set(r.threads)) out.push('threads');
  if (set(r.gpuLayers) && Number(r.gpuLayers) !== 999) out.push('gpuLayers');
  if (set(r.batchSize)) out.push('batchSize');
  if (set(r.ubatchSize)) out.push('ubatchSize');
  if (set(r.ropeFreqBase)) out.push('ropeFreqBase');
  if (set(r.ropeFreqScale)) out.push('ropeFreqScale');
  if (set(r.nCpuMoe) && Number(r.nCpuMoe) > 0) out.push('nCpuMoe');
  if (r.cacheTypeK && r.cacheTypeK !== defaultCache) out.push('cacheTypeK');
  if (r.cacheTypeV && r.cacheTypeV !== defaultCache) out.push('cacheTypeV');
  if (r.backend && r.backend !== 'auto') out.push('backend');
  return out;
}

/**
 * `/health`-Antwort einordnen. Wichtig: SlenderEngine antwortet schon VOR dem
 * Modell mit 200 und `loaded: false` — nur `loaded === true` (state `ready`)
 * zählt als bereit. `state: "error"` ist ein harter Fehler, kein Weiterwarten.
 */
function parseHealth(status, body) {
  if (status !== 200) return { state: 'unreachable', status };
  let data = null;
  try { data = JSON.parse(String(body === undefined || body === null ? '' : body)); } catch { data = null; }
  if (!data || typeof data !== 'object') return { state: 'bad-response', status };
  const engineState = typeof data.state === 'string' ? data.state : '';
  const loaded = data.loaded === true;
  if (engineState === 'error') return { state: 'error', status, loaded, engineState };
  if (loaded && engineState === 'ready') return { state: 'ready', status, loaded, engineState };
  return { state: 'loading', status, loaded, engineState };
}

module.exports = {
  ENGINE_ID,
  isLoopbackHost,
  inspectRoot,
  findEngineBinary,
  pythonCandidates,
  formatScale,
  loraSpecs,
  buildArgs,
  unsupportedSettings,
  parseHealth,
};
