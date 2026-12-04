"use strict";
/*
 * image-logic.js - reine Logik fuer den Bilder-Tab.
 * Keine Netzwerk-, Datei- oder Electron-Aufrufe.
 */

const path = require('path');
const { ENGINES, CONTENT, ENGINE_IDS } = require('./image-data');
const { MODELS } = require('./image-models');

const ENGINE_MAP = new Map(ENGINES.map((entry) => [entry.id, entry]));
const MODEL_MAP = new Map(MODELS.map((entry) => [entry.id, entry]));

function engine(id) {
  return ENGINE_MAP.get(String(id || '')) || null;
}

function model(id) {
  return MODEL_MAP.get(String(id || '')) || null;
}

function engineSupports(modelId) {
  const entry = model(modelId);
  if (!entry) return {};
  const parent = ENGINE_MAP.get(entry.engine);
  return (parent && parent.supports) || {};
}

function primaryGpu(hw) {
  const list = ((hw && hw.gpus) || []).filter((gpu) => gpu && Number(gpu.vramGB) > 0);
  list.sort((a, b) => Number(b.vramGB) - Number(a.vramGB));
  return list[0] || null;
}

function hardwareBudget(hw) {
  const gpu = primaryGpu(hw);
  const host = hw || {};
  return {
    vramGB: gpu ? Number(gpu.vramGB) || 0 : 0,
    gpu: gpu ? String(gpu.name || '') : null,
    ramGB: Number(host.totalMemGB) || 8,
    platform: host.platform || process.platform,
    arch: host.arch || process.arch,
  };
}

function clampNumber(value, min, max, fallback) {
  const number = Number(value);
  if (!Number.isFinite(number)) return fallback;
  return Math.min(max, Math.max(min, number));
}

function snapSize(value, fallback) {
  const number = clampNumber(value, 256, 2048, fallback);
  return Math.round(number / 64) * 64;
}

/**
 * Bewertet, ob ein Modell auf dieser Hardware laeuft.
 * gpu = komplett in die GPU, hybrid = Gewichte teilweise im RAM,
 * ram = CPU-Betrieb, too-big = gar nicht sinnvoll.
 */
function evaluateModelFit(modelId, hw, freeDiskGB = null) {
  const entry = typeof modelId === 'string' ? model(modelId) : (modelId || null);
  const budget = hardwareBudget(hw);
  const base = {
    diskOk: false,
    offload: true,
    needVramGB: 0,
    needRamGB: 0,
    vramGB: budget.vramGB,
    ramGB: budget.ramGB,
    freeDiskGB,
  };
  if (!entry) {
    return {
      ...base,
      verdict: 'too-big',
      labelKey: 'img.fit.tooBig',
      detailKey: 'img.fit.unknownDetail',
      vars: { ...budget, needDisk: 0 },
      canRun: false,
    };
  }
  const needVram = Number(entry.needVramGB) || 4;
  const needRam = Number(entry.needRamGB) || needVram + 4;
  let verdict;
  if (entry.engine === 'ncnn-h3') {
    if (budget.vramGB >= 1.5) verdict = 'gpu';
    else if (budget.ramGB >= needRam) verdict = 'ram';
    else if (budget.ramGB >= 4) verdict = 'hybrid';
    else verdict = 'too-big';
  } else if (budget.vramGB && budget.vramGB * 0.88 >= needVram) {
    verdict = 'gpu';
  } else if (budget.vramGB >= Math.max(3, needVram * 0.55) && budget.ramGB >= needRam) {
    verdict = 'hybrid';
  } else if (budget.ramGB >= needRam + 4) {
    verdict = 'ram';
  } else {
    verdict = 'too-big';
  }
  const keyByVerdict = {
    gpu: 'img.fit.gpu',
    hybrid: 'img.fit.hybrid',
    ram: 'img.fit.ram',
    'too-big': 'img.fit.tooBig',
  };
  const needDisk = Math.ceil(Number(entry.sizeGB) || 0) + 2;
  const diskOk = freeDiskGB == null || Number(freeDiskGB) >= needDisk;
  return {
    ...base,
    verdict,
    labelKey: keyByVerdict[verdict],
    detailKey: keyByVerdict[verdict] + 'Detail',
    vars: {
      needVram,
      needRam,
      vram: budget.vramGB,
      ram: budget.ramGB,
      gpu: budget.gpu || '',
      size: Number(entry.sizeGB) || 0,
      needDisk,
      freeDisk: freeDiskGB == null ? '' : Number(freeDiskGB),
    },
    canRun: verdict !== 'too-big' && diskOk,
    diskOk,
    offload: verdict !== 'gpu',
    needVramGB: needVram,
    needRamGB: needRam,
  };
}

function modelScore(entry, hw) {
    // Bewertung: Qualitaet, Tempo, plausibler Speicherbedarf und Fit.
    const fit = evaluateModelFit(entry, hw);
    if (!fit) return -Infinity;
    if (fit.verdict === 'too-big') return -Infinity;
    const fitBonus = fit.verdict === 'gpu' ? 30 : fit.verdict === 'hybrid' ? 12 : 0;
    const adultBonus = entry.content === CONTENT.UNCENSORED ? -2 : 0;
    return (Number(entry.quality) || 3) * 8
      + (Number(entry.speed) || 3) * 5
      - (Number(entry.sizeGB) || 0) * 0.28
      + fitBonus
      + adultBonus;
}

function recommendModels(hw, { includeUncensored = true, freeDiskGB = null } = {}) {
  const out = [];
  for (const entry of MODELS) {
    if (!includeUncensored && entry.content === CONTENT.UNCENSORED) continue;
    const fit = evaluateModelFit(entry, hw, freeDiskGB);
    if (fit.verdict === 'too-big') continue;
    out.push({ id: entry.id, content: entry.content, score: modelScore(entry, hw), fit });
  }
  out.sort((a, b) => b.score - a.score);
  return out;
}

function recommendEngine(hw) {
  const budget = hardwareBudget(hw);
  if (!budget.vramGB || budget.vramGB < 3) {
    return { primary: 'ncnn-h3', reasonKey: 'img.why.ncnnLowVram', alternatives: ['sd-cpp'] };
  }
  return { primary: 'sd-cpp', reasonKey: 'img.why.sdCppVulkan', alternatives: ['comfyui', 'ncnn-h3'] };
}

function workflowsFor(modelId) {
  const entry = model(modelId);
  if (!entry) return [];
  const cfgDefault = entry.cfg ? entry.cfg.def : 1;
  return (entry.workflows || []).map((flow) => ({
    id: flow.id,
    steps: flow.steps,
    width: flow.width,
    height: flow.height,
    cfg: flow.cfg === undefined ? cfgDefault : flow.cfg,
    sampler: flow.sampler || entry.sampler,
    scheduler: flow.scheduler || entry.scheduler,
    negative: flow.negative === undefined ? entry.negative : flow.negative,
    noteKey: flow.noteKey,
  }));
}

function recommendedWorkflow(modelId, hw) {
  const flows = workflowsFor(modelId);
  if (!flows.length) return null;
  const fit = evaluateModelFit(modelId, hw);
  if (fit.verdict === 'too-big') return null;
  const want = fit.offload ? 'fast' : 'balanced';
  return (flows.find((flow) => flow.id === want) || flows[0]).id;
}

function sizeGrid(multiple) {
  const step = multiple || 64;
  const out = [];
  for (let value = 256; value <= 2048; value += step) out.push(value);
  return out;
}

function normalizeParams(modelId, raw = {}) {
  const entry = model(modelId);
  if (!entry) throw new Error('Unbekanntes Bildmodell: ' + modelId);
  const parent = ENGINE_MAP.get(entry.engine) || {};
  const supports = parent.supports || {};
  const source = Object.assign({}, entry.defaults || {}, raw || {});
  const steps = supports.stepFixed
    ? entry.steps.def
    : Math.round(clampNumber(source.steps, entry.steps.min, entry.steps.max, entry.steps.def));
  const cfg = entry.cfg && supports.cfg
    ? Math.round(clampNumber(source.cfg, entry.cfg.min, entry.cfg.max, entry.cfg.def) * 100) / 100
    : 1;
  const width = snapSize(source.width, entry.width);
  const height = snapSize(source.height, entry.height);
  const seedRaw = Number(source.seed);
  const seed = Number.isInteger(seedRaw) && seedRaw >= -1 ? seedRaw : -1;
  const sampler = supports.sampler && (parent.samplers || []).includes(String(source.sampler))
    ? String(source.sampler)
    : entry.sampler;
  const scheduler = supports.scheduler && (parent.schedulers || []).includes(String(source.scheduler))
    ? String(source.scheduler)
    : entry.scheduler;
  const telaVideo = entry.engine === 'tela' && !!entry.video;
  const params = {
    steps,
    cfg,
    sampler,
    scheduler,
    width,
    height,
    seed,
    batch: supports.batch ? Math.round(clampNumber(source.batch, 1, 4, 1)) : 1,
    negative: supports.negative ? String(source.negative == null ? entry.negative : source.negative) : '',
  };
  if (telaVideo) {
    params.frames = Math.round(clampNumber(source.frames, 17, 362, entry.framesDef || 73));
    params.audio = source.audio === 'none' ? 'none' : 'generate';
  }
  return params;
}

function assetPattern(engineId, platform = process.platform, arch = process.arch) {
  const entry = engine(engineId);
  if (!entry || !entry.asset) return null;
  const byPlatform = entry.asset[platform];
  if (!byPlatform) return null;
  return byPlatform[arch] || null;
}

function pickEngineAsset(engineId, release, platform = process.platform, arch = process.arch) {
  const pattern = assetPattern(engineId, platform, arch);
  const assets = (release && release.assets) || [];
  if (!pattern) return null;
  const asset = assets.find((candidate) => pattern.test(String(candidate.name || '')));
  if (!asset) return null;
  const digest = String(asset.digest || '');
  return {
    name: String(asset.name),
    size: Number(asset.size) || 0,
    url: String(asset.browser_download_url || ''),
    sha256: /^sha256:[0-9a-f]{64}$/i.test(digest) ? digest.slice(7).toLowerCase() : null,
    tag: String(release.tag_name || ''),
  };
}

function componentFileName(component) {
  if (!component) return 'model.bin';
  if (component.base) return path.basename(component.base);
  const tail = String(component.path || '').split('/').pop();
  return tail || 'model.bin';
}

function componentDest(component) {
  if (!component) return 'model.bin';
  if (component.dest) return component.dest;
  if (component.prefix) return path.basename(component.base || component.path || 'model.bin');
  return path.basename(component.base || component.path || 'model.bin');
}

function componentPaths(modelId, dir) {
  const entry = model(modelId);
  const out = {};
  if (!entry || !dir) return out;
  for (const component of entry.components || []) {
    const role = component.role || 'file';
    out[role] = component.prefix
      ? path.join(dir, 'h3image')
      : path.join(dir, component.dest || path.basename(component.base || component.path || 'model.bin'));
  }
  return out;
}

function sdServerModelArgs(modelId, dir) {
  const entry = model(modelId);
  const paths = componentPaths(modelId, dir);
  if (!entry) throw new Error('Unbekanntes Bildmodell: ' + modelId);
  if (entry.family === 'sd1' || entry.family === 'sdxl') {
    if (!paths.model) throw new Error('Modellpfad fehlt: ' + modelId);
    return ['-m', paths.model];
  }
  if (entry.family === 'flux') {
    return ['--diffusion-model', paths.diffusion, '--vae', paths.vae, '--clip_l', paths.clip_l, '--t5xxl', paths.t5xxl];
  }
  if (entry.family === 'zimage' || entry.family === 'qwen') {
    return ['--diffusion-model', paths.diffusion, '--vae', paths.vae, '--llm', paths.llm];
  }
  throw new Error('Unbekannte Modellfamilie: ' + entry.family);
}

function ncnnArgs(modelId, modelDir, params, outputPath) {
  const entry = model(modelId);
  if (!entry) throw new Error('Unbekanntes Bildmodell: ' + modelId);
  const args = [
    '-m', modelDir,
    '-p', String(params.prompt || ''),
    '-o', outputPath,
    '-s', String(params.width) + ',' + String(params.height),
    '-l', String(params.steps),
    '-r', String(params.seed),
    '-b', '1',
  ];
  if (params.ramBudget != null) args.push('--ram-budget', String(params.ramBudget));
  if (params.vramBudget != null) args.push('--vram-budget', String(params.vramBudget));
  if (params.roughMode != null) args.push('--rough-mode', String(params.roughMode));
  if (params.gpuId != null) args.push('-g', String(params.gpuId));
  return args;
}

function telaArgs(modelId, modelDir, params, outputPath) {
  const entry = model(modelId);
  if (!entry) throw new Error('Unbekanntes Bildmodell: ' + modelId);
  const paths = componentPaths(modelId, modelDir);
  if (!paths.diffusion) throw new Error('Modellpfad fehlt: ' + modelId);
  const args = [
    'render',
    '--models', modelDir,
    '--checkpoint', paths.diffusion,
    '--quant', 'dit=w4a8',
    '--quant', 'vae-video-dec=int8',
    '--lora', 'none',
    '--prompt', String(params.prompt || ''),
    '--size', String(params.width) + 'x' + String(params.height),
    '--frames', String(params.frames || 73),
    '--seed', String(params.seed),
    '--audio', params.audio === 'none' ? 'none' : 'generate',
    '--preview', 'off',
    '-o', outputPath,
  ];
  if (params.negative && Number(params.cfg) > 1) args.push('--prompt-neg', String(params.negative));
  return args;
}

function sdApiBody(modelId, params, prompt) {
  const entry = model(modelId);
  const prefix = entry && entry.promptPrefix ? entry.promptPrefix : '';
  return {
    prompt: prefix + String(prompt || '').trim(),
    negative_prompt: params.negative || '',
    steps: params.steps,
    cfg_scale: params.cfg,
    width: params.width,
    height: params.height,
    seed: params.seed,
    batch_size: params.batch,
    n_iter: 1,
    sampler_name: params.sampler,
    scheduler: params.scheduler,
  };
}

const COMFY_SAMPLER_MAP = {
  euler: 'euler',
  euler_a: 'euler_ancestral',
  heun: 'heun',
  dpm2: 'dpm_2',
  'dpm++2s_a': 'dpmpp_2s_ancestral',
  'dpm++2m': 'dpmpp_2m',
  'dpm++2mv2': 'dpmpp_2mv2',
  lcm: 'lcm',
  ddim_trailing: 'ddim',
  tcd: 'euler',
  res_multistep: 'dpmpp_2m',
  res_2s: 'dpmpp_2m',
  uni_pc: 'uni_pc',
};

function comfySampler(name) {
  return COMFY_SAMPLER_MAP[name] || name || 'euler';
}

function comfyScheduler(name) {
  if (!name || name === 'discrete' || name === 'gkd' || name === 'ays') return 'normal';
  return name;
}

function comfyGraph(checkpoint, params, prompt, seedRev) {
  return {
    '1': { class_type: 'CheckpointLoaderSimple', inputs: { ckpt_name: checkpoint } },
    '2': { class_type: 'CLIPTextEncode', inputs: { text: String(prompt || ''), clip: ['1', 1] } },
    '3': { class_type: 'CLIPTextEncode', inputs: { text: String(params.negative || ''), clip: ['1', 3] } },
    '4': { class_type: 'EmptyLatentImage', inputs: { width: params.width, height: params.height, batch_size: params.batch } },
    '5': {
      class_type: 'KSampler',
      inputs: {
        seed: seedRev,
        steps: params.steps,
        cfg: params.cfg,
        sampler_name: comfySampler(params.sampler),
        scheduler: comfyScheduler(params.scheduler),
        denoise: 1,
        model: ['1', 0],
        positive: ['2', 0],
        negative: ['3', 0],
        latent_image: ['4', 0],
      },
    },
    '6': { class_type: 'VAEDecode', inputs: { samples: ['5', 0], vae: ['1', 2] } },
    '7': { class_type: 'SaveImage', inputs: { images: ['6', 0], filename_prefix: 'ModelHarbor' } },
  };
}

const IMAGE_ID_RE = /^mh-\d{8}-\d{6}-[a-z0-9]{4,8}$/i;

function isImageId(value) {
  return IMAGE_ID_RE.test(String(value || ''));
}

function pad2(value) {
  return String(value).padStart(2, '0');
}

function fileStamp(date = new Date()) {
  return String(date.getFullYear()) + pad2(date.getMonth() + 1) + pad2(date.getDate())
    + '-' + pad2(date.getHours()) + pad2(date.getMinutes()) + pad2(date.getSeconds());
}

function imageId() {
  const tail = Math.random().toString(36).slice(2, 8);
  return 'mh-' + fileStamp() + '-' + tail;
}

function formatGB(value) {
  const number = Number(value);
  if (!Number.isFinite(number)) return '';
  return (number < 10 ? number.toFixed(1) : String(Math.round(number))) + ' GB';
}

module.exports = {
  CONTENT,
  ENGINES,
  ENGINE_IDS,
  MODELS,
  engine,
  model,
  engineSupports,
  primaryGpu,
  hardwareBudget,
  clampNumber,
  snapSize,
  sizeGrid,
  evaluateModelFit,
  modelScore,
  recommendModels,
  recommendEngine,
  workflowsFor,
  recommendedWorkflow,
  normalizeParams,
  assetPattern,
  pickEngineAsset,
  componentFileName,
  componentDest,
  componentPaths,
  sdServerModelArgs,
  ncnnArgs,
  telaArgs,
  sdApiBody,
  comfySampler,
  comfyScheduler,
  comfyGraph,
  isImageId,
  fileStamp,
  imageId,
  formatGB,
};
