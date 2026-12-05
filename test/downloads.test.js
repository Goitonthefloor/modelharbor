'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { beforeEach } = require('node:test');

const Downloads = require('../ui/downloads.js');

// Store ist pro Prozess geteilt — vor jedem Test leeren.
beforeEach(() => { Downloads.list().forEach((d) => Downloads.remove(d.id)); });

test('aggregate: einzelner Download in Prozent', () => {
  const agg = Downloads.aggregate([{ state: 'running', percent: 42, doneBytes: 42, totalBytes: 100 }]);
  assert.equal(agg.percent, 42);
  assert.equal(agg.count, 1);
  assert.equal(agg.total, 1);
  assert.equal(agg.error, 0);
});

test('aggregate: mehrere Teile werden nach Bytes gewichtet, nicht gemittelt', () => {
  const agg = Downloads.aggregate([
    { state: 'running', percent: 100, doneBytes: 25, totalBytes: 100 },
    { state: 'running', percent: 100, doneBytes: 75, totalBytes: 100 },
  ]);
  assert.equal(agg.percent, 50);
});

test('aggregate: Gewichtung auch bei unterschiedlichen Größen (125/300 = 42 %)', () => {
  const agg = Downloads.aggregate([
    { state: 'running', percent: 100, doneBytes: 25, totalBytes: 100 },
    { state: 'running', percent: 100, doneBytes: 100, totalBytes: 200 },
  ]);
  assert.equal(agg.percent, 42);
});

test('aggregate: fehlende Gesamtgröße fällt auf Durchschnitt des Prozentwerts zurück', () => {
  const agg = Downloads.aggregate([
    { state: 'running', percent: 30, doneBytes: 0, totalBytes: 0 },
    { state: 'running', percent: 70, doneBytes: 0, totalBytes: 0 },
  ]);
  assert.equal(agg.percent, 50);
});

test('aggregate: laufender Download zählt, fertige nicht mehr', () => {
  const agg = Downloads.aggregate([
    { state: 'done', percent: 100, doneBytes: 100, totalBytes: 100 },
    { state: 'running', percent: 20, doneBytes: 20, totalBytes: 100 },
  ]);
  assert.equal(agg.percent, 20);
  assert.equal(agg.count, 1);
  assert.equal(agg.total, 2);
});

test('aggregate: Fehler flaggen, ohne die Prozentanzeige zu verfälschen', () => {
  const agg = Downloads.aggregate([
    { state: 'error', percent: 40, doneBytes: 40, totalBytes: 100 },
    { state: 'running', percent: 10, doneBytes: 10, totalBytes: 100 },
  ]);
  assert.equal(agg.percent, 10);
  assert.equal(agg.error, 1);
  assert.equal(agg.count, 1);
});

test('aggregate: leer', () => {
  assert.deepEqual(Downloads.aggregate([]), { percent: 0, count: 0, total: 0, error: 0 });
});

test('normalize: Bytes haben Vorrang vor Prozent', () => {
  const entry = Downloads.normalize({ id: 'x', percent: 90, doneBytes: 10, totalBytes: 100 });
  assert.equal(entry.percent, 10);
});

test('normalize: Prozent als Fallback, wenn keine Bytes bekannt sind', () => {
  assert.equal(Downloads.normalize({ id: 'x', percent: 55 }).percent, 55);
  assert.equal(Downloads.normalize({ id: 'x', percent: null, doneBytes: 0, totalBytes: 0 }).percent, 0);
});

test('normalize: clamp auf 0..100 und Label-Fallback', () => {
  assert.equal(Downloads.normalize({ id: 'a', percent: 140 }).percent, 100);
  assert.equal(Downloads.normalize({ id: 'b', percent: -5 }).percent, 0);
  assert.equal(Downloads.normalize({ id: 'repo/model', file: 'model.gguf' }).label, 'model.gguf');
  assert.equal(Downloads.normalize({ id: 'repo/model' }).label, 'repo/model');
});

test('Store: add/update/remove und Terminal-Zustand', async () => {
  Downloads.list().forEach((d) => Downloads.remove(d.id));
  assert.equal(Downloads.list().length, 0);
  Downloads.add('a', { kind: 'model', state: 'running', percent: 0, totalBytes: 10, doneBytes: 0 });
  assert.equal(Downloads.list().length, 1);
  assert.equal(Downloads.list()[0].label, 'a');

  Downloads.update('a', { percent: 50, doneBytes: 5 });
  assert.equal(Downloads.list()[0].percent, 50);
  assert.equal(Downloads.list()[0].doneBytes, 5);

  Downloads.remove('a');
  assert.equal(Downloads.list().length, 0);
});

test('Store: fertige Downloads verschwinden nach der Pause, Fehler länger', async () => {
  Downloads.list().forEach((d) => Downloads.remove(d.id));
  Downloads.add('done', { state: 'done', percent: 100, totalBytes: 10, doneBytes: 10 }, { keepFor: 60 });
  Downloads.add('failed', { state: 'error', percent: 30, totalBytes: 10, doneBytes: 3, error: 'net' }, { keepFor: 400 });
  await new Promise((r) => setTimeout(r, 100));
  assert.deepEqual(Downloads.list().map((d) => d.id), ['failed']);
  await new Promise((r) => setTimeout(r, 400));
  assert.equal(Downloads.list().length, 0);
});

test('Store: update nach remove ist ein No-Op', () => {
  Downloads.remove('nope');
  Downloads.update('nope', { percent: 99 });
  assert.equal(Downloads.list().length, 0);
});

test('Store: Subscriber bekommt Snapshots, Abmeldung funktioniert', () => {
  Downloads.list().forEach((d) => Downloads.remove(d.id));
  const seen = [];
  const unsub = Downloads.subscribe((list) => seen.push(list.length));
  Downloads.add('s1', { percent: 0, totalBytes: 1, doneBytes: 0 });
  Downloads.remove('s1');
  unsub();
  Downloads.add('s2', { percent: 0, totalBytes: 1, doneBytes: 0 });
  Downloads.remove('s2');
  assert.deepEqual(seen, [1, 0]);
  assert.equal(Downloads.list().length, 0);
});