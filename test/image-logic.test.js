'use strict';

/*
 * Tests fuer den Bilder-Tab: Katalog-/Fit-Logik und die Datei-Ablage.
 * Kein Netzwerk, kein Electron — nur reine Logik und temporäre Ordner.
 */

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const fsp = require('fs/promises');
const os = require('os');
const path = require('path');

const logic = require('../electron/image-logic');
const dl = require('../electron/image-download');
const { createImageService } = require('../electron/image-service');

const ID = 'mh-20260101-120000-abc123';
const ID2 = 'mh-20260102-090000-xyz789';

const GPU12 = { gpus: [{ name: 'RTX 4070', vendor: 'NVIDIA', vramGB: 12 }], totalMemGB: 32 };
const GPU24 = { gpus: [{ name: 'RTX 4090', vendor: 'NVIDIA', vramGB: 24 }], totalMemGB: 64 };
const NO_GPU = { gpus: [], totalMemGB: 8 };

function tmpDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'mh-img-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test('Bilder: Katalog enthaelt die erwarteten Modelle und Engines', () => {
  const ids = logic.MODELS.map((m) => m.id);
  assert.deepEqual(ids, [
    'z-image-turbo', 'qwen-image-2.1', 'flux1-schnell', 'sdxl-turbo', 'sd-1.5',
    'minimax-h3-ncnn', 'tela-fl2va', 'pony-v6-xl', 'z-image-nsfw', 'qwen-image-uncensored',
  ]);
  assert.deepEqual(logic.ENGINES.map((e) => e.id), ['sd-cpp', 'ncnn-h3', 'tela', 'comfyui']);
  for (const model of logic.MODELS) {
    assert.ok(logic.engine(model.engine), `Engine fehlt: ${model.engine}`);
    assert.ok(model.components.length > 0, `Komponenten fehlen: ${model.id}`);
    assert.ok(model.sizeGB > 0);
    assert.ok(['standard', 'uncensored'].includes(model.content));
  }
});

test('Bilder: alle Katalogtexte sind uebersetzt', () => {
  const i18n = require('../ui/i18n');
  const keys = new Set();
  for (const model of logic.MODELS) {
    keys.add(model.descriptionKey);
    if (model.badgeKey) keys.add(model.badgeKey);
    for (const wf of model.workflows || []) if (wf.noteKey) keys.add(wf.noteKey);
  }
  for (const engine of logic.ENGINES) {
    for (const key of [engine.descKey, engine.useKey, engine.noteKey, engine.runtimeKey]) {
      if (key) keys.add(key);
    }
  }
  for (const verdict of ['gpu', 'hybrid', 'ram', 'too-big', 'tooBig']) {
    keys.add(`img.fit.${verdict}`);
    keys.add(`img.fit.${verdict}Detail`);
  }
  const missing = [...keys].filter((key) => {
    const value = i18n.MESSAGES && i18n.MESSAGES[key];
    return !value || (!value.de && !value.en);
  });
  assert.deepEqual(missing, []);
});

test('Bilder: Fit stuft 12-GB-GPU-Modelle als GPU-faehig ein', () => {
  const fit = logic.evaluateModelFit('z-image-turbo', GPU12, 200);
  assert.equal(fit.verdict, 'gpu');
  assert.equal(fit.canRun, true);
  assert.equal(fit.vars.gpu, 'RTX 4070');
  assert.equal(logic.evaluateModelFit('flux1-schnell', GPU12, 200).verdict, 'hybrid');
});

test('Bilder: MiniMax H3 FL2VA laeuft auf 12 GB VRAM / 32 GB RAM (hybrid)', () => {
  const fit = logic.evaluateModelFit('tela-fl2va', GPU12, 200);
  assert.equal(fit.verdict, 'hybrid');
  assert.equal(fit.canRun, true);
  assert.equal(fit.offload, true);
  assert.equal(fit.vars.needRam, 32);
  assert.equal(fit.vars.needVram, 12);
});

test('Bilder: FL2VA braucht mindestens 32 GB System-RAM', () => {
  const fit = logic.evaluateModelFit('tela-fl2va',
    { gpus: [{ name: 'RTX 4070', vendor: 'NVIDIA', vramGB: 12 }], totalMemGB: 24 }, 200);
  assert.equal(fit.verdict, 'too-big');
  assert.equal(fit.canRun, false);
});

test('Bilder: ohne GPU und wenig RAM ist nichts lauffaehig', () => {
  for (const id of ['z-image-turbo', 'sd-1.5', 'flux1-schnell']) {
    const fit = logic.evaluateModelFit(id, NO_GPU, 200);
    assert.equal(fit.canRun, false, id);
    assert.equal(fit.verdict, 'too-big', id);
  }
});

test('Bilder: zu wenig Speicherplatz sperrt den Download', () => {
  const fit = logic.evaluateModelFit('z-image-turbo', GPU12, 1);
  assert.equal(fit.diskOk, false);
  assert.equal(fit.canRun, false);
  assert.equal(fit.verdict, 'gpu');
});

test('Bilder: unbekanntes Modell wird abgelehnt, nicht geraten', () => {
  const fit = logic.evaluateModelFit('gibt-es-nicht', GPU12, 200);
  assert.equal(fit.canRun, false);
  assert.equal(fit.verdict, 'too-big');
});

test('Bilder: Empfehlungen enthalten Uncensored nur nach 18+', () => {
  const safe = logic.recommendModels(GPU12, { includeUncensored: false, freeDiskGB: 500 });
  assert.equal(safe.some((m) => m.content === 'uncensored'), false);
  const adult = logic.recommendModels(GPU12, { includeUncensored: true, freeDiskGB: 500 });
  assert.equal(adult.some((m) => m.content === 'uncensored'), true);
});

test('Bilder: Workflows liefern gueltige Schritte und folgen dem Modell', () => {
  for (const model of logic.MODELS) {
    const flows = logic.workflowsFor(model.id);
    assert.ok(flows.length > 0, model.id);
    for (const flow of flows) {
      assert.ok(flow.steps >= model.steps.min && flow.steps <= model.steps.max, `${model.id}/${flow.id}`);
      assert.ok(flow.width >= 256 && flow.height >= 256);
      const hw = model.engine === 'tela' ? GPU24 : GPU12;
      assert.ok(flows.some((w) => w.id === logic.recommendedWorkflow(model.id, hw)));
    }
  }
});

test('Bilder: Parameter werden begrenzt und auf 64er-Raster gerundet', () => {
  const params = logic.normalizeParams('z-image-turbo', {
    steps: 999, cfg: 99, width: 1000, height: 300, seed: -5, batch: 9,
  });
  assert.equal(params.steps, 20);
  assert.equal(params.cfg, 3);
  assert.equal(params.width, 1024);
  assert.equal(params.height, 320);
  assert.equal(params.seed, -1);
  assert.equal(params.batch, 4);
  const fixed = logic.normalizeParams('minimax-h3-ncnn', { steps: 50 });
  assert.equal(fixed.steps, logic.model('minimax-h3-ncnn').steps.def);
});

test('Bilder: jede Engine mit Asset hat ein Muster fuer linux und win32', () => {
  for (const engine of logic.ENGINES) {
    if (!engine.asset) continue;
    assert.ok(logic.assetPattern(engine.id, 'linux', 'x64'), engine.id);
    assert.ok(logic.assetPattern(engine.id, 'win32', 'x64'), engine.id);
  }
  assert.equal(logic.assetPattern('comfyui'), null);
});

test('Bilder: Galerie liest Bilder samt Metadaten und ignoriert Fremddateien', async (t) => {
  const dir = tmpDir(t);
  await fsp.writeFile(path.join(dir, ID + '.png'), Buffer.from([0x89, 0x50, 0x4e, 0x47]));
  await fsp.writeFile(path.join(dir, ID + '.json'), JSON.stringify({
    prompt: 'Testbild', negative: 'nein', modelId: 'sd-1.5', width: 512, height: 768, seed: 42,
  }));
  await fsp.writeFile(path.join(dir, 'notiz.txt'), 'kein bild');
  const list = await dl.galleryList(dir);
  assert.equal(list.length, 1);
  assert.equal(list[0].id, ID);
  assert.equal(list[0].prompt, 'Testbild');
  assert.equal(list[0].width, 512);
  await fsp.writeFile(path.join(dir, 'notiz.json'), '{"whatever":true}');
  assert.equal((await dl.galleryList(dir)).length, 1);
});

test('Bilder: Bild-Pfade wehren Pfad-Traversal ab', async (t) => {
  const dir = tmpDir(t);
  await assert.rejects(() => dl.imagePath(dir, '../geheim'), /Pfad|path|invalid/i);
  await assert.rejects(() => dl.imagePath(dir, 'a/b'), /Pfad|path|invalid/i);
  await assert.rejects(() => dl.imagePath(dir, ID2), /Bild|image/i);
});

test('Bilder: Loeschen entfernt Bild und Metadaten', async (t) => {
  const dir = tmpDir(t);
  await fsp.writeFile(path.join(dir, ID + '.jpg'), Buffer.from([0xff, 0xd8]));
  await fsp.writeFile(path.join(dir, ID + '.json'), '{}');
  await dl.deleteImage(dir, ID);
  assert.equal(fs.existsSync(path.join(dir, ID + '.jpg')), false);
  assert.equal(fs.existsSync(path.join(dir, ID + '.json')), false);
  await assert.rejects(() => dl.deleteImage(dir, ID), /Bild|image/i);
});

test('Bilder: Modellstatus haengt am Zielordner', async (t) => {
  const dir = tmpDir(t);
  assert.equal(await dl.isModelInstalled('z-image-turbo', dir), false);
  const entry = logic.model('z-image-turbo');
  const target = path.join(dir, entry.id);
  await fsp.mkdir(target, { recursive: true });
  for (const component of entry.components) {
    await fsp.writeFile(path.join(target, component.base), 'x');
  }
  assert.equal(await dl.isModelInstalled('z-image-turbo', dir), true);
});

test('Bilder: Service meldet ohne Modell einen klaren Fehler', async (t) => {
  const dataDir = tmpDir(t);
  const settings = { images: {} };
  const service = createImageService({
    dataDir,
    getSettings: () => settings,
    saveSettings: async (patch) => { Object.assign(settings, patch); },
    scanHardware: async () => GPU12,
    nativeImage: null,
  });
  const status = service.status();
  assert.equal(status.engine.state, 'stopped');
  await assert.rejects(() => service.generate({ prompt: 'Hallo' }), /Modell|model/i);
  const catalog = await service.catalog();
  assert.equal(catalog.models.length, logic.MODELS.length);
  assert.equal(catalog.engines.find((e) => e.id === 'sd-cpp').recommended, true);
  assert.equal(catalog.paths.imagesDir, path.join(dataDir, 'images'));
  service.stop();
});

test('Bilder: Service lehnt ungueltige ComfyUI-URLs ab', async (t) => {
  const dataDir = tmpDir(t);
  const service = createImageService({
    dataDir,
    getSettings: () => ({ images: {} }),
    saveSettings: async () => {},
    scanHardware: async () => GPU12,
    nativeImage: null,
  });
  await assert.rejects(() => service.checkComfy('ftp://example.com'), /URL/i);
  service.stop();
});

test('Tela: Frames/Audio in den Parametern, nur fuer Video-Modelle', (t) => {
  const tela = logic.normalizeParams('tela-fl2va', { frames: 41, audio: 'none', width: 1200, height: 704, cfg: 2 });
  assert.equal(tela.frames, 41);
  assert.equal(tela.audio, 'none');
  assert.equal(tela.batch, 1);
  assert.equal(tela.width % 64, 0);
  const defaultFrames = logic.normalizeParams('tela-fl2va', {});
  assert.equal(defaultFrames.frames, 73);
  assert.equal(defaultFrames.audio, 'generate');
  const clamped = logic.normalizeParams('tela-fl2va', { frames: 9999 });
  assert.equal(clamped.frames, 362);
  const other = logic.normalizeParams('z-image-turbo', { frames: 41, audio: 'none' });
  assert.equal(other.frames, undefined);
  assert.equal(other.audio, undefined);
  const args = logic.telaArgs('tela-fl2va', tmpDir(t), defaultFrames, '/tmp/out.mp4');
  const frameIdx = args.indexOf('--frames');
  assert.ok(frameIdx >= 0 && args[frameIdx + 1] === '73');
  const audioIdx = args.indexOf('--audio');
  assert.ok(audioIdx >= 0 && args[audioIdx + 1] === 'generate');
});
