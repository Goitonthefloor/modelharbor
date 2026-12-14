'use strict';
/**
 * model-settings.js — modellspezifische Lade-/Laufzeiteinstellungen (LM-Studio-Stil).
 *
 * Kernstück: getrennte Quantisierung für K- und V-Cache. llama.cpp erlaubt dafür
 * --cache-type-k / --cache-type-v; ein quantisierter V-Cache braucht Flash-Attention.
 *
 * Gespeichert werden nur ABWEICHUNGEN vom Standard („Overrides“): fehlt ein Wert,
 * gilt der globale Wert aus den Einstellungen bzw. der llama.cpp-Standard.
 * Reine Logik + Datei-Persistenz, kein Electron — damit direkt testbar.
 */
const fs = require('fs');
const fsp = fs.promises;
const path = require('path');
// Eine Quelle für Cache-Typen/Bytes — wird auch vom Renderer benutzt (ui/kvcache.js).
const { CACHE_TYPES, CACHE_BYTES, DEFAULT_CACHE, isQuantized, kvFactor } = require('../ui/kvcache');

/** Wertebereiche: [min, max]. Alles außerhalb wird geklemmt, nicht verworfen. */
const LIMITS = {
  ctx: [512, 1048576],
  gpuLayers: [0, 999],
  batchSize: [32, 8192],
  ubatchSize: [16, 8192],
  threads: [1, 256],
  ropeFreqBase: [0, 10000000],
  ropeFreqScale: [0, 128],
  // MoE-Experten-Offload: 0 = aus (llama.cpp-Default), >0 = erste N Layer auf die CPU.
  nCpuMoe: [0, 999],
};
const BOOL_KEYS = ['flashAttn', 'mlock', 'noMmap'];
const NUM_KEYS = Object.keys(LIMITS);
/** LoRA: llama.cpp laedt mehrere Adapter ueber --lora-scaled FNAME:SCALE,... */
const LORA_MAX = 8;
const LORA_SCALE = [0, 8];
/** Diese Werte dürfen Nachkommastellen haben (RoPE-Skalierung ist oft 0.5/0.25). */
const FLOAT_KEYS = ['ropeFreqBase', 'ropeFreqScale'];
const CACHE_KEYS = ['cacheTypeK', 'cacheTypeV'];
// Fester Backend-Override je Modell: 'auto' (= aus Einstellung/Empfehlung) oder eine
// Backend-ID (z.B. 'win-prism-vulkan'). Nur als String gespeichert, nicht validiert —
// die Gültigkeit prüft der Aufrufer gegen die installierten Backends.
const BACKEND_KEYS = ['backend'];
// Engine je Modell: 'llama' (llama.cpp, Standard) oder 'slender' (SlenderEngine).
// Nur diese beiden Werte sind erlaubt — ein Tippfehler darf nicht still zur
// llama.cpp-Engine zurückfallen, deshalb prüft der Aufrufer (IPC) streng.
const ENGINES = ['llama', 'slender'];
const DEFAULT_ENGINE = 'llama';
const ENGINE_KEYS = ['engine'];
const ALL_KEYS = [...NUM_KEYS, ...BOOL_KEYS, ...CACHE_KEYS, ...BACKEND_KEYS, ...ENGINE_KEYS];

/**
 * Stabiler Schlüssel je Modell: die Modell-ID ohne Zusatzordner-Präfix.
 * So bleiben die Einstellungen erhalten, wenn sich die Reihenfolge der
 * Zusatzordner ändert — sie hängen am Modell, nicht am Ordner-Index.
 */
function modelKey(model) {
  const raw = typeof model === 'string' ? model : (model && (model.id || `${model.repo || ''}/${model.file || ''}`));
  return String(raw || '').replace(/^ext\d+:/, '');
}

function clampInt(value, [min, max], round = true) {
  const n = Number(value);
  if (!Number.isFinite(n)) return null;
  const c = Math.min(max, Math.max(min, n));
  return round ? Math.round(c) : c;
}

/**
 * Bool-Parser für Patch-Werte. Die Renderer-Formulare und die gespeicherte
 * JSON-Datei liefern Bools auch als 'false' / '0' — ein `!!value` würde daraus
 * `true` machen und llama.cpp falsche Flags geben (--mlock, --no-mmap).
 * Unbekannte Werte ergeben null (= kein Override).
 */
function parseBool(value) {
  if (typeof value === 'boolean') return value;
  if (value === 1 || value === '1') return true;
  if (value === 0 || value === '0') return false;
  const s = String(value).trim().toLowerCase();
  if (s === 'true') return true;
  if (s === 'false') return false;
  return null;
}

/**
 * LoRA-Adapter-Liste validieren. llama.cpp nimmt `--lora-scaled FNAME:SCALE,...`
 * — ein Komma im Pfad wuerde die Liste zerlegen, solche Eintraege fliegen raus.
 * Fehlende Skalierung = 1.0, Werte ausserhalb 0..8 werden geklemmt.
 */
function normalizeLoraAdapters(value) {
  const out = [];
  if (!Array.isArray(value)) return out;
  for (const entry of value) {
    if (!entry || typeof entry !== 'object') continue;
    const p = String(entry.path === undefined || entry.path === null ? '' : entry.path).trim();
    if (!p || p.includes(',')) continue;
    const n = Number(entry.scale);
    const scale = Number.isFinite(n) ? Math.min(LORA_SCALE[1], Math.max(LORA_SCALE[0], n)) : 1;
    out.push({ path: p, scale });
    if (out.length >= LORA_MAX) break;
  }
  return out;
}

/**
 * Validiert einen Override-Satz. Unbekannte Schlüssel fliegen raus, Zahlen werden
 * geklemmt, Cache-Typen gegen die Whitelist geprüft, leere Werte entfernt.
 * `ubatchSize` darf nicht größer als `batchSize` sein.
 */
function normalize(patch) {
  const out = {};
  if (!patch || typeof patch !== 'object') return out;
  for (const key of NUM_KEYS) {
    if (patch[key] === undefined || patch[key] === null || patch[key] === '') continue;
    const v = clampInt(patch[key], LIMITS[key], !FLOAT_KEYS.includes(key));
    if (v !== null) out[key] = v;
  }
  for (const key of BOOL_KEYS) {
    if (patch[key] === undefined || patch[key] === null || patch[key] === '') continue;
    const flag = parseBool(patch[key]);
    if (flag !== null) out[key] = flag;
  }
  for (const key of CACHE_KEYS) {
    const v = patch[key];
    if (v === undefined || v === null || v === '') continue;
    if (CACHE_TYPES.includes(String(v))) out[key] = String(v);
  }
  // Backend-Override: String ('auto' oder Backend-ID). Leer/null = kein Override.
  if (patch.backend !== undefined && patch.backend !== null && String(patch.backend).trim() !== '') {
    out.backend = String(patch.backend).trim();
  }
  // Engine: nur bekannte IDs. Unbekannte Werte fliegen hier raus (Lesen einer
  // Datei darf nie werfen); der IPC-Pfad lehnt sie zusätzlich explizit ab.
  if (patch.engine !== undefined && patch.engine !== null && String(patch.engine).trim() !== '') {
    const e = String(patch.engine).trim().toLowerCase();
    if (ENGINES.includes(e)) out.engine = e;
  }
  // LoRA-Adapter: Array explizit gesetzt (auch leer) = Override; so laesst sich
  // eine gespeicherte Liste gezielt wieder leeren.
  if (Array.isArray(patch.loraAdapters)) out.loraAdapters = normalizeLoraAdapters(patch.loraAdapters);
  if (out.batchSize !== undefined && out.ubatchSize !== undefined && out.ubatchSize > out.batchSize) {
    out.ubatchSize = out.batchSize;
  }
  return out;
}

/**
 * Effektive Werte: global (Einstellungen) < modellspezifisch < expliziter Aufruf.
 * Alle drei Ebenen laufen durch `normalize`, damit auch globale Werte validiert
 * werden und die Vorrangregel für JEDEN Schlüssel gilt (vorher fielen mlock,
 * noMmap und batchSize still auf false/false/null zurück).
 * `flashAttn: null` bedeutet „auto“ (llama.cpp entscheidet).
 * Regel: quantisierter V-Cache erzwingt Flash-Attention, sonst startet llama-server nicht.
 */
function resolve({ global = {}, model = {}, call = {} } = {}) {
  const g = normalize(global);
  const m = normalize(model);
  const c = normalize(call);
  const pick = (key, fallback) => (
    c[key] !== undefined ? c[key]
      : (m[key] !== undefined ? m[key]
        : (g[key] !== undefined ? g[key] : fallback))
  );

  const cacheTypeK = pick('cacheTypeK', DEFAULT_CACHE);
  const cacheTypeV = pick('cacheTypeV', DEFAULT_CACHE);
  let flashAttn = pick('flashAttn', null);
  const notes = [];
  if (isQuantized(cacheTypeV) && flashAttn !== true) {
    flashAttn = true;
    notes.push('vCacheNeedsFlashAttn');
  }
  const batchSize = pick('batchSize', null);
  let ubatchSize = pick('ubatchSize', null);
  if (batchSize !== null && ubatchSize !== null && ubatchSize > batchSize) ubatchSize = batchSize;

  return {
    ctx: pick('ctx', 8192),
    gpuLayers: pick('gpuLayers', 999),
    threads: pick('threads', null),
    flashAttn,
    cacheTypeK,
    cacheTypeV,
    batchSize,
    ubatchSize,
    mlock: pick('mlock', false),
    noMmap: pick('noMmap', false),
    ropeFreqBase: pick('ropeFreqBase', null),
    ropeFreqScale: pick('ropeFreqScale', null),
    // MoE-Experten-Offload (--n-cpu-moe); 0/absent = llama.cpp-Default.
    nCpuMoe: pick('nCpuMoe', null),
    // LoRA-Adapter des Modells (--lora-scaled); leere Liste = keine Adapter.
    loraAdapters: pick('loraAdapters', []),
    // Backend-Override je Modell (null = keins; sonst 'auto' oder Backend-ID).
    // Explicit call > model > global — wirkt nur auf die Backend-Auswahl.
    backend: pick('backend', null),
    // Engine: 'llama' (Standard) oder 'slender'. Entscheidet, welcher Prozess
    // gestartet wird; 'slender' ignoriert die Backend-Auswahl vollständig.
    engine: pick('engine', DEFAULT_ENGINE),
    notes,
    customized: Object.keys(m).length > 0,
  };
}

/** llama.cpp-Flags für die effektiven Werte (nur gesetzte Optionen). */
function llamaArgs(r, opts = {}) {
  const args = [];
  if (r.flashAttn === true) args.push('--flash-attn', 'on');
  else if (r.flashAttn === false) args.push('--flash-attn', 'off');
  else args.push('--flash-attn', 'auto');
  args.push('--cache-type-k', r.cacheTypeK || DEFAULT_CACHE);
  args.push('--cache-type-v', r.cacheTypeV || DEFAULT_CACHE);
  if (r.batchSize !== null && r.batchSize !== undefined) args.push('--batch-size', String(r.batchSize));
  if (r.ubatchSize !== null && r.ubatchSize !== undefined) args.push('--ubatch-size', String(r.ubatchSize));
  // PrismML-Fork: --mlock/--no-mmap sind entfernt, ersetzt durch --load-mode.
  // Reguläres llama.cpp versteht --load-mode nicht, also je nach Backend.
  if (opts.prism) {
    // --load-mode: auto | none | mmap | mlock | mmap+mlock | dio
    if (r.noMmap) args.push('--load-mode', 'none');
    else if (r.mlock) args.push('--load-mode', 'mlock');
  } else {
    if (r.mlock) args.push('--mlock');
    if (r.noMmap) args.push('--no-mmap');
  }
  if (r.ropeFreqBase !== null && r.ropeFreqBase !== undefined) args.push('--rope-freq-base', String(r.ropeFreqBase));
  if (r.ropeFreqScale !== null && r.ropeFreqScale !== undefined) args.push('--rope-freq-scale', String(r.ropeFreqScale));
  // LoRA-Adapter: je Adapter ein eigenes --lora-Flag (llama.cpp haengt an die
  // Liste an). Bewusst NICHT --lora-scaled: dessen Parser zerlegt FNAME:SCALE
  // am ':' und verlangt genau zwei Teile — ein Windows-Pfad (C:\...) hat schon
  // eins, der Server startet dann gar nicht. Die Skalierung setzt stattdessen
  // POST /lora-adapters nach dem Health-Check (loraScalePayload).
  const loras = Array.isArray(r.loraAdapters) ? r.loraAdapters : [];
  for (const a of loras) args.push('--lora', a.path);
  // MoE-Experten-Offload: erste N Layer auf die CPU (RAM statt VRAM).
  if (r.nCpuMoe !== null && r.nCpuMoe !== undefined && r.nCpuMoe > 0) {
    args.push('--n-cpu-moe', String(r.nCpuMoe));
  }
  return args;
}

/**
 * Skalierung der Adapter für `POST /lora-adapters`: `[{ id, scale }]`.
 * llama-server setzt alle Adapter auf 0, deren ID im Body fehlt — deshalb
 * immer die vollständige Liste in argv-Reihenfolge. Ohne Adapter: null.
 */
function loraScalePayload(r) {
  const loras = Array.isArray(r.loraAdapters) ? r.loraAdapters : [];
  if (!loras.length) return null;
  return loras.map((a, i) => ({ id: i, scale: a.scale }));
}

/** Kurzfassung fürs UI/Badge, z. B. „K q4_0 · V q8_0 · FA“. */
function summary(r) {
  const bits = [];
  if (r.engine === 'slender') bits.push('Slender');
  if (r.cacheTypeK !== DEFAULT_CACHE) bits.push(`K ${r.cacheTypeK}`);
  if (r.cacheTypeV !== DEFAULT_CACHE) bits.push(`V ${r.cacheTypeV}`);
  if (r.flashAttn === true) bits.push('FA');
  if (r.flashAttn === false) bits.push('FA off');
  if (r.ctx) bits.push(`ctx ${r.ctx}`);
  if (r.gpuLayers !== null && r.gpuLayers !== undefined && r.gpuLayers !== 999) bits.push(`ngl ${r.gpuLayers}`);
  if (Array.isArray(r.loraAdapters) && r.loraAdapters.length) bits.push(`LoRA ${r.loraAdapters.length}`);
  if (r.nCpuMoe) bits.push(`MoE ${r.nCpuMoe}`);
  return bits.join(' · ');
}

/* --------------------------- Persistenz --------------------------- */

async function readStore(file) {
  try {
    const raw = await fsp.readFile(file, 'utf8');
    const data = JSON.parse(raw);
    if (!data || typeof data !== 'object' || Array.isArray(data)) return {};
    const out = {};
    for (const [key, value] of Object.entries(data)) {
      const clean = normalize(value);
      if (Object.keys(clean).length) out[String(key)] = clean;
    }
    return out;
  } catch {
    return {};
  }
}

async function writeStore(file, data) {
  await fsp.mkdir(path.dirname(file), { recursive: true });
  await fsp.writeFile(file, JSON.stringify(data, null, 2), 'utf8');
}

module.exports = {
  CACHE_TYPES, CACHE_BYTES, DEFAULT_CACHE, LIMITS, ALL_KEYS,
  ENGINES, DEFAULT_ENGINE,
  isQuantized, modelKey, parseBool, normalize, normalizeLoraAdapters,
  resolve, kvFactor, llamaArgs, loraScalePayload, summary,
  LORA_MAX, LORA_SCALE,
  readStore, writeStore,
};
