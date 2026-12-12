#!/usr/bin/env node
/*
 * Extrahiert den Bild-Katalog aus `electron/image-data.js` und
 * `electron/image-models.js` nach `crates/harbor-core/assets/image-catalog.json`.
 *
 * Das Asset ist keine flache Kopie, sondern die Zusammenführung beider
 * JS-Quellen unter den Schlüsseln, die `image_logic.rs` erwartet:
 *
 *   { content: CONTENT, engineIds: ENGINE_IDS, engines: ENGINES, models: MODELS }
 *
 * Einzige Umformung gegenüber dem JS: die Release-Asset-Muster in
 * `engine.asset` sind dort echte `RegExp`-Objekte — `JSON.stringify` macht
 * daraus stillschweigend `{}`. Sie werden deshalb zu `{ re, flags }`
 * verflacht, genau die Form der `AssetPattern`-Struct im Rust-Core.
 * Reihenfolge und Feldnamen bleiben sonst unangetastet.
 *
 * Kein Trailing-Newline: das Asset ist historisch ohne abschließenden Zeilen-
 * umbruch geschrieben, und dieses Gate soll die vorhandene Datei byte-gleich
 * reproduzieren statt sie neu zu formatieren.
 *
 * Aufruf:
 *   node scripts/extract-image-catalog.mjs           # Katalog neu schreiben
 *   node scripts/extract-image-catalog.mjs --check   # Exit 1, wenn er abweicht
 */
import { createRequire } from 'node:module';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const require = createRequire(import.meta.url);
const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');
const target = join(root, 'crates', 'harbor-core', 'assets', 'image-catalog.json');

const { CONTENT, ENGINES, ENGINE_IDS } = require(join(root, 'electron', 'image-data.js'));
const { MODELS } = require(join(root, 'electron', 'image-models.js'));

if (!Array.isArray(ENGINES) || !ENGINES.length) {
  throw new Error('electron/image-data.js exportiert keine ENGINES');
}
for (const engine of ENGINES) {
  if (!engine || typeof engine.id !== 'string' || !engine.id.length) {
    throw new Error(`Engine ohne id: ${JSON.stringify(engine)}`);
  }
}
if (!Array.isArray(MODELS) || !MODELS.length) {
  throw new Error('electron/image-models.js exportiert keine MODELS');
}

// Der Export und die Ableitung aus ENGINES dürfen nicht auseinanderlaufen —
// sonst zeigt das Asset Engine-IDs, die es im Katalog nicht gibt.
const derivedIds = ENGINES.map((engine) => engine.id);
if (JSON.stringify(ENGINE_IDS) !== JSON.stringify(derivedIds)) {
  throw new Error(`ENGINE_IDS (${JSON.stringify(ENGINE_IDS)}) passt nicht zu ENGINES (${JSON.stringify(derivedIds)})`);
}

/** RegExp → `{ re, flags }`, alles andere rekursiv unverändert kopieren. */
function plain(value) {
  if (value instanceof RegExp) {
    const pattern = { re: value.source };
    if (value.flags) pattern.flags = value.flags;
    return pattern;
  }
  if (Array.isArray(value)) return value.map(plain);
  if (value && typeof value === 'object') {
    const copy = {};
    for (const key of Object.keys(value)) copy[key] = plain(value[key]);
    return copy;
  }
  return value;
}

const catalog = plain({ content: CONTENT, engineIds: ENGINE_IDS, engines: ENGINES, models: MODELS });
const json = JSON.stringify(catalog, null, 2);

if (process.argv.includes('--check')) {
  let current = '';
  try {
    current = readFileSync(target, 'utf8');
  } catch (e) {
    if (e.code !== 'ENOENT') throw e;
  }
  if (current !== json) {
    console.error(`image-catalog.json weicht von electron/image-data.js + image-models.js ab — neu erzeugen mit: node scripts/extract-image-catalog.mjs`);
    process.exit(1);
  }
  console.log(`image-catalog.json aktuell (${ENGINES.length} Engines, ${MODELS.length} Modelle)`);
} else {
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, json);
  console.log(`image-catalog.json geschrieben: ${ENGINES.length} Engines, ${MODELS.length} Modelle`);
}
