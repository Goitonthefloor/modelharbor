#!/usr/bin/env node
/*
 * Extrahiert den kuratierten Modell-Katalog aus `electron/models.js` nach
 * `crates/harbor-core/assets/catalog.json`.
 *
 * Der Katalog ist eine reine Kopie der JS-Quelle: keine Textänderungen, keine
 * neuen Felder und **keine Umsortierung** — die Reihenfolge im Array ist die
 * kuratierte Rangfolge, die die UI anzeigt. `catalog.rs` bettet die Datei per
 * `include_str!` ein; ohne diesen Lauf entsteht bei einer Modell-Ergänzung im
 * JS stiller Drift zwischen JS-Katalog und Rust-Katalog.
 *
 * Aufruf:
 *   node scripts/extract-catalog.mjs           # Katalog neu schreiben
 *   node scripts/extract-catalog.mjs --check   # Exit 1, wenn der Katalog abweicht
 */
import { createRequire } from 'node:module';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const require = createRequire(import.meta.url);
const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');
const target = join(root, 'crates', 'harbor-core', 'assets', 'catalog.json');

const CATALOG = require(join(root, 'electron', 'models.js')).CATALOG;
if (!Array.isArray(CATALOG) || !CATALOG.length) {
  throw new Error('electron/models.js exportiert keinen CATALOG');
}
for (const entry of CATALOG) {
  if (!entry || typeof entry.repo !== 'string' || !entry.repo.length) {
    throw new Error(`Katalogeintrag ohne repo: ${JSON.stringify(entry)}`);
  }
}

const json = `${JSON.stringify(CATALOG, null, 2)}\n`;

if (process.argv.includes('--check')) {
  let current = '';
  try {
    current = readFileSync(target, 'utf8');
  } catch (e) {
    if (e.code !== 'ENOENT') throw e;
  }
  if (current !== json) {
    console.error(`catalog.json weicht von electron/models.js ab — neu erzeugen mit: node scripts/extract-catalog.mjs`);
    process.exit(1);
  }
  console.log(`catalog.json aktuell (${CATALOG.length} Einträge)`);
} else {
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, json);
  console.log(`catalog.json geschrieben: ${CATALOG.length} Einträge`);
}
