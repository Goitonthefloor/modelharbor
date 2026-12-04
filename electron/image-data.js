"use strict";
/*
 * image-data.js - statische Beschreibung der Bild-Engines.
 * Nur Daten. Kein Netzwerk, kein Electron, kein Prozessstart.
 */

const CONTENT = {
  STANDARD: 'standard',
  UNCENSORED: 'uncensored',
};

const SD_SAMPLERS = [
  'euler', 'euler_a', 'heun', 'dpm2', 'dpm++2s_a', 'dpm++2m', 'dpm++2mv2',
  'ipndm', 'ipndm_v', 'lcm', 'ddim_trailing', 'tcd', 'res_multistep', 'res_2s',
];

const SD_SCHEDULERS = [
  'discrete', 'karras', 'exponential', 'ays', 'gkd', 'sgm_uniform', 'simple',
  'ddim_uniform',
];

const PDD_SAMPLERS = ['pdd'];
const PDD_SCHEDULERS = ['default'];

const COMFY_SAMPLERS = [
  'euler', 'euler_ancestral', 'heun', 'dpm_2', 'dpmpp_2m', 'dpmpp_2s_ancestral',
  'lcm', 'ddim', 'uni_pc',
];

const COMFY_SCHEDULERS = [
  'normal', 'karras', 'exponential', 'simple', 'ddim_uniform', 'sgm_uniform',
];

const SDCPP = {
  id: 'sd-cpp',
  name: 'stable-diffusion.cpp',
  kind: 'server',
  runtimeKey: 'img.runtime.vulkan',
  repo: 'leejet/stable-diffusion.cpp',
  releaseApi: 'https://api.github.com/repos/leejet/stable-diffusion.cpp/releases/latest',
  approxMB: 45,
  binaryNames: ['sd-server'],
  asset: {
    linux: {
      x64: /^sd-.*-bin-Linux-.*-x86_64-vulkan\.zip$/i,
    },
    win32: {
      x64: /^sd-.*-bin-win-vulkan-x64\.zip$/i,
    },
    darwin: {
      arm64: /^sd-.*-bin-Darwin-macOS-.*-arm64\.zip$/i,
    },
  },
  supports: {
    negative: true, cfg: true, steps: true, sampler: true, scheduler: true,
    seed: true, width: true, height: true, batch: true, n: true,
    img2img: false, loras: false,
  },
  samplers: SD_SAMPLERS,
  schedulers: SD_SCHEDULERS,
  noteKey: 'img.engine.sdCpp.note',
  descKey: 'img.engine.sdCpp.desc',
  useKey: 'img.engine.sdCpp.use',
  whyKey: 'img.why.sdCppVulkan',
};

const NCNN = {
  id: 'ncnn-h3',
  name: 'MiniMax H3 (ncnn/Vulkan)',
  kind: 'cli',
  runtimeKey: 'img.runtime.ncnn',
  repo: 'nihui/h3image-ncnn-vulkan',
  releaseApi: 'https://api.github.com/repos/nihui/h3image-ncnn-vulkan/releases/latest',
  approxMB: 8,
  binaryNames: ['h3image-ncnn-vulkan', 'h3img'],
  asset: {
    linux: {
      x64: /^h3image-ncnn-vulkan-\d{8}-linux\.zip$/i,
    },
    win32: {
      x64: /^h3image-ncnn-vulkan-\d{8}-windows\.zip$/i,
    },
    darwin: {
      arm64: /^h3image-ncnn-vulkan-\d{8}-macos\.zip$/i,
    },
  },
  supports: {
    negative: false, cfg: false, steps: true, sampler: false, scheduler: false,
    seed: true, width: true, height: true, batch: true, n: true,
    img2img: false, loras: false,
  },
  samplers: PDD_SAMPLERS,
  schedulers: PDD_SCHEDULERS,
  noteKey: 'img.engine.ncnn.note',
  descKey: 'img.engine.ncnn.desc',
  useKey: 'img.engine.ncnn.use',
  whyKey: 'img.why.ncnnLowVram',
  stepDefault: 6,
  stepFixed: true,
  sizeMultiple: 32,
  roughModes: ['0', '1', '2', '3'],
};

const TELA = {
  id: 'tela',
  name: 'MiniMax H3 (tela)',
  kind: 'cli',
  runtimeKey: 'img.runtime.tela',
  repo: 'sfumato-ai/tela',
  releaseApi: 'https://api.github.com/repos/sfumato-ai/tela/releases/latest',
  approxMB: 620,
  binaryNames: ['tela'],
  asset: {
    linux: {
      x64: /^tela-linux-x86_64\.tar\.gz$/i,
    },
    win32: {
      x64: /^tela-windows-x86_64\.zip$/i,
    },
  },
  supports: {
    negative: true, cfg: true, steps: true, sampler: false, scheduler: false,
    seed: true, width: true, height: true, batch: false, n: false,
    img2img: false, loras: false,
  },
  samplers: [],
  schedulers: [],
  noteKey: 'img.engine.tela.note',
  descKey: 'img.engine.tela.desc',
  useKey: 'img.engine.tela.use',
  whyKey: 'img.why.tela',
  stepDefault: 25,
  sizeMultiple: 64,
};

const COMFYUI = {
  id: 'comfyui',
  name: 'ComfyUI',
  kind: 'remote',
  runtimeKey: 'img.runtime.comfy',
  repo: 'comfyanonymous/ComfyUI',
  releaseApi: null,
  approxMB: 0,
  binaryNames: [],
  asset: null,
  defaultUrl: 'http://127.0.0.1:8188',
  supports: {
    negative: true, cfg: true, steps: true, sampler: true, scheduler: true,
    seed: true, width: true, height: true, batch: true, n: false,
    img2img: false, loras: false,
  },
  samplers: COMFY_SAMPLERS,
  schedulers: COMFY_SCHEDULERS,
  noteKey: 'img.engine.comfy.note',
  descKey: 'img.engine.comfy.desc',
  useKey: 'img.engine.comfy.use',
  whyKey: 'img.why.comfyRemote',
};

const ENGINES = [SDCPP, NCNN, TELA, COMFYUI];
const ENGINE_IDS = ENGINES.map((entry) => entry.id);

module.exports = { CONTENT, ENGINES, ENGINE_IDS };
