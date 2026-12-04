"use strict";
/*
 * image-download.js - optionale Downloads fuer Bild-Engines und Bildmodelle.
 * Wird ausschliesslich auf Klick im Bilder-Tab aufgerufen, nie beim App-Start.
 */

const fs = require('fs');
const fsp = require('fs/promises');
const path = require('path');
const https = require('https');
const { pipeline } = require('stream/promises');
const i18n = require('../ui/i18n');
const models = require('./models');
const backends = require('./backends');
const { verifyDownload } = require('./integrity');
const { model, engine, componentDest, componentFileName, pickEngineAsset, isImageId, imageId, ENGINE_IDS } = require('./image-logic');

const HF = 'https://huggingface.co';

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function encodePath(value) {
  return String(value).split('/').map(encodeURIComponent).join('/');
}

async function fileExists(file) {
  try {
    const stat = await fsp.stat(file);
    return stat.isFile() && stat.size > 0;
  } catch {
    return false;
  }
}

/**
 * Laedt eine Datei nach dest und setzt einen vorhandenen .part per Range fort.
 * Ein Abbruch laesst die Datei absichtlich liegen (Resume).
 */
function downloadStream(link, dest, onProgress, { signal, timeoutMs = 90000 } = {}) {
  return new Promise((resolve, reject) => {
    if (signal && signal.aborted) {
      reject(new Error('aborted'));
      return;
    }
    const target = new URL(link);
    if (target.protocol !== 'https:') {
      reject(new Error('Nur https-Downloads erlaubt.'));
      return;
    }
    let start = 0;
    try {
      if (fs.existsSync(dest)) start = fs.statSync(dest).size;
    } catch {
      start = 0;
    }
    try {
      fs.mkdirSync(path.dirname(dest), { recursive: true });
    } catch {
      /* ignore */
    }
    const headers = { 'User-Agent': 'ModelHarbor/1.0' };
    if (start > 0) headers.Range = 'bytes=' + start + '-';
    const request = https.get(target, { headers }, (answer) => {
      if (answer.statusCode >= 300 && answer.statusCode < 400 && answer.headers.location) {
        answer.resume();
        const next = new URL(answer.headers.location, target).toString();
        downloadStream(next, dest, onProgress, { signal, timeoutMs }).then(resolve, reject);
        return;
      }
      if (answer.statusCode === 416 && start > 0) {
        answer.resume();
        resolve({ bytes: start, alreadyComplete: true });
        return;
      }
      if (answer.statusCode !== 200 && answer.statusCode !== 206) {
        answer.resume();
        reject(new Error('Download fehlgeschlagen: HTTP ' + answer.statusCode + ' ' + target.href));
        return;
      }
      const length = Number(answer.headers['content-length']) || 0;
      const total = answer.statusCode === 206 ? start + length : length;
      let received = answer.statusCode === 206 ? start : 0;
      const out = fs.createWriteStream(dest, { flags: answer.statusCode === 206 ? 'a' : 'w' });
      answer.on('data', (chunk) => {
        received += chunk.length;
        if (onProgress) onProgress({ received, total: total || null });
      });
      pipeline(answer, out, { signal }).then(() => resolve({ bytes: received, total })).catch(reject);
    });
    request.setTimeout(timeoutMs, () => request.destroy(new Error(i18n.t('img.error.timeout'))));
    request.on('error', reject);
    if (signal) {
      signal.addEventListener('abort', () => request.destroy(new Error('aborted')), { once: true });
    }
  });
}

/** Dateiliste eines HuggingFace-Repos inklusive Groesse und Digest. */
async function hfFiles(repo) {
  const answer = await models.getJson(HF + '/api/models/' + String(repo) + '?blobs=true', 30000);
  const siblings = Array.isArray(answer.siblings) ? answer.siblings : [];
  return siblings.map((entry) => {
    const lfs = entry.lfs || {};
    return {
      path: String(entry.rfilename || ''),
      size: Number(entry.size || lfs.size || 0),
      sha256: lfs.sha256 ? String(lfs.sha256) : null,
      blobId: entry.blobId ? String(entry.blobId) : null,
    };
  }).filter((entry) => entry.path && entry.size > 0);
}

function isWeightName(name) {
  return /\.(safetensors|gguf|ckpt|pt|pth|bin)$/i.test(String(name || ''));
}

/**
 * Uebersetzt den Katalog-Eintrag in konkrete Download-Dateien.
 * prefix: kompletter Unterordner (MiniMax H3), sonst genau eine Datei.
 */
async function modelFilePlan(modelId) {
  const entry = model(modelId);
  if (!entry) throw new Error(i18n.t('img.error.modelUnknown', { id: modelId }));
  const plan = [];
  for (const component of entry.components || []) {
    const list = await hfFiles(component.repo);
    let picked;
    if (component.prefix) {
      picked = list.filter((file) => file.path.startsWith(component.prefix));
      if (component.excludePrefix) {
        picked = picked.filter((file) => !file.path.startsWith(component.excludePrefix));
      }
    } else if (component.base) {
      const want = component.base;
      picked = list.filter((file) => file.path === want || path.posix.basename(file.path) === want);
      picked = picked.filter((file) => isWeightName(file.path));
    } else if (component.path) {
      picked = list.filter((file) => file.path === component.path);
    } else {
      picked = [];
    }
    if (!picked.length) {
      throw new Error(i18n.t('img.error.fileMissing', {
        repo: component.repo,
        file: component.base || component.path || component.prefix || component.repo,
      }));
    }
    for (const file of picked) {
      const dest = component.dest || (component.prefix ? file.path : componentDest(component));
      plan.push({
        repo: component.repo,
        source: file.path,
        dest,
        size: file.size,
        sha256: file.sha256,
        blobId: file.blobId,
        role: component.role || 'file',
      });
    }
  }
  return plan;
}

async function isModelInstalled(modelId, modelsDir) {
  const entry = model(modelId);
  if (!entry || !modelsDir) return false;
  const dir = path.join(modelsDir, modelId);
  for (const component of entry.components || []) {
    if (component.prefix) {
      const core = path.join(dir, component.prefix, 'transformer', 'transformer-core.ncnn.bin');
      const encoder = path.join(dir, component.prefix, 'text_encoder', 'text_encoder.ncnn.bin');
      if (!(await fileExists(core)) || !(await fileExists(encoder))) return false;
      continue;
    }
    const target = component.dest
      ? path.join(dir, component.dest)
      : (component.base && component.base.includes('/')
        ? path.join(dir, path.basename(component.base))
        : path.join(dir, componentFileName(component)));
    if (!(await fileExists(target))) return false;
  }
  return true;
}

async function downloadModel({ modelId, modelsDir, onProgress = () => {}, signal }) {
  const plan = await modelFilePlan(modelId);
  const dir = path.join(modelsDir, modelId);
  await fsp.mkdir(dir, { recursive: true });
  const totalBytes = plan.reduce((sum, file) => sum + file.size, 0);
  let doneBytes = 0;
  let filesDone = 0;

  for (const file of plan) {
    if (signal && signal.aborted) throw new Error('aborted');
    const target = path.join(dir, file.dest);
    const part = target + '.part';
    await fsp.mkdir(path.dirname(target), { recursive: true });
    const emit = (received) => onProgress({
      modelId, file: file.dest, role: file.role,
      doneBytes, totalBytes, filesDone, filesTotal: plan.length,
      received, fileTotal: file.size,
      percent: totalBytes ? Math.min(100, ((doneBytes + received) / totalBytes) * 100) : 0,
    });

    let have = 0;
    try {
      const stat = await fsp.stat(target);
      if (stat.size === file.size) have = stat.size;
    } catch {
      have = 0;
    }
    let fromPart = false;
    if (!have) {
      try {
        const stat = await fsp.stat(part);
        if (stat.size === file.size) {
          have = stat.size;
          fromPart = true;
        }
      } catch {
        have = 0;
      }
    }
    if (have) {
      if (fromPart) {
        await verifyDownload(part, { sha256: file.sha256, blobId: file.blobId }, file.dest);
        await fsp.rm(target, { force: true });
        await fsp.rename(part, target);
      }
      doneBytes += file.size;
      filesDone += 1;
      emit(0);
      continue;
    }

    emit(0);
    const answer = await downloadStream(
      HF + '/' + file.repo + '/resolve/main/' + encodePath(file.source) + '?download=true',
      part,
      (progress) => emit(progress.received),
      { signal },
    );
    if (!answer.alreadyComplete && answer.bytes !== file.size) {
      await fsp.rm(part, { force: true }).catch(() => {});
      throw new Error(i18n.t('img.error.incomplete', {
        file: file.dest,
        got: (answer.bytes / 1073741824).toFixed(2),
        expected: (file.size / 1073741824).toFixed(2),
      }));
    }
    await verifyDownload(part, { sha256: file.sha256, blobId: file.blobId }, file.dest);
    await fsp.rm(target, { force: true });
    await fsp.rename(part, target);
    doneBytes += file.size;
    filesDone += 1;
    emit(0);
  }

  onProgress({ modelId, doneBytes, totalBytes, filesDone, filesTotal: plan.length, percent: 100, phase: 'done' });
  return { modelId, dir, files: plan.length, bytes: totalBytes };
}

async function deleteModelFiles(modelId, modelsDir) {
  const entry = model(modelId);
  if (!entry) throw new Error(i18n.t('img.error.modelUnknown', { id: modelId }));
  const root = path.resolve(modelsDir);
  const target = path.resolve(modelsDir, modelId);
  if (target === root || !target.startsWith(root + path.sep)) {
    throw new Error(i18n.t('error.invalidPath'));
  }
  await fsp.rm(target, { recursive: true, force: true });
  return { deleted: modelId };
}

const MAX_IMAGE_BYTES = 40 * 1024 * 1024;
const MAX_VIDEO_BYTES = 250 * 1024 * 1024;
const IMAGE_EXT = ['.png', '.jpg', '.jpeg', '.webp', '.mp4'];

async function engineRelease(engineId) {
  const def = engine(engineId);
  if (!def || !def.releaseApi) {
    throw new Error(i18n.t('img.error.engineUnknown', { id: engineId }));
  }
  const release = await backends.getJson(def.releaseApi, 25000);
  const asset = pickEngineAsset(engineId, release, process.platform, process.arch);
  if (!asset) {
    throw new Error(i18n.t('img.error.engineAsset', {
      name: def.name,
      platform: process.platform,
      arch: process.arch,
      tag: release && release.tag_name ? release.tag_name : '',
    }));
  }
  return asset;
}

async function findEngineBinary(engineId, root) {
  const def = engine(engineId);
  if (!def) return null;
  const names = [];
  for (const name of def.binaryNames || []) {
    names.push(name);
    if (process.platform === 'win32') names.push(name + '.exe');
  }
  const found = [];
  const walk = async (dir, depth) => {
    if (depth > 4 || found.length) return;
    let entries = [];
    try {
      entries = await fsp.readdir(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      if (found.length) return;
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) await walk(full, depth + 1);
      else if (names.includes(entry.name)) found.push(full);
    }
  };
  await walk(root, 0);
  return found[0] || null;
}

/**
 * Laedt die Engine nach backendsDir/engineId und schreibt ein Manifest.
 * Kein Aufruf beim Start oder aus dem Setup.
 */
async function installEngine({ engineId, backendsDir, onProgress = () => {}, signal }) {
  const def = engine(engineId);
  if (!def || !def.releaseApi) {
    throw new Error(i18n.t('img.error.engineUnknown', { id: engineId }));
  }
  const asset = await engineRelease(engineId);
  if (!asset.sha256) {
    throw new Error(i18n.t('error.digestMissing', { file: asset.name }));
  }
  const targetDir = path.join(backendsDir, engineId);
  const tmpDir = path.join(backendsDir, '.tmp');
  await fsp.mkdir(tmpDir, { recursive: true });
  const archive = path.join(tmpDir, engineId + '-' + Date.now() + '.zip');
  try {
    await downloadStream(asset.url, archive, (progress) => {
      onProgress({
        phase: 'download',
        engineId,
        file: asset.name,
        received: progress.received,
        total: progress.total || asset.size,
        percent: progress.percent,
      });
    }, { signal });
    await verifyDownload(archive, { sha256: asset.sha256 }, asset.name);
    onProgress({ phase: 'extract', engineId, file: asset.name, percent: 100 });
    await fsp.rm(targetDir, { recursive: true, force: true });
    await fsp.mkdir(targetDir, { recursive: true });
    await backends.extractArchiveSafe(archive, targetDir);
    const binary = await findEngineBinary(engineId, targetDir);
    if (!binary) {
      throw new Error(i18n.t('img.error.engineBinary', { id: engineId }));
    }
    if (process.platform !== 'win32') {
      try { await fsp.chmod(binary, 0o755); } catch { /* ignore */ }
      const binDir = path.dirname(binary);
      let entries = [];
      try { entries = await fsp.readdir(binDir); } catch { entries = []; }
      for (const entry of entries) {
        if (/\.(so|dylib)(\.|$)|^lib.*\.(so|dylib)$/i.test(entry)) {
          try { await fsp.chmod(path.join(binDir, entry), 0o755); } catch { /* ignore */ }
        }
      }
    }
    const manifest = {
      id: engineId,
      label: def.name,
      release: asset.tag,
      installedAt: new Date().toISOString(),
      serverPath: binary,
      sizeBytes: asset.size,
    };
    await fsp.writeFile(
      path.join(targetDir, 'modelharbor-image-engine.json'),
      JSON.stringify(manifest, null, 2),
      'utf8',
    );
    return manifest;
  } finally {
    await fsp.rm(archive, { force: true }).catch(() => {});
  }
}

async function listInstalledEngines(backendsDir) {
  const out = [];
  for (const engineId of ENGINE_IDS) {
    if (engineId === 'comfyui') continue;
    const dir = path.join(backendsDir, engineId);
    try {
      const raw = await fsp.readFile(path.join(dir, 'modelharbor-image-engine.json'), 'utf8');
      const manifest = JSON.parse(raw);
      const binary = manifest.serverPath || await findEngineBinary(engineId, dir);
      if (!binary) continue;
      await fsp.access(binary, fs.constants.F_OK);
      out.push({ ...manifest, id: engineId, serverPath: binary });
    } catch {
      /* nicht installiert */
    }
  }
  return out;
}

async function removeEngine(backendsDir, engineId) {
  const def = engine(engineId);
  if (!def || engineId === 'comfyui') {
    throw new Error(i18n.t('img.error.engineUnknown', { id: engineId }));
  }
  const root = path.resolve(backendsDir);
  const target = path.resolve(backendsDir, engineId);
  if (!target.startsWith(root + path.sep)) throw new Error(i18n.t('error.invalidPath'));
  await fsp.rm(target, { recursive: true, force: true });
  return { removed: engineId };
}

/* ------------------------------- Galerie ------------------------------- */

async function diskFreeGB(dir) {
  try {
    const info = await fsp.statfs(dir);
    return Math.round((Number(info.bavail) * Number(info.bsize) / 1000000000) * 10) / 10;
  } catch {
    return null;
  }
}

async function galleryList(imagesDir, limit = 24) {
  let names = [];
  try { names = await fsp.readdir(imagesDir); } catch { return []; }
  const images = [];
  for (const name of names) {
    const ext = path.extname(name).toLowerCase();
    if (!IMAGE_EXT.includes(ext)) continue;
    const id = path.basename(name, ext);
    if (!isImageId(id)) continue;
    const file = path.join(imagesDir, name);
    let stat = null;
    try { stat = await fsp.stat(file); } catch { continue; }
    if (!stat.isFile()) continue;
    let meta = {};
    try {
      meta = JSON.parse(await fsp.readFile(path.join(imagesDir, id + '.json'), 'utf8'));
    } catch {
      meta = {};
    }
    images.push({
      id,
      file: name,
      ext,
      bytes: stat.size,
      mtime: stat.mtimeMs,
      createdAt: meta.createdAt || new Date(stat.mtimeMs).toISOString(),
      prompt: meta.prompt || '',
      negative: meta.negative || '',
      modelId: meta.modelId || '',
      modelName: meta.modelName || '',
      engineId: meta.engineId || '',
      seed: meta.seed == null ? null : meta.seed,
      steps: meta.steps == null ? null : meta.steps,
      cfg: meta.cfg == null ? null : meta.cfg,
      width: meta.width || null,
      height: meta.height || null,
      kind: meta.kind || (ext === '.mp4' ? 'video' : 'image'),
      elapsedMs: meta.elapsedMs || null,
      frames: meta.frames == null ? null : meta.frames,
    });
  }
  images.sort((a, b) => b.mtime - a.mtime);
  return images.slice(0, limit);
}

function galleryVersion(list) {
  let newest = 0;
  for (const image of list) newest = Math.max(newest, image.mtime || 0);
  return list.length + ':' + Math.round(newest);
}

/** Legt PNG und JSON-Sidecar ab; die Sidecar-Daten sind die Galerie-Wahrheit. */
async function saveImage({ imagesDir, buffer, meta }) {
  return saveMedia({ imagesDir, buffer, ext: '.png', meta });
}

async function imagePath(imagesDir, id) {
  if (!isImageId(id)) throw new Error(i18n.t('error.invalidPath'));
  const realDir = await fsp.realpath(imagesDir);
  for (const ext of IMAGE_EXT) {
    const candidate = path.join(realDir, id + ext);
    try {
      const real = await fsp.realpath(candidate);
      if (real === path.join(realDir, path.basename(real))) return real;
    } catch {
      /* weiter */
    }
  }
  throw new Error(i18n.t('img.error.imageMissing', { id }));
}

function mimeFor(file) {
  const ext = path.extname(file).toLowerCase();
  if (ext === '.jpg' || ext === '.jpeg') return 'image/jpeg';
  if (ext === '.webp') return 'image/webp';
  if (ext === '.mp4') return 'video/mp4';
  return 'image/png';
}

async function saveMedia({ imagesDir, buffer, ext, meta }) {
  const safeExt = /^\.[a-z0-9]{2,5}$/i.test(String(ext || ''))
    ? '.' + String(ext).replace(/^\./, '').toLowerCase()
    : '.png';
  await fsp.mkdir(imagesDir, { recursive: true });
  let id = imageId();
  let file = id + safeExt;
  for (let attempt = 0; attempt < 8; attempt += 1) {
    if (!fs.existsSync(path.join(imagesDir, file))) break;
    id = imageId();
    file = id + safeExt;
  }
  const payload = {
    ...meta,
    id,
    file,
    ext: safeExt,
    kind: meta.kind || (safeExt === '.mp4' ? 'video' : 'image'),
    createdAt: new Date().toISOString(),
  };
  await fsp.writeFile(path.join(imagesDir, file), buffer);
  await fsp.writeFile(path.join(imagesDir, id + '.json'), JSON.stringify(payload, null, 2), 'utf8');
  return {
    id,
    file,
    ext: safeExt,
    bytes: buffer.length,
    width: payload.width || null,
    height: payload.height || null,
    seed: payload.seed == null ? null : payload.seed,
  };
}

async function imageData(imagesDir, id, nativeImage, maxWidth = 420) {
  const file = await imagePath(imagesDir, id);
  if (path.extname(file).toLowerCase() === '.mp4') {
    const stat = await fsp.stat(file);
    if (stat.size > MAX_VIDEO_BYTES) throw new Error(i18n.t('img.error.imageTooBig'));
    return '';
  }
  if (nativeImage) {
    try {
      let image = nativeImage.createFromPath(file);
      if (!image.isEmpty()) {
        const size = image.getSize();
        if (size.width > maxWidth) image = image.resize({ width: maxWidth, quality: 'good' });
        return 'data:image/png;base64,' + image.toPNG().toString('base64');
      }
    } catch {
      /* Fallback: Originaldatei */
    }
  }
  const stat = await fsp.stat(file);
  if (stat.size > MAX_IMAGE_BYTES) throw new Error(i18n.t('img.error.imageTooBig'));
  const data = await fsp.readFile(file);
  return 'data:' + mimeFor(file) + ';base64,' + data.toString('base64');
}

async function imageFull(imagesDir, id) {
  const file = await imagePath(imagesDir, id);
  const stat = await fsp.stat(file);
  const limit = path.extname(file).toLowerCase() === '.mp4' ? MAX_VIDEO_BYTES : MAX_IMAGE_BYTES;
  if (stat.size > limit) throw new Error(i18n.t('img.error.imageTooBig'));
  const data = await fsp.readFile(file);
  return { id, mime: mimeFor(file), bytes: stat.size, data: 'data:' + mimeFor(file) + ';base64,' + data.toString('base64') };
}

async function deleteImage(imagesDir, id) {
  const file = await imagePath(imagesDir, id);
  await fsp.rm(file, { force: true });
  await fsp.rm(path.join(path.dirname(file), id + '.json'), { force: true });
  return { deleted: id };
}

module.exports = {
  HF,
  downloadStream,
  hfFiles,
  modelFilePlan,
  isModelInstalled,
  downloadModel,
  deleteModelFiles,
  engineRelease,
  findEngineBinary,
  installEngine,
  listInstalledEngines,
  removeEngine,
  diskFreeGB,
  galleryList,
  galleryVersion,
  saveMedia,
  saveImage,
  imagePath,
  imageData,
  imageFull,
  deleteImage,
};
