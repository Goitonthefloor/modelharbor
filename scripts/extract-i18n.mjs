#!/usr/bin/env node
/*
 * Extrahiert den Nachrichten-Katalog aus `ui/i18n.js` nach
 * `crates/harbor-core/assets/i18n.json`.
 *
 * Der Katalog ist eine reine Kopie der JS-Quelle: keine Textänderungen, keine
 * neuen Schlüssel. Schlüssel werden alphabetisch sortiert geschrieben, damit
 * der Diff stabil bleibt, wenn im Original Einträge verschoben werden.
 *
 * Aufruf:
 *   node scripts/extract-i18n.mjs           # Katalog neu schreiben
 *   node scripts/extract-i18n.mjs --check   # Exit 1, wenn der Katalog abweicht
 */
import { createRequire } from 'node:module';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const require = createRequire(import.meta.url);
const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');
const target = join(root, 'crates', 'harbor-core', 'assets', 'i18n.json');

const I18N = require(join(root, 'ui', 'i18n.js'));
const MESSAGES = I18N.MESSAGES;

const LANGS = ['de', 'en'];
const sorted = {};
for (const key of Object.keys(MESSAGES).sort()) {
  const entry = MESSAGES[key];
  const copy = {};
  for (const lang of LANGS) {
    if (entry[lang] != null) copy[lang] = entry[lang];
  }
  const unknown = Object.keys(entry).filter((k) => !LANGS.includes(k));
  if (unknown.length) throw new Error(`${key}: unbekannte Sprachfelder ${unknown.join(', ')}`);
  if (!Object.keys(copy).length) throw new Error(`${key}: kein Text in de/en`);
  for (const [lang, text] of Object.entries(copy)) {
    if (typeof text !== 'string' || !text.length) throw new Error(`${key}.${lang}: leer`);
  }
  sorted[key] = copy;
}

const json = `${JSON.stringify(sorted, null, 2)}\n`;

if (process.argv.includes('--check')) {
  let current = '';
  try {
    current = readFileSync(target, 'utf8');
  } catch (e) {
    if (e.code !== 'ENOENT') throw e;
  }
  if (current !== json) {
    console.error(`i18n.json weicht von ui/i18n.js ab — neu erzeugen mit: node scripts/extract-i18n.mjs`);
    process.exit(1);
  }
  console.log(`i18n.json aktuell (${Object.keys(sorted).length} Schlüssel)`);
} else {
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, json);
  console.log(`i18n.json geschrieben: ${Object.keys(sorted).length} Schlüssel`);
}
