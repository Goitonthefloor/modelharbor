"use strict";
/*
 * image-service.js - Zustand und Ablaeufe fuer den Bilder-Tab.
 *
 * Der Service laeuft im Main-Prozess. Er startet Engines nur auf Anforderung
 * (loadModel), laedt Modelle nur auf Klick und fuehrt Generierungen als Job
 * im Hintergrund aus. Der Renderer pollt status/catalog.
 */

const fs = require('fs');
const fsp = require('fs/promises');
const path = require('path');
const os = require('os');
const crypto = require('crypto');
const { spawn } = require('child_process');
const i18n = require('../ui/i18n');
const server = require('./server');
const dl = require('./image-download');
const logic = require('./image-logic');

const MAX_LOG_LINES = 300;
const MAX_JOBS = 12;

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function randomToken(size = 8) {
  return crypto.randomBytes(size).toString('hex');
}

function isHttpUrl(value) {
  try {
    const parsed = new URL(String(value));
    return parsed.protocol === 'http:' || parsed.protocol === 'https:';
  } catch {
    return false;
  }
}

function normalizeUrl(value) {
  const url = new URL(String(value).trim());
  if (url.protocol !== 'http:' && url.protocol !== 'https:') {
    throw new Error(i18n.t('img.error.comfyUrl'));
  }
  if (!url.hostname) throw new Error(i18n.t('img.error.comfyUrl'));
  return url.toString().replace(/\/+$/, '');
}

async function request(link, options = {}) {
  const controller = new AbortController();
  const timeoutMs = options.timeoutMs || 15000;
  let timedOut = false;
  const timer = setTimeout(() => { timedOut = true; controller.abort(); }, timeoutMs);
  const onAbort = () => controller.abort();
  if (options.signal) options.signal.addEventListener('abort', onAbort, { once: true });
  try {
    const answer = await fetch(link, {
      method: options.method || 'GET',
      headers: options.body != null
        ? { 'Content-Type': 'application/json', ...(options.headers || {}) }
        : (options.headers || {}),
      body: options.body != null ? JSON.stringify(options.body) : options.rawBody,
      signal: controller.signal,
      redirect: 'follow',
    });
    const text = await answer.text();
    return { answer, text, timedOut };
  } finally {
    clearTimeout(timer);
    if (options.signal) options.signal.removeEventListener('abort', onAbort);
  }
}

function errorDetail(data, text) {
  const value = data && (data.error || data.message || data.detail);
  if (value && typeof value === 'string') return value.slice(0, 300);
  if (value && typeof value === 'object') {
    try { return JSON.stringify(value).slice(0, 300); } catch { return ''; }
  }
  return text ? String(text).trim().slice(0, 300) : '';
}

async function httpJson(link, options = {}) {
  const { answer, text } = await request(link, options);
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = null; }
  if (!answer.ok) {
    const detail = errorDetail(data, text);
    throw new Error('HTTP ' + answer.status + (detail ? ': ' + detail : ''));
  }
  return data;
}

async function httpBuffer(link, options = {}) {
  const controller = new AbortController();
  const timeoutMs = options.timeoutMs || 60000;
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  const onAbort = () => controller.abort();
  if (options.signal) options.signal.addEventListener('abort', onAbort, { once: true });
  try {
    const answer = await fetch(link, { method: 'GET', signal: controller.signal, redirect: 'follow' });
    if (!answer.ok) throw new Error('HTTP ' + answer.status + ' ' + link);
    const length = Number(answer.headers.get('content-length')) || 0;
    return { buffer: Buffer.from(await answer.arrayBuffer()), length };
  } finally {
    clearTimeout(timer);
    if (options.signal) options.signal.removeEventListener('abort', onAbort);
  }
}

async function comfyCheckpoints(url) {
  try {
    const info = await httpJson(url + '/object_info/CheckpointLoaderSimple', { timeoutMs: 5000 });
    const node = info && info.CheckpointLoaderSimple;
    const required = node && node.input && node.input.required;
    const field = required && required.ckpt_name;
    let list = null;
    if (Array.isArray(field)) list = Array.isArray(field[0]) ? field[0] : field;
    if (!Array.isArray(list)) return [];
    return list.map((name) => String(name)).filter((name) => name && name !== 'None');
  } catch {
    return [];
  }
}

function createImageService({ dataDir, getSettings, saveSettings, scanHardware, nativeImage, onDownload }) {
  const state = {
    engine: {
      state: 'stopped',
      engineId: null,
      modelId: null,
      modelName: null,
      port: null,
      url: null,
      error: null,
      logs: [],
      startedAt: null,
      child: null,
    },
    job: null,
    download: null,
    comfy: { url: '', dir: '', online: false, version: null, checkpoints: [], error: null },
    freeDiskGB: null,
    galleryVersion: '0',
    startedComfy: null,
  };
  const jobs = new Map();
  let comfyCache = { at: 0, url: '', value: null };

  function imageSettings() {
    const host = getSettings() || {};
    const images = host.images || {};
    const paths = images.paths || {};
    const comfy = images.comfy || {};
    return {
      paths: {
        modelsDir: paths.modelsDir || path.join(dataDir, 'image-models'),
        backendsDir: paths.backendsDir || path.join(dataDir, 'image-backends'),
        imagesDir: paths.imagesDir || path.join(dataDir, 'images'),
      },
      comfy: {
        url: comfy.url || 'http://127.0.0.1:8188',
        dir: comfy.dir || '',
      },
      adultConfirmed: !!images.adultConfirmed,
      engineId: images.engineId || null,
      modelId: images.modelId || null,
      workflowId: images.workflowId || null,
      params: images.params && typeof images.params === 'object' ? images.params : {},
    };
  }

  async function ensureDirs() {
    const paths = imageSettings().paths;
    for (const dir of [paths.modelsDir, paths.backendsDir, paths.imagesDir]) {
      await fsp.mkdir(dir, { recursive: true });
    }
    return paths;
  }

  async function saveImageSettings(patch = {}) {
    const previous = (getSettings() || {}).images || {};
    const base = imageSettings();
    const nextPaths = { ...base.paths, ...(patch.paths || {}) };
    for (const key of ['modelsDir', 'backendsDir', 'imagesDir']) {
      const value = nextPaths[key];
      if (typeof value !== 'string' || !value.trim() || !path.isAbsolute(value)) {
        throw new Error(i18n.t('error.invalidPath'));
      }
    }
    const nextComfy = { ...base.comfy, ...(patch.comfy || {}) };
    if (nextComfy.url && !isHttpUrl(nextComfy.url)) {
      throw new Error(i18n.t('img.error.comfyUrl'));
    }
    if (nextComfy.dir) nextComfy.dir = String(nextComfy.dir);
    const next = {
      ...previous,
      ...base,
      ...patch,
      paths: nextPaths,
      comfy: nextComfy,
      params: { ...base.params, ...(patch.params || {}) },
    };
    await saveSettings({ images: next });
    await ensureDirs();
    return imageSettings();
  }

  function engineLogs(entry) {
    return (entry.logs || []).slice(-40);
  }

  function jobActivity() {
    const logs = String(state.engine && state.engine.logs || [])
      .split('\n')
      .map((line) => String(line || '').replace(/\r/g, ' ').trim())
      .filter(Boolean);
    const lastLog = logs.length ? logs[logs.length - 1].slice(0, 400) : null;
    let speed = null;
    for (let index = logs.length - 1; index >= 0; index -= 1) {
      const match = String(logs[index]).match(/([\d.,]+)\s*it\/s/);
      if (match) {
        const value = Number(match[1].replace(',', '.'));
        if (Number.isFinite(value) && value > 0) { speed = value; break; }
      }
    }
    return { speed, lastLog };
  }

  function publicJob(job) {
    if (!job) return null;
    const activity = jobActivity();
    return {
      id: job.id,
      state: job.state,
      phase: job.phase,
      percent: Math.round(job.percent || 0),
      step: job.step || null,
      total: job.total || null,
      index: job.index || null,
      count: job.count || null,
      startedAt: job.startedAt,
      finishedAt: job.finishedAt || null,
      error: job.error || null,
      modelId: job.modelId,
      engineId: job.engineId,
      speed: activity.speed,
      lastLog: activity.lastLog,
      prompt: String(job.prompt || '').slice(0, 500),
      files: (job.files || []).map((file) => ({
        id: file.id, file: file.file, width: file.width, height: file.height, seed: file.seed,
      })),
    };
  }

  function publicDownload(entry) {
    if (!entry) return null;
    return {
      kind: entry.kind,
      engineId: entry.engineId || null,
      modelId: entry.modelId || null,
      file: entry.file || null,
      phase: entry.phase || null,
      received: entry.received || 0,
      total: entry.total || null,
      doneBytes: entry.doneBytes != null ? entry.doneBytes : (entry.received || 0),
      totalBytes: entry.totalBytes != null ? entry.totalBytes : (entry.total || null),
      percent: Math.round(entry.percent || 0),
      filesDone: entry.filesDone || 0,
      filesTotal: entry.filesTotal || 0,
      state: entry.state || 'running',
      error: entry.error || null,
      startedAt: entry.startedAt || null,
    };
  }

  // Globaler Fortschritts-Hinweis für den Download-Indikator (Ring + %).
  // Throttled, damit pro Chunk kein IPC-Paket rausgeht; Abschluss immer sofort.
  let lastDownloadNotify = 0;
  function notifyDownload(force) {
    const now = Date.now();
    if (!force && now - lastDownloadNotify < 150) return;
    lastDownloadNotify = now;
    if (typeof onDownload === 'function') {
      try { onDownload(publicDownload(state.download)); } catch { /* Notifier kippt den Download nicht */ }
    }
  }

  function status() {
    return {
      engine: {
        state: state.engine.state,
        engineId: state.engine.engineId,
        modelId: state.engine.modelId,
        modelName: state.engine.modelName,
        port: state.engine.port,
        url: state.engine.url,
        error: state.engine.error,
        startedAt: state.engine.startedAt,
        phase: state.engine.phase || null,
        logs: engineLogs(state.engine),
      },
      job: publicJob(state.job),
      download: state.download ? publicDownload(state.download) : null,
      comfy: {
        url: state.comfy.url || imageSettings().comfy.url,
        dir: state.comfy.dir,
        online: state.comfy.online,
        version: state.comfy.version,
        checkpoints: state.comfy.checkpoints,
        error: state.comfy.error,
      },
      paths: {
        ...imageSettings().paths,
        freeDiskGB: state.freeDiskGB,
      },
      galleryVersion: state.galleryVersion,
    };
  }

  function findPython(dir, main) {
    const base = path.dirname(main);
    const candidates = process.platform === 'win32'
      ? [
        path.join(base, 'python_embeded', 'python.exe'),
        path.join(base, 'venv', 'Scripts', 'python.exe'),
        path.join(base, '.venv', 'Scripts', 'python.exe'),
        'python',
      ]
      : [
        path.join(base, 'venv', 'bin', 'python'),
        path.join(base, '.venv', 'bin', 'python'),
        path.join(base, 'venv', 'bin', 'python3'),
        path.join(base, '.venv', 'bin', 'python3'),
        'python3',
      ];
    for (const candidate of candidates) {
      if (!candidate.startsWith(path.sep)) return candidate;
      try { if (fs.existsSync(candidate)) return candidate; } catch { /* weiter */ }
    }
    return null;
  }

  async function comfyProbe(url, force = false) {
    const target = String(url || '').trim();
    const dir = imageSettings().comfy.dir;
    if (!target || !isHttpUrl(target)) {
      return { url: target, dir, online: false, version: null, checkpoints: [], error: '' };
    }
    if (!force && comfyCache.value && comfyCache.url === target && Date.now() - comfyCache.at < 8000) {
      return comfyCache.value;
    }
    let value;
    try {
      const stats = await httpJson(target + '/system_stats', { timeoutMs: 2500 });
      const system = (stats && stats.system) || {};
      const checkpoints = await comfyCheckpoints(target);
      value = {
        url: target,
        dir,
        online: true,
        version: system.comfyui_version ? String(system.comfyui_version) : null,
        checkpoints,
        error: null,
      };
    } catch (error) {
      value = { url: target, dir, online: false, version: null, checkpoints: [], error: error.message || 'offline' };
    }
    comfyCache = { at: Date.now(), url: target, value };
    return value;
  }

  async function refreshComfy(url) {
    const value = await comfyProbe(url, true);
    state.comfy = { ...state.comfy, ...value };
    return value;
  }

  async function catalog() {
    const cfg = imageSettings();
    await ensureDirs();
    const hw = await scanHardware();
    const installed = await dl.listInstalledEngines(cfg.paths.backendsDir);
    const manifestById = new Map(installed.map((entry) => [entry.id, entry]));
    const rec = logic.recommendEngine(hw);
    const freeDiskGB = await dl.diskFreeGB(cfg.paths.imagesDir);
    state.freeDiskGB = freeDiskGB;
    const comfy = await comfyProbe(cfg.comfy.url);
    state.comfy = { ...state.comfy, ...comfy };

    const engines = logic.ENGINES.map((entry) => ({
      id: entry.id,
      name: entry.name,
      kind: entry.kind,
      runtimeKey: entry.runtimeKey,
      approxMB: entry.approxMB,
      descKey: entry.descKey,
      useKey: entry.useKey,
      whyKey: entry.whyKey,
      noteKey: entry.noteKey,
      recommended: entry.id === rec.primary,
      available: entry.id === 'comfyui' ? true : !!logic.assetPattern(entry.id),
      installed: entry.id === 'comfyui' ? comfy.online : manifestById.has(entry.id),
      manifest: manifestById.get(entry.id) || null,
    }));

    const recommendedIds = logic.recommendModels(hw, {
      includeUncensored: cfg.adultConfirmed,
      freeDiskGB,
    }).slice(0, 3).map((item) => item.id);

    const models = [];
    for (const entry of logic.MODELS) {
      models.push({
        ...entry,
        fit: logic.evaluateModelFit(entry.id, hw, freeDiskGB),
        installed: await dl.isModelInstalled(entry.id, cfg.paths.modelsDir),
        recommended: recommendedIds.includes(entry.id),
        recommendedWorkflow: logic.recommendedWorkflow(entry.id, hw),
        workflows: logic.workflowsFor(entry.id),
      });
    }

    const gallery = await dl.galleryList(cfg.paths.imagesDir, 24);
    state.galleryVersion = dl.galleryVersion(gallery);
    return {
      engines,
      models,
      comfy,
      paths: { ...cfg.paths, freeDiskGB },
      settings: {
        adultConfirmed: cfg.adultConfirmed,
        engineId: cfg.engineId,
        modelId: cfg.modelId,
        workflowId: cfg.workflowId,
        params: cfg.params,
      },
      hardware: logic.hardwareBudget(hw),
      recommendedEngine: rec.primary,
      recommendedReason: rec.reasonKey,
      recommendedModelIds: recommendedIds,
      status: status(),
      gallery,
      galleryVersion: state.galleryVersion,
    };
  }

  async function checkComfy(url) {
    const target = normalizeUrl(url || imageSettings().comfy.url);
    const value = await refreshComfy(target);
    await saveImageSettings({ comfy: { url: target } });
    return value;
  }

  async function comfyCheckpointsList() {
    const cfg = imageSettings();
    if (!cfg.comfy.url || !isHttpUrl(cfg.comfy.url)) return [];
    const value = await refreshComfy(cfg.comfy.url);
    return value.checkpoints;
  }

  async function startComfyLocal(dirInput) {
    const cfg = imageSettings();
    const dir = path.resolve(String(dirInput || cfg.comfy.dir || ''));
    within: {
      if (!dir || dir === path.resolve('.')) throw new Error(i18n.t('img.error.comfyDir'));
      const candidates = [path.join(dir, 'main.py'), path.join(dir, 'ComfyUI', 'main.py')];
      const main = candidates.find((file) => fs.existsSync(file));
      if (!main) throw new Error(i18n.t('img.error.comfyDir'));
      if (state.startedComfy && !state.startedComfy.killed) {
        const value = await refreshComfy(imageSettings().comfy.url);
        if (value.online) return value;
      }
      const python = findPython(dir, main);
      if (!python) throw new Error(i18n.t('img.error.comfyPython'));
      const port = await server.freePort(10188, '127.0.0.1');
      const output = path.join(cfg.paths.imagesDir, 'comfy');
      await fsp.mkdir(output, { recursive: true });
      const child = spawn(python, [
        main, '--listen', '127.0.0.1', '--port', String(port), '--output-directory', output,
      ], {
        cwd: path.dirname(main),
        env: process.env,
        stdio: ['ignore', 'pipe', 'pipe'],
        windowsHide: true,
      });
      const logs = [];
      for (const stream of [child.stdout, child.stderr]) {
        if (!stream) continue;
        stream.setEncoding('utf8');
        stream.on('data', (chunk) => {
          for (const line of chunk.split(/\r?\n/)) {
            if (line.trim()) logs.push(line.trim().slice(0, 300));
            if (logs.length > 120) logs.shift();
          }
        });
      }
      child.once('error', () => { /* waitHttp meldet den Fehler */ });
      state.startedComfy = child;
      state.comfy = { ...state.comfy, url: 'http://127.0.0.1:' + port, dir, online: false, checkpoints: [] };
      try {
        await waitHttp('http://127.0.0.1:' + port + '/system_stats', 180000, () => state.startedComfy === child);
      } catch (error) {
        try { child.kill('SIGKILL'); } catch { /* ignore */ }
        state.startedComfy = null;
        throw new Error(i18n.t('img.error.comfyLoad', {
          message: error.message + (logs.length ? ' - ' + logs.slice(-4).join(' | ') : ''),
        }));
      }
      await saveImageSettings({ comfy: { url: 'http://127.0.0.1:' + port, dir } });
      return refreshComfy('http://127.0.0.1:' + port);
    }
  }

  async function stopEngine() {
    const child = state.engine.child;
    state.engine.child = null;
    state.engine.state = 'stopped';
    if (child && !child.killed) {
      try { child.kill('SIGTERM'); } catch { /* ignore */ }
      await new Promise((resolve) => {
        let done = false;
        const finish = () => { if (!done) { done = true; clearTimeout(timer); resolve(); } };
        const timer = setTimeout(() => {
          try { child.kill('SIGKILL'); } catch { /* ignore */ }
          finish();
        }, 3000);
        child.once('exit', finish);
      });
    }
    if (state.startedComfy && !state.startedComfy.killed) {
      try { state.startedComfy.kill('SIGTERM'); } catch { /* ignore */ }
      const comfy = state.startedComfy;
      state.startedComfy = null;
      setTimeout(() => { try { if (!comfy.killed) comfy.kill('SIGKILL'); } catch { /* ignore */ } }, 3000).unref?.();
    }
    state.engine = {
      state: 'stopped', engineId: null, modelId: null, modelName: null, port: null, url: null,
      error: null, logs: [], startedAt: null, child: null,
    };
    comfyCache = { at: 0, url: '', value: null };
  }

  async function startSd(modelId, hw) {
    const cfg = imageSettings();
    const entry = logic.model(modelId);
    const installed = await dl.listInstalledEngines(cfg.paths.backendsDir);
    const manifest = installed.find((item) => item.id === 'sd-cpp');
    if (!manifest) throw new Error(i18n.t('img.error.engineMissing', { id: 'stable-diffusion.cpp' }));
    if (!(await dl.isModelInstalled(modelId, cfg.paths.modelsDir))) {
      throw new Error(i18n.t('img.error.modelMissing', { id: entry.name }));
    }
    const fit = logic.evaluateModelFit(modelId, hw, state.freeDiskGB);
    if (fit.verdict === 'too-big') {
      throw new Error(i18n.t('img.error.modelTooBig', { id: entry.name }));
    }
    const port = await server.freePort(10120, '127.0.0.1');
    const args = logic.sdServerModelArgs(modelId, path.join(cfg.paths.modelsDir, modelId));
    args.push('--listen-ip', '127.0.0.1', '--listen-port', String(port));
    args.push('--threads', String(Math.max(1, (os.cpus() || []).length - 1)));
    if (fit.offload) args.push('--offload-to-cpu');
    if (fit.verdict === 'ram') args.push('--vae-on-cpu');

    const child = spawn(manifest.serverPath, args, {
      cwd: path.dirname(manifest.serverPath),
      env: engineEnv(manifest.serverPath),
      stdio: ['ignore', 'pipe', 'pipe'],
      windowsHide: true,
    });
    state.engine = {
      state: 'loading', engineId: 'sd-cpp', modelId, modelName: entry.name,
      port, url: 'http://127.0.0.1:' + port, error: null, logs: [], startedAt: Date.now(), child,
      phase: 'start',
    };
    attachLogs(child);
    child.once('error', (error) => {
      if (state.engine.child !== child) return;
      state.engine.child = null;
      state.engine.state = 'error';
      state.engine.error = error.message;
    });
    child.once('exit', (code, signal) => {
      if (state.engine.child !== child) return;
      state.engine.child = null;
      if (state.engine.state === 'loading' || state.engine.state === 'running') {
        state.engine.state = 'error';
        state.engine.error = i18n.t('img.error.engineExit', { code: code == null ? signal : code });
      }
    });
    try {
      await waitHttp(state.engine.url + '/sdapi/v1/options', 15 * 60 * 1000, () => state.engine.child === child);
      if (state.engine.child === child && state.engine.state === 'loading') {
        state.engine.state = 'running';
        state.engine.phase = 'ready';
      }
      await saveImageSettings({
        engineId: 'sd-cpp',
        modelId,
        workflowId: logic.recommendedWorkflow(modelId, hw),
      });
    } catch (error) {
      if (state.engine.child === child) {
        const tail = state.engine.logs.slice(-8).join(' | ');
        state.engine.state = 'error';
        state.engine.error = error.message + (tail ? ' - ' + tail : '');
        state.engine.child = null;
        try { child.kill('SIGKILL'); } catch { /* ignore */ }
      }
    }
  }

  async function loadModel(modelId) {
    const id = String(modelId || '').trim();
    if (!id) throw new Error(i18n.t('img.error.modelUnknown', { id }));
    if (state.job && state.job.state === 'running') throw new Error(i18n.t('img.error.busy'));
    if (state.engine.state === 'loading') throw new Error(i18n.t('img.error.engineBusy'));
    await stopEngine();
    const cfg = imageSettings();
    const hw = await scanHardware();
    state.freeDiskGB = await dl.diskFreeGB(cfg.paths.imagesDir);
    await saveImageSettings({});

    if (id.startsWith('ckpt:')) {
      const name = id.slice(5).trim();
      if (!name) throw new Error(i18n.t('img.error.comfyCheckpoint', { name: id }));
      const ping = await refreshComfy(cfg.comfy.url);
      if (!ping.online) throw new Error(i18n.t('img.error.comfyOffline'));
      if (ping.checkpoints.length && !ping.checkpoints.includes(name)) {
        throw new Error(i18n.t('img.error.comfyCheckpoint', { name }));
      }
      state.engine = {
        state: 'running', engineId: 'comfyui', modelId: 'ckpt:' + name, modelName: name,
        port: null, url: ping.url, error: null, logs: [], startedAt: Date.now(), child: null,
      };
      await saveImageSettings({ engineId: 'comfyui', modelId: 'ckpt:' + name, workflowId: null });
      return { starting: false, engineId: 'comfyui', modelId: 'ckpt:' + name };
    }

    const entry = logic.model(id);
    if (!entry) throw new Error(i18n.t('img.error.modelUnknown', { id }));
    if (entry.engine === 'tela') {
      const installed = await dl.listInstalledEngines(cfg.paths.backendsDir);
      const manifest = installed.find((item) => item.id === 'tela');
      if (!manifest) throw new Error(i18n.t('img.error.engineMissing', { id: 'tela' }));
      const dir = path.join(cfg.paths.modelsDir, id);
      let stat = null;
      try { stat = await fsp.stat(dir); } catch { stat = null; }
      if (!stat || !stat.isDirectory()) throw new Error(i18n.t('img.error.modelMissing', { id: entry.name }));
      state.engine = {
        state: 'running', engineId: 'tela', modelId: id, modelName: entry.name,
        port: null, url: null, error: null, logs: [], startedAt: Date.now(), child: null, phase: 'ready',
      };
      await saveImageSettings({ engineId: 'tela', modelId: id, workflowId: logic.recommendedWorkflow(id, hw) });
      return { starting: false, engineId: 'tela', modelId: id };
    }
    if (entry.engine === 'ncnn-h3') {
      const installed = await dl.listInstalledEngines(cfg.paths.backendsDir);
      const manifest = installed.find((item) => item.id === 'ncnn-h3');
      if (!manifest) throw new Error(i18n.t('img.error.engineMissing', { id: entry.engine }));
      let stat = null;
      try { stat = await fsp.stat(path.join(cfg.paths.modelsDir, id, 'h3image')); } catch { stat = null; }
      if (!stat || !stat.isDirectory()) throw new Error(i18n.t('img.error.modelMissing', { id: entry.name }));
      state.engine = {
        state: 'running', engineId: 'ncnn-h3', modelId: id, modelName: entry.name,
        port: null, url: null, error: null, logs: [], startedAt: Date.now(), child: null,
      };
      await saveImageSettings({ engineId: 'ncnn-h3', modelId: id, workflowId: logic.recommendedWorkflow(id, hw) });
      return { starting: false, engineId: 'ncnn-h3', modelId: id };
    }
    if (entry.engine !== 'sd-cpp') throw new Error(i18n.t('img.error.modelUnknown', { id }));

    state.engine = {
      state: 'loading', engineId: 'sd-cpp', modelId: id, modelName: entry.name,
      port: null, url: null, error: null, logs: [], startedAt: Date.now(), child: null,
    };
    await saveImageSettings({ engineId: 'sd-cpp', modelId: id });
    startSd(id, hw).catch((error) => {
      if (state.engine.state !== 'stopped') {
        state.engine.state = 'error';
        state.engine.error = error.message;
      }
    });
    return { starting: true, engineId: 'sd-cpp', modelId: id };
  }

  async function unload() {
    await stopEngine();
    await saveImageSettings({ engineId: null, modelId: null, workflowId: null });
    return { unloaded: true };
  }

  function normalizeComfyParams(raw) {
    const src = raw && typeof raw === 'object' ? raw : {};
    const ccfg = logic.engine('comfyui') || {};
    const steps = Math.round(logic.clampNumber(src.steps, 1, 100, 20));
    const cfg = Math.round(logic.clampNumber(src.cfg, 0, 30, 7) * 100) / 100;
    const width = logic.snapSize(src.width, 1024);
    const height = logic.snapSize(src.height, 1024);
    const seedRaw = Number(src.seed);
    const seed = Number.isInteger(seedRaw) && seedRaw >= 0 ? seedRaw : -1;
    return {
      steps, cfg, width, height, seed,
      batch: Math.round(logic.clampNumber(src.batch, 1, 4, 1)),
      sampler: (ccfg.samplers || []).includes(String(src.sampler)) ? String(src.sampler) : 'euler',
      scheduler: (ccfg.schedulers || []).includes(String(src.scheduler)) ? String(src.scheduler) : 'normal',
      negative: String(src.negative || ''),
    };
  }

  async function generate(payload = {}) {
    if (state.job && state.job.state === 'running') throw new Error(i18n.t('img.error.busy'));
    const engineState = state.engine;
    if (engineState.state !== 'running' || !engineState.modelId) {
      throw new Error(i18n.t('img.error.notReady'));
    }
    const prompt = String(payload.prompt || '').trim();
    if (!prompt) throw new Error(i18n.t('img.error.promptEmpty'));
    if (prompt.length > 4000) throw new Error(i18n.t('img.error.promptLong'));
    const cfg = imageSettings();
    const raw = payload.params && typeof payload.params === 'object' ? payload.params : {};
    const merged = { ...cfg.params, ...raw };
    if (payload.negative_prompt != null) merged.negative = payload.negative_prompt;

    let params;
    if (engineState.engineId === 'comfyui') {
      params = normalizeComfyParams(merged);
      if (params.seed < 0) params.seed = crypto.randomInt(1, 2147483646);
    } else {
      params = logic.normalizeParams(engineState.modelId, merged);
      if (params.seed === -1) params.seed = crypto.randomInt(1, 2147483646);
      if (engineState.engineId === 'ncnn-h3') {
        params.ramBudget = toBudget(raw.ramBudget);
        params.vramBudget = toBudget(raw.vramBudget);
        params.roughMode = raw.roughMode == null ? null : String(raw.roughMode);
        params.gpuId = raw.gpuId == null ? null : String(raw.gpuId);
      }
    }

    const job = {
      id: 'img-' + Date.now().toString(36) + '-' + randomToken(3),
      state: 'running',
      phase: 'queued',
      percent: 0,
      step: null,
      total: null,
      index: null,
      count: params.batch || 1,
      engineId: engineState.engineId,
      modelId: engineState.modelId,
      modelName: engineState.modelName,
      prompt,
      params,
      files: [],
      error: null,
      cancelRequested: false,
      child: null,
      abort: null,
      startedAt: Date.now(),
      finishedAt: null,
    };
    jobs.set(job.id, job);
    state.job = job;
    while (jobs.size > MAX_JOBS) {
      const oldest = jobs.keys().next().value;
      if (oldest === job.id) break;
      jobs.delete(oldest);
    }
    runJob(job).catch((error) => {
      job.state = job.cancelRequested ? 'cancelled' : 'error';
      job.error = error.message;
      job.finishedAt = Date.now();
    });
    return { jobId: job.id };
  }

  function pushEngineLog(line) {
    const text = String(line || '').trim();
    if (!text) return;
    state.engine.logs.push(text.slice(0, 500));
    if (state.engine.logs.length > MAX_LOG_LINES) {
      state.engine.logs.splice(0, state.engine.logs.length - MAX_LOG_LINES);
    }
  }

  function attachLogs(child) {
    for (const stream of [child.stdout, child.stderr]) {
      if (!stream) continue;
      stream.setEncoding('utf8');
      stream.on('data', (chunk) => {
        for (const line of String(chunk).split(/\r?\n/)) pushEngineLog(line);
      });
    }
  }

  function engineEnv(binary) {
    const dir = path.dirname(binary);
    const env = { ...process.env };
    if (process.platform === 'win32') env.PATH = dir + ';' + (env.PATH || '');
    else if (process.platform === 'darwin') env.DYLD_LIBRARY_PATH = dir + ':' + (env.DYLD_LIBRARY_PATH || '');
    else env.LD_LIBRARY_PATH = dir + ':' + (env.LD_LIBRARY_PATH || '');
    return env;
  }

  async function waitHttp(link, timeoutMs, alive) {
    const started = Date.now();
    let lastError = null;
    while (Date.now() - started < timeoutMs) {
      if (alive && !alive()) throw new Error(i18n.t('img.error.aborted'));
      try {
        const answer = await fetch(link, { signal: AbortSignal.timeout(2500) });
        if (answer.ok) return true;
        lastError = new Error('HTTP ' + answer.status);
      } catch (error) {
        lastError = error;
      }
      await sleep(800);
    }
    throw new Error(i18n.t('img.error.timeout') + (lastError ? ' (' + lastError.message + ')' : ''));
  }

  function toBudget(value) {
    const number = Number(value);
    return Number.isFinite(number) && number > 0 ? Math.round(number) : null;
  }

  async function refreshGalleryVersion() {
    const gallery = await dl.galleryList(imageSettings().paths.imagesDir, 24);
    state.galleryVersion = dl.galleryVersion(gallery);
    return gallery;
  }

  async function runJob(job) {
    try {
      if (job.engineId === 'sd-cpp') await runSdJob(job);
      else if (job.engineId === 'ncnn-h3') await runNcnnJob(job);
      else if (job.engineId === 'tela') await runTelaJob(job);
       else if (job.engineId === 'comfyui') await runComfyJob(job);
      else throw new Error('Unbekannte Engine: ' + job.engineId);
      if (job.cancelRequested) {
        job.state = 'cancelled';
        job.error = i18n.t('img.error.aborted');
      } else {
        job.state = 'done';
        job.phase = 'done';
        job.percent = 100;
      }
    } catch (error) {
      if (job.cancelRequested) {
        job.state = 'cancelled';
        job.error = i18n.t('img.error.aborted');
      } else {
        job.state = 'error';
        job.error = error.message || String(error);
      }
    } finally {
      job.finishedAt = Date.now();
      job.child = null;
      job.abort = null;
    }
  }

  async function runSdJob(job) {
    const base = state.engine.url;
    if (!base) throw new Error(i18n.t('img.error.notReady'));
    const cfg = imageSettings();
    const controller = new AbortController();
    job.abort = controller;
    job.phase = 'loading';
    const body = logic.sdApiBody(job.modelId, job.params, job.prompt);
    job.seed = body.seed;
    let polling = true;

    const loop = (async () => {
      while (polling) {
        try {
          const progress = await httpJson(
            base + '/sdapi/v1/progress?skip_current_image=true',
            { timeoutMs: 2500 },
          );
          if (progress && Number.isFinite(Number(progress.progress))) {
            const percent = Math.max(0, Math.min(100, Math.round(Number(progress.progress) * 100)));
            if (percent > job.percent) job.percent = percent;
          }
          const st = progress && progress.state;
          if (st && Number(st.sampling_steps) > 0) {
            job.phase = 'sampling';
            job.step = Number(st.sampling_step) || 0;
            job.total = Number(st.sampling_steps) || 0;
          } else if (job.percent <= 3) {
            job.phase = 'loading';
          }
        } catch {
          /* Progress ist optional, Sampling blockiert den Server oft. */
        }
        await sleep(900);
      }
    })();

    try {
      const answer = await httpJson(base + '/sdapi/v1/txt2img', {
        method: 'POST',
        body,
        timeoutMs: 30 * 60 * 1000,
        signal: controller.signal,
      });
      polling = false;
      await loop.catch(() => {});
      if (job.cancelRequested) throw new Error(i18n.t('img.error.aborted'));
      const images = Array.isArray(answer.images)
        ? answer.images
        : (answer.images ? [answer.images] : []);
      if (!images.length) throw new Error(i18n.t('img.error.emptyResponse'));
      let info = answer.info;
      if (typeof info === 'string') {
        try { info = JSON.parse(info); } catch { info = null; }
      }
      if (!info || typeof info !== 'object') info = null;
      const allSeeds = info && Array.isArray(info.all_seeds) ? info.all_seeds : [];
      job.phase = 'saving';
      job.percent = 99;
      job.count = images.length;
      for (let index = 0; index < images.length; index += 1) {
        job.index = index + 1;
        const raw = String(images[index] || '').replace(/^data:[^;]+;base64,/i, '');
        const buffer = Buffer.from(raw, 'base64');
        if (!buffer.length) continue;
        const seed = allSeeds[index] != null
          ? Number(allSeeds[index])
          : (job.seed >= 0 ? job.seed + index : job.seed);
        const saved = await dl.saveImage({
          imagesDir: cfg.paths.imagesDir,
          buffer,
          meta: {
            engineId: 'sd-cpp',
            modelId: job.modelId,
            modelName: job.modelName,
            prompt: job.prompt,
            negative: job.params.negative || '',
            params: job.params,
            seed,
            steps: job.params.steps,
            cfg: job.params.cfg,
            sampler: job.params.sampler,
            scheduler: job.params.scheduler,
            width: job.params.width,
            height: job.params.height,
            elapsedMs: Date.now() - job.startedAt,
          },
        });
        job.files.push(saved);
        await refreshGalleryVersion();
      }
      job.percent = 100;
    } finally {
      polling = false;
    }
  }

  async function runNcnnJob(job) {
    const cfg = imageSettings();
    const installed = await dl.listInstalledEngines(cfg.paths.backendsDir);
    const manifest = installed.find((item) => item.id === 'ncnn-h3');
    if (!manifest) throw new Error(i18n.t('img.error.engineMissing', { id: 'ncnn-h3' }));
    const modelDir = path.join(cfg.paths.modelsDir, job.modelId, 'h3image');
    const count = Math.max(1, Number(job.params.batch) || 1);
    job.count = count            ;

    for (let index = 0; index < count; index += 1) {
      if (job.cancelRequested) throw new Error(i18n.t('img.error.aborted'));
      job.phase = 'ncnn';
      job.index = index + 1;
      job.percent = Math.round((index / count) * 100);
      const seed = job.params.seed >= 0 ? job.params.seed + index : crypto.randomInt(1, 2147483646);
      const out = path.join(os.tmpdir(), 'mh-' + job.id + '-' + index + '.png');
      const args = logic.ncnnArgs(job.modelId, modelDir, { ...job.params, prompt: job.prompt, seed }, out);
      await new Promise((resolve, reject) => {
        const child = spawn(manifest.serverPath, args, {
          cwd: path.dirname(manifest.serverPath),
          env: engineEnv(manifest.serverPath),
          stdio: ['ignore', 'ignore', 'pipe'],
          windowsHide: true,
        });
        job.child = child;
        let tail = '';
        const timer = setTimeout(() => {
          try { child.kill('SIGKILL'); } catch { /* ignore */ }
          reject(new Error(i18n.t('img.error.timeout')));
        }, 120 * 60 * 1000);
        child.stderr.on('data', (chunk) => {
          tail = (tail + chunk.toString()).slice(-4000);
        });
        child.once('error', (error) => {
          clearTimeout(timer);
          job.child = null;
          reject(error);
        });
        child.once('exit', (status) => {
          clearTimeout(timer);
          job.child = null;
          if (job.cancelRequested) { resolve(-1); return; }
          if (status === 0) resolve(0);
          else reject(new Error((tail || ('ncnn beendet mit Code ' + status)).slice(-800)));
        });
      });
      if (job.cancelRequested) throw new Error(i18n.t('img.error.aborted'));
      let buffer = null;
      try { buffer = await fsp.readFile(out); } catch { buffer = null; }
      await fsp.rm(out, { force: true }).catch(() => {});
      if (!buffer || !buffer.length) throw new Error(i18n.t('img.error.emptyResponse'));
      const saved = await dl.saveImage({
        imagesDir: cfg.paths.imagesDir,
        buffer,
        meta: {
          engineId: 'ncnn-h3',
          modelId: job.modelId,
          modelName: job.modelName,
          prompt: job.prompt,
          negative: '',
          params: job.params,
          seed,
          steps: job.params.steps,
          cfg: 1,
          sampler: 'pdd',
          scheduler: 'default',
          width: job.params.width,
          height: job.params.height,
          elapsedMs: Date.now() - job.startedAt,
        },
      });
      job.files.push(saved);
      await refreshGalleryVersion();
      job.percent = Math.round(((index + 1) / count) * 100);
    }
  }

  async function runTelaJob(job) {
    const cfg = imageSettings();
    const installed = await dl.listInstalledEngines(cfg.paths.backendsDir);
    const manifest = installed.find((item) => item.id === 'tela');
    if (!manifest) throw new Error(i18n.t('img.error.engineMissing', { id: 'tela' }));
    const modelDir = path.join(cfg.paths.modelsDir, job.modelId);
    job.count = 1;
    if (job.cancelRequested) throw new Error(i18n.t('img.error.aborted'));
    job.phase = 'tela';
    job.percent = 2;
    const out = path.join(os.tmpdir(), 'mh-' + job.id + '.mp4');
    const args = logic.telaArgs(job.modelId, modelDir, job.params, out);
    await new Promise((resolve, reject) => {
      const child = spawn(manifest.serverPath, args, {
        cwd: path.dirname(manifest.serverPath),
        env: engineEnv(manifest.serverPath),
        stdio: ['ignore', 'ignore', 'pipe'],
        windowsHide: true,
      });
      job.child = child;
      let tail = '';
      const timer = setTimeout(() => {
        try { child.kill('SIGKILL'); } catch { /* ignore */ }
        reject(new Error(i18n.t('img.error.timeout')));
      }, 120 * 60 * 1000);
      child.stderr.on('data', (chunk) => {
        tail = (tail + chunk.toString()).slice(-4000);
      });
      child.once('error', (error) => {
        clearTimeout(timer);
        job.child = null;
        reject(error);
      });
      child.once('exit', (status) => {
        clearTimeout(timer);
        job.child = null;
        if (job.cancelRequested) { resolve(-1); return; }
        if (status === 0) resolve(0);
        else reject(new Error((tail || ('tela beendet mit Code ' + status)).slice(-800)));
      });
    });
    if (job.cancelRequested) throw new Error(i18n.t('img.error.aborted'));
    let buffer = null;
    try { buffer = await fsp.readFile(out); } catch { buffer = null; }
    await fsp.rm(out, { force: true }).catch(() => {});
    if (!buffer || !buffer.length) throw new Error(i18n.t('img.error.emptyResponse'));
    const saved = await dl.saveMedia({
      imagesDir: cfg.paths.imagesDir,
      buffer,
      ext: '.mp4',
      meta: {
        engineId: 'tela',
        modelId: job.modelId,
        modelName: job.modelName,
        prompt: job.prompt,
        negative: '',
        params: job.params,
        seed: job.params.seed,
        steps: job.params.steps,
        cfg: job.params.cfg,
        sampler: 'euler',
        scheduler: 'discrete',
        width: job.params.width,
        height: job.params.height,
        frames: job.params.frames || 73,
        audio: job.params.audio || 'generate',
        kind: 'video',
        elapsedMs: Date.now() - job.startedAt,
      },
    });
    job.files.push(saved);
    await refreshGalleryVersion();
    job.percent = 100;
  }

  function collectComfyImages(entry) {
    const out = [];
    const outputs = (entry && entry.outputs) || {};
    for (const node of Object.values(outputs)) {
      if (!node || !Array.isArray(node.images)) continue;
      for (const image of node.images) {
        if (!image || !image.filename) continue;
        out.push({
          filename: String(image.filename),
          subfolder: String(image.subfolder || ''),
          type: String(image.type || 'output'),
        });
      }
    }
    return out;
  }

  async function runComfyJob(job) {
    const cfg = imageSettings();
    const base = state.engine.url || cfg.comfy.url;
    if (!base) throw new Error(i18n.t('img.error.notReady'));
    const checkpoint = job.modelId.startsWith('ckpt:') ? job.modelId.slice(5) : job.modelId;
    const graph = logic.comfyGraph(checkpoint, job.params, job.prompt, job.params.seed);
    const controller = new AbortController();
    job.abort = controller;
    job.phase = 'comfy';
    job.percent = 5;
    const submitted = await httpJson(base + '/prompt', {
      method: 'POST',
      body: { prompt: graph, client_id: job.id },
      timeoutMs: 15000,
      signal: controller.signal,
    });
    if (submitted && submitted.node_errors && Object.keys(submitted.node_errors).length) {
      throw new Error(i18n.t('img.error.comfyNodes', {
        detail: JSON.stringify(submitted.node_errors).slice(0, 300),
      }));
    }
    const promptId = submitted && submitted.prompt_id;
    if (!promptId) throw new Error(i18n.t('img.error.comfyNoPrompt'));
    job.percent = 15;
    const started = Date.now();
    let entry = null;
    while (Date.now() - started < 30 * 60 * 1000) {
      if (job.cancelRequested) {
        await httpJson(base + '/interrupt', { method: 'POST', timeoutMs: 3000 }).catch(() => {});
        await httpJson(base + '/queue', { method: 'POST', body: { clear: true }, timeoutMs: 3000 }).catch(() => {});
        throw new Error(i18n.t('img.error.aborted'));
      }
      try {
        const history = await httpJson(base + '/history/' + encodeURIComponent(promptId), { timeoutMs: 5000 });
        entry = history && history[promptId] ? history[promptId] : null;
      } catch {
        entry = null;
      }
      if (entry) break;
      job.percent = Math.min(90, 15 + Math.round((Date.now() - started) / 3000));
      await sleep(1500);
    }
    if (!entry) throw new Error(i18n.t('img.error.timeout'));
    const images = collectComfyImages(entry);
    if (!images.length) throw new Error(i18n.t('img.error.comfyNoImage'));
    job.phase = 'saving';
    job.count = images.length;
    for (let index = 0; index < images.length; index += 1) {
      if (job.cancelRequested) throw new Error(i18n.t('img.error.aborted'));
      job.index = index + 1;
      const image = images[index];
      const link = base + '/view?filename=' + encodeURIComponent(image.filename)
        + '&subfolder=' + encodeURIComponent(image.subfolder)
        + '&type=' + encodeURIComponent(image.type);
      const { buffer } = await httpBuffer(link, { timeoutMs: 60000 });
      if (!buffer.length) continue;
      const saved = await dl.saveImage({
        imagesDir: cfg.paths.imagesDir,
        buffer,
        meta: {
          engineId: 'comfyui',
          modelId: job.modelId,
          modelName: job.modelName,
          prompt: job.prompt,
          negative: job.params.negative || '',
          params: job.params,
          seed: job.params.seed,
          steps: job.params.steps,
          cfg: job.params.cfg,
          sampler: job.params.sampler,
          scheduler: job.params.scheduler,
          width: job.params.width,
          height: job.params.height,
          elapsedMs: Date.now() - job.startedAt,
        },
      });
      job.files.push(saved);
      await refreshGalleryVersion();
      job.percent = Math.round(((index + 1) / images.length) * 100);
    }
    job.percent = 100;
  }

  function jobStatus(jobId) {
    return publicJob(jobs.get(String(jobId || '')) || null);
  }

  async function cancelJob(jobId) {
    const job = jobs.get(String(jobId || ''));
    if (!job) throw new Error(i18n.t('img.error.jobGone'));
    if (job.state !== 'running') return { cancelled: false, state: job.state };
    job.cancelRequested = true;
    try { job.abort?.abort(); } catch { /* ignore */ }
    if (job.child) {
      try { job.child.kill('SIGTERM'); } catch { /* ignore */ }
    }
    if (job.engineId === 'sd-cpp' && state.engine.url) {
      httpJson(state.engine.url + '/sdapi/v1/interrupt', { method: 'POST', timeoutMs: 3000 }).catch(() => {});
    }
    if (job.engineId === 'comfyui' && state.engine.url) {
      httpJson(state.engine.url + '/interrupt', { method: 'POST', timeoutMs: 3000 }).catch(() => {});
      httpJson(state.engine.url + '/queue', { method: 'POST', body: { clear: true }, timeoutMs: 3000 }).catch(() => {});
    }
    return { cancelled: true };
  }

  function currentDownloadGuard() {
    if (state.download && state.download.state === 'running') {
      throw new Error(i18n.t('img.error.downloadRunning'));
    }
  }

  async function installEngine(engineId) {
    currentDownloadGuard();
    const def = logic.engine(engineId);
    if (!def) throw new Error(i18n.t('img.error.engineUnknown', { id: engineId }));
    if (engineId === 'comfyui') throw new Error(i18n.t('img.error.comfyNoDownload'));
    const cfg = imageSettings();
    const installed = await dl.listInstalledEngines(cfg.paths.backendsDir);
    if (installed.some((item) => item.id === engineId)) {
      return { alreadyInstalled: true, engineId };
    }
    const entry = {
      kind: 'engine',
      engineId,
      file: def.name,
      phase: 'download',
      state: 'running',
      percent: 0,
      received: 0,
      total: null,
      startedAt: Date.now(),
      controller: new AbortController(),
    };
    state.download = entry;
    notifyDownload();
    (async () => {
      try {
        await dl.installEngine({
          engineId,
          backendsDir: cfg.paths.backendsDir,
          signal: entry.controller.signal,
          onProgress: (progress) => {
            Object.assign(entry, progress);
            notifyDownload();
          },
        });
        entry.state = 'done';
        entry.phase = 'done';
        entry.percent = 100;
        notifyDownload(true);
      } catch (error) {
        entry.state = entry.controller.signal.aborted ? 'cancelled' : 'error';
        entry.error = error.message;
        notifyDownload(true);
      }
    })();
    return { started: true, engineId };
  }

  async function removeEngine(engineId) {
    if (state.engine.engineId === engineId) {
      throw new Error(i18n.t('img.error.engineInUse'));
    }
    if (state.download && state.download.state === 'running'
      && state.download.kind === 'engine' && state.download.engineId === engineId) {
      throw new Error(i18n.t('img.error.downloadRunning'));
    }
    const cfg = imageSettings();
    return dl.removeEngine(cfg.paths.backendsDir, engineId);
  }

  async function downloadModel(modelId) {
    currentDownloadGuard();
    const entryModel = logic.model(modelId);
    if (!entryModel) throw new Error(i18n.t('img.error.modelUnknown', { id: modelId }));
    if (entryModel.engine === 'comfyui') throw new Error(i18n.t('img.error.comfyNoDownload'));
    const cfg = imageSettings();
    if (await dl.isModelInstalled(modelId, cfg.paths.modelsDir)) {
      return { alreadyInstalled: true, modelId };
    }
    const entry = {
      kind: 'model',
      modelId,
      file: entryModel.name,
      phase: 'download',
      state: 'running',
      percent: 0,
      received: 0,
      total: null,
      filesDone: 0,
      filesTotal: entryModel.components.length,
      startedAt: Date.now(),
      controller: new AbortController(),
    };
    state.download = entry;
    notifyDownload();
    (async () => {
      try {
        await dl.downloadModel({
          modelId,
          modelsDir: cfg.paths.modelsDir,
          signal: entry.controller.signal,
          onProgress: (progress) => {
            Object.assign(entry, progress, { kind: 'model', modelId });
            notifyDownload();
          },
        });
        entry.state = 'done';
        entry.phase = 'done';
        entry.percent = 100;
        notifyDownload(true);
      } catch (error) {
        entry.state = entry.controller.signal.aborted ? 'cancelled' : 'error';
        entry.error = error.message;
        notifyDownload(true);
      }
    })();
    return { started: true, modelId };
  }

  async function deleteModel(modelId) {
    if (state.engine.modelId === modelId) throw new Error(i18n.t('img.error.modelLoaded'));
    if (state.download && state.download.state === 'running'
      && state.download.kind === 'model' && state.download.modelId === modelId) {
      throw new Error(i18n.t('img.error.downloadRunning'));
    }
    const cfg = imageSettings();
    return dl.deleteModelFiles(modelId, cfg.paths.modelsDir);
  }

  function cancelDownload() {
    const entry = state.download;
    if (!entry || entry.state !== 'running') return { cancelled: false };
    try { entry.controller.abort(); } catch { /* ignore */ }
    entry.state = 'cancelled';
    notifyDownload(true);
    return { cancelled: true };
  }

  async function gallery() {
    const images = await refreshGalleryVersion();
    return { images, version: state.galleryVersion };
  }

  async function thumb(id) {
    return dl.imageData(imageSettings().paths.imagesDir, id, nativeImage, 420);
  }

  async function full(id) {
    return dl.imageFull(imageSettings().paths.imagesDir, id);
  }

  async function deleteImage(id) {
    const result = await dl.deleteImage(imageSettings().paths.imagesDir, id);
    await refreshGalleryVersion();
    return result;
  }

  async function revealImage(id) {
    return dl.imagePath(imageSettings().paths.imagesDir, id);
  }

  async function saveImageOptions(patch = {}) {
    const allowed = {};
    if (typeof patch.adultConfirmed === 'boolean') allowed.adultConfirmed = patch.adultConfirmed;
    if (patch.params && typeof patch.params === 'object') allowed.params = patch.params;
    if (patch.comfy && typeof patch.comfy === 'object') {
      allowed.comfy = {};
      if (patch.comfy.url != null) allowed.comfy.url = String(patch.comfy.url);
      if (patch.comfy.dir != null) allowed.comfy.dir = String(patch.comfy.dir);
    }
    if (patch.paths && typeof patch.paths === 'object') {
      allowed.paths = {};
      for (const key of ['modelsDir', 'backendsDir', 'imagesDir']) {
        if (patch.paths[key] != null) allowed.paths[key] = String(patch.paths[key]);
      }
    }
    return saveImageSettings(allowed);
  }

  function stop() {
    try { state.job?.abort?.abort(); } catch { /* ignore */ }
    try { state.job?.child?.kill('SIGKILL'); } catch { /* ignore */ }
    try { state.engine.child?.kill('SIGKILL'); } catch { /* ignore */ }
    try { state.startedComfy?.kill('SIGKILL'); } catch { /* ignore */ }
    state.engine.state = 'stopped';
    state.engine.child = null;
    state.startedComfy = null;
    state.job = null;
    return true;
  }

  return {
    catalog,
    status,
    loadModel,
    unload,
    generate,
    jobStatus,
    cancelJob,
    installEngine,
    removeEngine,
    downloadModel,
    deleteModel,
    cancelDownload,
    gallery,
    thumb,
    full,
    deleteImage,
    revealImage,
    saveSettings: saveImageOptions,
    checkComfy,
    comfyCheckpoints: comfyCheckpointsList,
    startComfy: startComfyLocal,
    stop,
    paths: () => imageSettings().paths,
  };
}

module.exports = { createImageService };


