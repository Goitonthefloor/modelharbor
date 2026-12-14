'use strict';
const { contextBridge, ipcRenderer, webUtils } = require('electron');

const ALLOWED_EVENTS = new Set([
  'download:progress',
  'backend:progress',
  'images:download:progress',
  'server:log',
  'server:state',
  'update:available',
  'update:progress',
]);

contextBridge.exposeInMainWorld('api', {
  info: () => ipcRenderer.invoke('app:info'),
  settings: {
    get: () => ipcRenderer.invoke('settings:get'),
    set: (patch) => ipcRenderer.invoke('settings:set', patch),
  },
  hw: {
    scan: (force) => ipcRenderer.invoke('hw:scan', force),
  },
  presets: () => ipcRenderer.invoke('presets:list'),
  backends: {
    list: () => ipcRenderer.invoke('backends:list'),
    install: (id) => ipcRenderer.invoke('backends:install', id),
    remove: (id) => ipcRenderer.invoke('backends:remove', id),
  },
  models: {
    catalog: () => ipcRenderer.invoke('models:catalog'),
    search: (q) => ipcRenderer.invoke('models:search', q),
    files: (repo) => ipcRenderer.invoke('models:files', repo),
    download: (repo, file, opts) => ipcRenderer.invoke('models:download', { repo, file, ...(opts || {}) }),
    local: () => ipcRenderer.invoke('models:local'),
    delete: (id) => ipcRenderer.invoke('models:delete', id),
    reveal: (p) => ipcRenderer.invoke('models:reveal', p),
    sources: () => ipcRenderer.invoke('models:sources'),
    addSource: () => ipcRenderer.invoke('models:addSource'),
    removeSource: (dir) => ipcRenderer.invoke('models:removeSource', dir),
  },
  modelSettings: {
    schema: () => ipcRenderer.invoke('modelSettings:schema'),
    get: (modelId) => ipcRenderer.invoke('modelSettings:get', modelId),
    set: (modelId, patch) => ipcRenderer.invoke('modelSettings:set', modelId, patch),
    reset: (modelId) => ipcRenderer.invoke('modelSettings:reset', modelId),
    pickLora: () => ipcRenderer.invoke('modelSettings:pickLora'),
  },
  server: {
    start: (opts) => ipcRenderer.invoke('server:start', opts),
    stop: () => ipcRenderer.invoke('server:stop'),
    config: () => ipcRenderer.invoke('server:config'),
    setConfig: (patch) => ipcRenderer.invoke('server:setConfig', patch),
    generateKey: () => ipcRenderer.invoke('server:generateKey'),
    state: () => ipcRenderer.invoke('server:state'),
  },
  attachments: {
    pick: () => ipcRenderer.invoke('attachments:pick'),
    read: (paths) => ipcRenderer.invoke('attachments:read', paths),
    // Drag&Drop liefert File-Objekte ohne Pfad (Electron 32+) — der Pfad kommt
    // ausschließlich über webUtils, nicht aus file.path.
    pathForFile: (file) => {
      try { return webUtils.getPathForFile(file); } catch { return ''; }
    },
  },
  images: {
    catalog: () => ipcRenderer.invoke('images:catalog'),
    status: () => ipcRenderer.invoke('images:status'),
    load: (modelId) => ipcRenderer.invoke('images:load', modelId),
    unload: () => ipcRenderer.invoke('images:unload'),
    generate: (payload) => ipcRenderer.invoke('images:generate', payload),
    job: (jobId) => ipcRenderer.invoke('images:job', jobId),
    cancelJob: (jobId) => ipcRenderer.invoke('images:cancelJob', jobId),
    installEngine: (engineId) => ipcRenderer.invoke('images:engineInstall', engineId),
    removeEngine: (engineId) => ipcRenderer.invoke('images:engineRemove', engineId),
    downloadModel: (modelId) => ipcRenderer.invoke('images:modelDownload', modelId),
    deleteModel: (modelId) => ipcRenderer.invoke('images:modelDelete', modelId),
    cancelDownload: () => ipcRenderer.invoke('images:cancelDownload'),
    gallery: () => ipcRenderer.invoke('images:gallery'),
    thumb: (id) => ipcRenderer.invoke('images:thumb', id),
    full: (id) => ipcRenderer.invoke('images:full', id),
    deleteImage: (id) => ipcRenderer.invoke('images:deleteImage', id),
    revealImage: (id) => ipcRenderer.invoke('images:revealImage', id),
    saveSettings: (patch) => ipcRenderer.invoke('images:saveSettings', patch),
    checkComfy: (url) => ipcRenderer.invoke('images:checkComfy', url),
    comfyCheckpoints: () => ipcRenderer.invoke('images:comfyCheckpoints'),
    startComfy: (dir) => ipcRenderer.invoke('images:comfyStart', dir),
    openDir: (which) => ipcRenderer.invoke('images:openDir', which),
  },
  bench: {
    list: () => ipcRenderer.invoke('bench:list'),
    add: (entry) => ipcRenderer.invoke('bench:add', entry),
    remove: (id) => ipcRenderer.invoke('bench:remove', id),
    clear: () => ipcRenderer.invoke('bench:clear'),
  },
  dialog: {
    pickFolder: () => ipcRenderer.invoke('dialog:pickFolder'),
    // SlenderEngine-Ordner (venv + gebautes Binary). Rückgabe: Pfad oder null.
    pickSlenderRoot: () => ipcRenderer.invoke('dialog:pickSlenderRoot'),
  },
  shell: {
    openExternal: (url) => ipcRenderer.invoke('shell:openExternal', url),
    showModels: () => ipcRenderer.invoke('shell:showModels'),
  },
  update: {
    check: () => ipcRenderer.invoke('update:check'),
    download: (url, name) => ipcRenderer.invoke('update:download', { url, name }),
    openFile: (filePath) => ipcRenderer.invoke('update:openFile', filePath),
    openReleases: () => ipcRenderer.invoke('update:openReleases'),
  },
  on: (channel, callback) => {
    if (!ALLOWED_EVENTS.has(channel)) throw new Error(`Unerlaubter Event-Kanal: ${channel}`);
    const listener = (_event, payload) => callback(payload);
    ipcRenderer.on(channel, listener);
    return () => ipcRenderer.removeListener(channel, listener);
  },
});
