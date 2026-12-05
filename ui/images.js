'use strict';

/*
 * Bilder-Tab: Katalog, Engines, Prompt, Galerie und Ordner.
 * Reines Renderer-Modul (klassisches Skript) mit eigenem Namensraum, damit es
 * nicht mit den Globals aus app.js kollidiert. Alle Downloads starten erst auf
 * ausdrücklichen Klick — beim App-Start oder Setup wird nichts geladen.
 */
(function () {
  const $ = (sel, root = document) => root.querySelector(sel);
  const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));
  const t = (key, vars, fallback) => (window.I18N ? window.I18N.t(key, vars, fallback) : (fallback || key));
  const api = () => (window.api && window.api.images) || null;

  function esc(value) {
    return String(value == null ? '' : value).replace(/[&<>"']/g, (ch) => ({
      '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
    }[ch]));
  }

  function errText(error) {
    let text = String((error && error.message) || error || '');
    const idx = text.lastIndexOf('Error: ');
    if (text.startsWith('Error invoking remote method') && idx > 0) text = text.slice(idx + 7);
    return text.trim();
  }

  function fmtGB(value) {
    const num = Number(value);
    if (!Number.isFinite(num)) return '—';
    return num >= 10 ? num.toFixed(0) : num.toFixed(1);
  }

  const state = {
    catalog: null,
    status: null,
    bound: false,
    filter: 'all',
    mode: 'images',
    engineFilter: 'all',
    search: '',
    prompt: '',
    negative: '',
    params: {},
    loaded: null,
    jobId: null,
    lastJobState: null,
    thumbs: new Map(),
    gallery: [],
    galleryVersion: null,
    polling: false,
    timer: null,
    observer: null,
  };

  const FIT_CLASS = { gpu: 'badge-gpu', hybrid: 'badge-hybrid', ram: 'badge-ram', 'too-big': 'badge-big' };

  function fitBadge(model) {
    const fit = model.fit || {};
    const cls = FIT_CLASS[fit.verdict] || 'badge-neutral';
    const label = t(fit.labelKey, fit.vars, fit.verdict);
    const title = t(fit.detailKey, fit.vars, '');
    return `<span class="badge ${cls}" title="${esc(title)}">${esc(label)}</span>`;
  }

  function contentBadge(model) {
    if (model.content !== 'uncensored') return '';
    return `<span class="badge badge-exp">${esc(t('img.badge.adult'))}</span>`;
  }

  function modelName(id) {
    const entry = (state.catalog && state.catalog.models || []).find((m) => m.id === id);
    return entry ? entry.name : id;
  }

  function loadedEntryById(id) {
    if (!id) return null;
    if (id.startsWith('ckpt:')) {
      return { id, name: id.slice(5), isComfy: true, workflows: [], content: 'unknown' };
    }
    const found = (state.catalog && state.catalog.models || []).find((m) => m.id === id);
    return found || { id, name: id, workflows: [] };
  }

  function loadedEntry() {
    return loadedEntryById(state.status && state.status.engine && state.status.engine.modelId);
  }

  function firstInstalledModel() {
    const models = (state.catalog && state.catalog.models) || [];
    const installed = models.filter((m) => m.installed && !m.isComfy);
    const prefs = state.mode === 'tela' ? ['tela', null] : ['sd-cpp', 'ncnn-h3', 'comfyui', null];
    for (const engineId of prefs) {
      const found = installed.find((m) => (engineId ? m.engine === engineId : true));
      if (found) return found;
    }
    return null;
  }

  /**
   * Eine einzige Wahrheit fuer den Prompt-Bereich: welches Modell angezeigt wird und ob es
   * gerade im Engine-Prozess laeuft. Unabhaengig davon, ob der Panel neu gezeichnet wird
   * oder nur per Poll aktualisiert wird — so kann der Indikator nicht hinterherhinken.
   */
  function promptModelState(st) {
    const status = st || state.status || {};
    const engine = status.engine || {};
    const engineModel = loadedEntryById(engine.modelId);
    const jobModelId = status.job && status.job.modelId ? status.job.modelId : null;
    const jobModel = jobModelId ? loadedEntryById(jobModelId) : null;
    const loadedModel = engine.state === 'running' ? (engineModel || jobModel) : null;
    const isLoaded = !!loadedModel && (!engine.modelId || engine.modelId === loadedModel.id);
    const model = loadedModel || jobModel || state.loaded || firstInstalledModel();
    return { status, engine, engineModel, jobModel, jobModelId, loadedModel, model, isLoaded, loading: engine.state === 'loading' };
  }

  function loadedRowHtml(isLoaded, model, canLoad) {
    return `<div class="img-loaded">
        <span class="dot ${isLoaded ? 'dot-ok' : 'dot-pending'}"></span>
        <strong>${esc(isLoaded ? t('img.prompt.loaded') : t('img.prompt.lastUsed'))}:</strong> ${esc(model.name)}
        ${isLoaded ? `<span class="badge badge-backend">${esc(t('img.runtime.vulkan'))}</span>` : ''}
        <div class="row-actions">
          ${isLoaded ? `<button class="btn btn-danger-ghost btn-sm" id="img-unload">${esc(t('img.prompt.unload'))}</button>` : ''}
          ${!isLoaded && canLoad ? `<button class="btn btn-primary btn-sm" data-model-load="${esc(model.id)}">${esc(t('img.prompt.load'))}</button>` : ''}
        </div>
      </div>`;
  }

  /* ------------------------------- Aufbau ------------------------------- */

  function shell() {
    return `
      <div class="img-wrap">
        <p class="img-hint" id="img-hw"></p>
        <div class="img-modes" id="img-modes" role="tablist" aria-label="${esc(t('img.mode.aria'))}">
          <button type="button" role="tab" aria-selected="${state.mode !== 'tela'}" class="img-mode${state.mode !== 'tela' ? ' is-active' : ''}" data-image-mode="images">
            <span class="img-mode-icon" aria-hidden="true">▦</span>
            <span class="img-mode-text">
              <strong>${esc(t('img.mode.images'))}</strong>
              <small>${esc(t('img.mode.imagesSub'))}</small>
            </span>
          </button>
          <button type="button" role="tab" aria-selected="${state.mode === 'tela'}" class="img-mode${state.mode === 'tela' ? ' is-active' : ''}" data-image-mode="tela">
            <span class="img-mode-icon" aria-hidden="true">▶</span>
            <span class="img-mode-text">
              <strong>${esc(t('img.mode.tela'))}</strong>
              <small>${esc(t('img.mode.telaSub'))}</small>
            </span>
          </button>
        </div>
        <p class="img-mode-note" id="img-mode-note"></p>
        <section class="img-sec" id="img-engines-sec">
          <div class="img-sec-head">
            <h2>${esc(t('img.engine.title'))}</h2>
            <p class="muted">${esc(t('img.engine.hint'))}</p>
          </div>
          <div class="list" id="img-engines"></div>
          <div id="img-dl"></div>
        </section>
        <section class="img-sec" id="img-tela-sec" ${state.mode === 'tela' ? '' : 'hidden'}>
          <div class="img-sec-head">
            <h2>${esc(t('img.tela.title'))}</h2>
            <p class="muted">${esc(t('img.tela.hint'))}</p>
          </div>
          <div id="img-tela-body"></div>
        </section>
        <section class="img-sec">
          <div class="img-sec-head">
            <h2 id="img-models-title">${esc(t('img.models.title'))}</h2>
            <p class="muted" id="img-models-hint">${esc(t('img.models.hint'))}</p>
          </div>
          <div class="img-filters" id="img-filters"></div>
          <div class="grid" id="img-models"></div>
          <div class="list img-comfy-models" id="img-comfy-models"></div>
        </section>
        <section class="img-sec">
          <div class="img-sec-head">
            <h2>${esc(t('img.prompt.title'))}</h2>
          </div>
          <div class="img-panel" id="img-prompt"></div>
        </section>
        <section class="img-sec">
          <div class="img-sec-head">
            <h2>${esc(t('img.gallery.title'))}</h2>
            <p class="muted" id="img-gallery-sub"></p>
          </div>
          <div class="img-gallery" id="img-gallery"></div>
        </section>
        <section class="img-sec">
          <div class="img-sec-head">
            <h2>${esc(t('img.paths.title'))}</h2>
            <p class="muted">${esc(t('img.paths.hint'))}</p>
          </div>
          <div class="list" id="img-paths"></div>
        </section>
      </div>`;
  }

  function renderHardware() {
    const hw = state.catalog && state.catalog.hardware;
    const el = $('#img-hw');
    if (!el) return;
    if (!hw) { el.textContent = ''; return; }
    const why = state.catalog.recommendedReason ? t(state.catalog.recommendedReason, {}, '') : '';
    el.textContent = (hw.vramGB
      ? t('img.hwHint', { gpu: hw.gpu || 'GPU', vram: fmtGB(hw.vramGB) })
      : t('img.hwCpu')) + (why ? ' ' + why : '');
  }

  /* ------------------------------- Engines ------------------------------- */

  function renderEngines() {
    const wrap = $('#img-engines');
    if (!wrap) return;
    const st = state.status || {};
    const engineState = st.engine || {};
    const dlEntry = st.download;
    wrap.innerHTML = (state.catalog.engines || []).map((engine) => {
      const busy = dlEntry && dlEntry.kind === 'engine' && dlEntry.engineId === engine.id;
      const running = engineState.state === 'running' && engineState.engineId === engine.id;
      const stateLabel = engine.kind === 'remote'
        ? (engine.installed ? t('img.engine.comfy.online') : t('img.engine.comfy.offline'))
        : (engine.installed ? t('img.engine.installed') : t('img.engine.notInstalled'));
      const sub = [
        t(engine.descKey, {}, ''),
        t('img.engine.size', { mb: engine.approxMB }),
      ].filter(Boolean).join(' · ');
      let actions;
      if (engine.kind === 'remote') {
        actions = `
          <button class="btn btn-ghost btn-sm" data-engine-connect="${esc(engine.id)}">${esc(t('img.engine.comfy.connect'))}</button>`;
      } else if (!engine.available) {
        actions = `<span class="muted">${esc(t('img.engine.unavailable'))}</span>`;
      } else if (engine.installed) {
        actions = `
          <span class="badge ${running ? 'badge-gpu' : 'badge-neutral'}">${esc(running ? t('img.engine.recommended') : t('img.engine.installed'))}</span>
          <button class="btn btn-danger-ghost btn-sm" data-engine-remove="${esc(engine.id)}">${esc(t('img.engine.remove'))}</button>`;
      } else {
        actions = `<button class="btn btn-primary btn-sm" data-engine-install="${esc(engine.id)}" ${busy ? 'disabled' : ''}>${esc(busy ? t('img.engine.installing') : t('img.engine.install'))}</button>`;
      }
      return `
        <div class="row">
          <div class="row-main">
            <div class="row-title">${esc(engine.name)} ${engine.recommended ? `<span class="badge badge-custom">${esc(t('img.engine.recommended'))}</span>` : ''}</div>
            <div class="row-sub">${esc(sub)}</div>
            <div class="row-sub">${esc(t(engine.useKey, {}, ''))}</div>
            <div class="row-sub">${esc(t(engine.noteKey, {}, ''))}</div>
            ${engine.kind === 'remote' ? comfyForm(engine) : ''}
          </div>
          <div class="row-actions">${actions}</div>
        </div>`;
    }).join('');
  }

  function comfyForm(engine) {
    const st = state.status || {};
    const comfy = st.comfy || {};
    const paths = (state.catalog && state.catalog.paths) || {};
    const url = comfy.url || 'http://127.0.0.1:8188';
    const dir = comfy.dir || '';
    return `
      <div class="img-comfy">
        <label class="img-field">
          <span>${esc(t('img.engine.comfy.url'))}</span>
          <input class="input" id="img-comfy-url" type="url" value="${esc(url)}" spellcheck="false">
        </label>
        <label class="img-field">
          <span>${esc(t('img.engine.comfy.dir'))}</span>
          <input class="input" id="img-comfy-dir" type="text" value="${esc(dir)}" spellcheck="false" placeholder="${esc(paths.modelsDir || '')}">
        </label>
        <div class="img-comfy-actions">
          <button class="btn btn-ghost btn-sm" id="img-comfy-pick">${esc(t('img.paths.change'))}</button>
          <button class="btn btn-ghost btn-sm" id="img-comfy-start">${esc(t('img.engine.comfy.start'))}</button>
          <span class="badge ${comfy.online ? 'badge-gpu' : 'badge-neutral'}" id="img-comfy-state">
            ${esc(comfy.online ? t('img.engine.comfy.online') + (comfy.version ? ' · ' + comfy.version : '') : t('img.engine.comfy.offline'))}
          </span>
        </div>
        ${comfy.online ? '' : `<p class="muted">${esc(t('img.engine.comfy.connectFirst'))}</p>`}
      </div>`;
  }

  function renderDownload() {
    const el = $('#img-dl');
    if (!el) return;
    const dl = state.status && state.status.download;
    if (!dl || dl.state !== 'running') { el.innerHTML = ''; return; }
    const what = dl.kind === 'engine'
      ? t('img.download.engineHint')
      : `${esc(dl.file || '')} ${dl.filesTotal ? '· ' + esc(t('img.download.files', { done: dl.filesDone, total: dl.filesTotal })) : ''}`;
    el.innerHTML = `
      <div class="img-progress">
        <div class="progress"><div class="progress-fill" style="width:${Number(dl.percent) || 0}%"></div></div>
        <div class="progress-label">
          <span>${what}</span>
          <span>${Number(dl.percent) || 0} %</span>
        </div>
        <div class="img-progress-actions">
          <button class="btn btn-ghost btn-sm" id="img-dl-cancel">${esc(t('img.download.cancel'))}</button>
        </div>
      </div>`;
  }

  /* -------------------------------- Modelle ------------------------------- */

  function renderFilters() {
    const wrap = $('#img-filters');
    if (!wrap) return;
    const adult = !!(state.catalog && state.catalog.settings && state.catalog.settings.adultConfirmed);
    const chips = [
      ['all', t('img.filter.all')],
      ['standard', t('img.filter.standard')],
      ['uncensored', t('img.filter.uncensored')],
    ];
    const engineIds = Array.from(new Set((state.catalog.models || []).map((m) => m.engine)));
    wrap.innerHTML = `
      <div class="img-chips" role="group" aria-label="${esc(t('img.filter.content'))}">
        ${chips.map(([id, label]) => `
          <button class="chip ${state.filter === id ? 'is-active' : ''}" data-filter="${id}">
            ${esc(label)}${id === 'uncensored' ? ' <span class="badge badge-exp">18+</span>' : ''}
          </button>`).join('')}
      </div>
      <div class="img-chips">
        <select class="select" id="img-engine-filter" aria-label="${esc(t('img.filter.engine'))}">
          <option value="all">${esc(t('img.filter.allEngines'))}</option>
          ${engineIds.map((id) => `<option value="${esc(id)}"${state.engineFilter === id ? ' selected' : ''}>${esc(id)}</option>`).join('')}
        </select>
        <input class="input img-search" id="img-search" type="search" value="${esc(state.search)}"
          placeholder="${esc(t('img.filter.searchPlaceholder'))}" aria-label="${esc(t('img.filter.search'))}">
      </div>
      ${adult ? `<p class="muted">${esc(t('img.adult.hintOn'))}</p>` : `<p class="muted">${esc(t('img.adult.hint'))}</p>`}`;
  }

  function visibleModels() {
    const adult = !!(state.catalog && state.catalog.settings && state.catalog.settings.adultConfirmed);
    const q = String(state.search || '').trim().toLowerCase();
    const models = (state.catalog && state.catalog.models) || [];
    return models.filter((model) => {
      if (state.mode === 'tela' && model.engine !== 'tela') return false;
      if (model.content === 'uncensored' && !adult) return false;
      if (state.filter !== 'all' && model.content !== state.filter) return false;
      if (state.engineFilter !== 'all' && model.engine !== state.engineFilter) return false;
      if (q) {
        const hay = `${model.name} ${model.family} ${model.id}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }

  function renderModels() {
    const wrap = $('#img-models');
    if (!wrap) return;
    const adult = !!(state.catalog && state.catalog.settings && state.catalog.settings.adultConfirmed);
    const models = visibleModels();
    const dl = state.status && state.status.download;
    const cards = models.map((model) => {
      const busy = dl && dl.kind === 'model' && dl.modelId === model.id;
      const fit = fitCardText(model);
      let action;
      if (model.installed) {
        action = `
          <button class="btn btn-primary btn-sm" data-model-load="${esc(model.id)}">${esc(t('img.prompt.load'))}</button>
          <button class="btn btn-danger-ghost btn-sm" data-model-delete="${esc(model.id)}">${esc(t('img.gallery.delete'))}</button>`;
      } else if (!model.fit.canRun) {
        action = `<button class="btn btn-ghost btn-sm" disabled title="${esc(fit.title)}">${esc(t('img.badge.experimental'))}</button>`;
      } else {
        action = `<button class="btn btn-primary btn-sm" data-model-download="${esc(model.id)}" ${busy ? 'disabled' : ''}>
          ${esc(busy ? t('img.engine.installing') : t('img.engine.install'))}</button>`;
      }
      return `
        <article class="card">
          <div class="card-top">
            <div>
              <div class="card-title">${esc(model.name)}</div>
              <div class="card-meta">${esc(model.family)} · ${esc(model.engine)}</div>
            </div>
            <div class="img-badges">
              ${contentBadge(model)}
              ${model.badgeKey ? `<span class="badge badge-neutral">${esc(t(model.badgeKey))}</span>` : ''}
            </div>
          </div>
          <p class="card-desc">${esc(t(model.descriptionKey, {}, ''))}</p>
          <div class="img-badges">${fitBadge(model)}<span class="badge badge-tag">${esc(fmtGB(model.sizeGB))} GB</span></div>
          <div class="muted">${esc(fit.text)}</div>
          ${busy ? `<div class="progress"><div class="progress-fill" style="width:${Number(dl.percent) || 0}%"></div></div>` : ''}
          <div class="card-foot">
            <span class="card-size">${esc(t('img.models.count', { count: models.length }))}</span>
            <div class="row-actions">${action}</div>
          </div>
        </article>`;
    }).join('');

    const gate = (!adult && state.filter === 'uncensored')
      ? `<div class="img-locked">
          <p>${esc(t('img.adult.gate'))}</p>
          <button class="btn btn-primary btn-sm" id="img-adult-confirm">${esc(t('img.adult.badge'))} ${esc(t('common.confirm'))}</button>
        </div>`
      : '';

    wrap.innerHTML = (models.length ? cards : `<p class="muted">${esc(t('img.filter.none'))}</p>`) + gate;
  }

  function fitCardText(model) {
    const fit = model.fit || {};
    if (!fit.diskOk) {
      return { title: '', text: t('img.error.modelTooBig', { detail: t(fit.detailKey, fit.vars, '') }) };
    }
    if (!fit.canRun) {
      return { title: t(fit.detailKey, fit.vars, ''), text: t(fit.detailKey, fit.vars, '') };
    }
    return { title: '', text: t(fit.detailKey, fit.vars, '') };
  }

  function renderComfyModels() {
    const wrap = $('#img-comfy-models');
    if (!wrap) return;
    const comfy = (state.status && state.status.comfy) || {};
    if (!comfy.online || !comfy.checkpoints || !comfy.checkpoints.length) { wrap.innerHTML = ''; return; }
    const loaded = (state.status.engine && state.status.engine.modelId) || '';
    wrap.innerHTML = `
      <p class="img-sub-head">${esc(t('img.engine.comfy.ckpt'))}</p>
      ${comfy.checkpoints.map((name) => `
        <div class="row">
          <div class="row-main">
            <div class="row-title">${esc(name)}</div>
            <div class="row-sub">ComfyUI</div>
          </div>
          <div class="row-actions">
            <button class="btn btn-primary btn-sm" data-model-load="ckpt:${esc(name)}" ${loaded === 'ckpt:' + name ? 'disabled' : ''}>
              ${esc(t('img.prompt.load'))}</button>
          </div>
        </div>`).join('')}`;
  }

  /* -------------------------------- Modus -------------------------------- */

  function applyMode() {
    const isTela = state.mode === 'tela';
    const enginesSec = $('#img-engines-sec');
    if (enginesSec) enginesSec.hidden = isTela;
    const telaSec = $('#img-tela-sec');
    if (telaSec) telaSec.hidden = !isTela;
    const title = $('#img-models-title');
    if (title) title.textContent = t(isTela ? 'img.models.telaTitle' : 'img.models.title');
    const hint = $('#img-models-hint');
    if (hint) hint.textContent = t(isTela ? 'img.models.telaHint' : 'img.models.hint');
    const note = $('#img-mode-note');
    if (note) note.textContent = t(isTela ? 'img.mode.telaNote' : 'img.mode.imagesNote');
    $$('#img-modes .img-mode').forEach((btn) => {
      const active = btn.dataset.imageMode === state.mode;
      btn.classList.toggle('is-active', active);
      btn.setAttribute('aria-selected', active ? 'true' : 'false');
    });
    renderModels();
    renderTelaStatus();
    renderPrompt();
  }

  function renderTelaStatus() {
    const wrap = $('#img-tela-body');
    if (!wrap) return;
    const engines = (state.catalog && state.catalog.engines) || [];
    const models = (state.catalog && state.catalog.models) || [];
    const engineEntry = engines.find((entry) => entry.id === 'tela');
    const modelEntry = models.find((entry) => entry.id === 'tela-fl2va');
    const st = state.status || {};
    const dl = st.download || {};
    const engineBusy = dl.kind === 'engine' && dl.engineId === 'tela';
    const modelBusy = dl.kind === 'model' && dl.modelId === 'tela-fl2va';
    const dlBusy = engineBusy || modelBusy;
    const engineInstalled = !!(engineEntry && engineEntry.installed);
    const modelInstalled = !!(modelEntry && modelEntry.installed);
    const loaded = !!(st.engine && st.engine.engineId === 'tela' && st.engine.modelId === 'tela-fl2va' && st.engine.state === 'running');
    const telaLoading = !!(st.engine && st.engine.state === 'loading' && st.engine.modelId === 'tela-fl2va');
    const fit = modelEntry && modelEntry.fit ? modelEntry.fit : null;
    const fitText = fit ? t(fit.detailKey, fit.vars, '') : '';

    const engineActions = engineInstalled
      ? `<span class="badge badge-neutral">${esc(t('img.engine.installed'))}</span>`
      : `<button class="btn btn-primary btn-sm" data-engine-install="tela" ${engineBusy ? 'disabled' : ''}>
           ${esc(engineBusy ? t('img.engine.installing') : t('img.engine.install'))}
         </button>`;

    let modelActions;
    if (modelInstalled) {
      modelActions = loaded
        ? `<span class="badge badge-gpu">${esc(t('img.tela.loaded'))}</span>`
        : telaLoading
          ? `<span class="muted">${esc(t('img.prompt.loading'))}</span>`
          : `<button class="btn btn-primary btn-sm" data-tela-load="tela-fl2va">${esc(t('img.prompt.load'))}</button>`;
    } else if (fit && !fit.canRun) {
      modelActions = `<button class="btn btn-ghost btn-sm" disabled title="${esc(fitText)}">${esc(t('img.badge.experimental'))}</button>`;
    } else {
      modelActions = `<button class="btn btn-primary btn-sm" data-model-download="tela-fl2va" ${modelBusy ? 'disabled' : ''}>
          ${esc(modelBusy ? t('img.engine.installing') : t('img.engine.install'))}
        </button>`;
    }

    wrap.innerHTML = `
      <div class="img-tela-card">
        <div class="row">
          <div class="row-main">
            <div class="row-title">${esc(t('img.tela.engine'))}</div>
            <div class="row-sub">${esc(engineInstalled ? t('img.tela.engineReady') : t('img.tela.engineMissing'))}</div>
          </div>
          <div class="row-actions">${engineActions}</div>
        </div>
        <div class="row">
          <div class="row-main">
            <div class="row-title">${esc(modelEntry ? modelEntry.name : '')}</div>
            <div class="row-sub">${esc(modelInstalled ? t('img.tela.modelReady') : t('img.tela.modelMissing'))}</div>
            ${fitText ? `<div class="row-sub">${esc(fitText)}</div>` : ''}
          </div>
          <div class="row-actions">${modelActions}</div>
        </div>
        ${fit && !fit.canRun ? `<p class="img-error">${esc(t('img.tela.hardware'))}</p>` : ''}
        ${dlBusy ? `<div class="progress"><div class="progress-fill" style="width:${Number(dl.percent) || 0}%"></div></div>
          <div class="progress-label"><span>${esc(dl.kind === 'engine' ? t('img.download.engineHint') : (dl.file || ''))}</span><span>${Number(dl.percent) || 0} %</span></div>
          <div class="img-progress-actions"><button class="btn btn-ghost btn-sm" id="img-dl-cancel">${esc(t('img.download.cancel'))}</button></div>` : ''}
      </div>`;
  }

  /* -------------------------------- Prompt -------------------------------- */

  function renderPrompt() {
    const wrap = $('#img-prompt');
    if (!wrap) return;
    const st = state.status || {};
    const telaMode = state.mode === 'tela';
    const { engine, engineModel, model, isLoaded, loading } = promptModelState(st);
    const wrongEngine = telaMode && engine.state === 'running' && engineModel && engineModel.engine !== 'tela';
    const errorLine = engine.state === 'error' && engine.error
      ? `<p class="img-error">${esc(t('img.error.load', { message: engine.error }))}</p>` : '';
    if (!model) {
      wrap.innerHTML = `
        ${loading ? `<p class="muted">${esc(t('img.prompt.loading'))}</p>` : ''}
        ${errorLine}
        <div class="img-locked">
          <p>${esc(t('img.prompt.needModelHint'))}</p>
        </div>
        ${renderJob()}`;
      return;
    }
    if (wrongEngine) {
      wrap.innerHTML = `
        ${errorLine}
        <div class="img-locked">
          <p>${esc(t('img.prompt.telaModeHint'))}</p>
        </div>
        ${renderJob()}`;
      return;
    }

    const wfs = model.workflows || [];
    const current = wfs.find((w) => w.id === (st.settings && st.settings.workflowId)) || wfs[0] || null;
    const params = { ...(current || {}), ...state.params };
    const fixedSteps = model.steps && model.steps.min === model.steps.max;
    const isComfy = !!model.isComfy;
    const isTela = model.engine === 'tela';
    wrap.innerHTML = `
      ${errorLine}
      ${loadedRowHtml(isLoaded, model, !isLoaded)}
      <label class="img-field">
        <span>${esc(t('img.prompt.title'))}</span>
        <textarea class="input img-textarea" id="img-prompt-text" rows="4"
          placeholder="${esc(t('img.prompt.placeholder'))}">${esc(state.prompt)}</textarea>
      </label>
      <label class="img-field">
        <span>${esc(t('img.prompt.negative'))}</span>
        <textarea class="input img-textarea" id="img-negative" rows="2"
          placeholder="${esc(t('img.prompt.negativePlaceholder'))}">${esc(state.negative)}</textarea>
      </label>
      <p class="muted">${esc(t('img.prompt.negativeHint'))}</p>
      <div class="img-options">
        ${wfs.length ? `
          <label class="img-field">
            <span>${esc(t('img.prompt.workflow'))}</span>
            <select class="select" id="img-workflow">
              ${wfs.map((w) => `<option value="${esc(w.id)}"${current && w.id === current.id ? ' selected' : ''}>${esc(w.id)} · ${w.steps} ${esc(t('img.prompt.steps').toLowerCase())} · ${w.width}×${w.height}</option>`).join('')}
            </select>
          </label>` : ''}
        <label class="img-field img-num">
          <span>${esc(t('img.prompt.steps'))}</span>
          <input class="input" id="img-steps" type="number" min="1" max="100" value="${esc(params.steps || 20)}" ${fixedSteps ? 'disabled' : ''}>
        </label>
        <label class="img-field img-num">
          <span>${esc(t('img.prompt.cfg'))}</span>
          <input class="input" id="img-cfg" type="number" step="0.1" min="0" max="30" value="${esc(params.cfg != null ? params.cfg : 7)}">
        </label>
        ${isTela ? `
                <label class="img-field img-num">
                  <span>${esc(t('img.prompt.frames'))}</span>
                  <input class="input" id="img-frames" type="number" min="17" max="362" step="1" value="${esc(params.frames || 73)}">
                </label>
                <label class="img-field">
                  <span>${esc(t('img.prompt.audio'))}</span>
                  <select class="select" id="img-audio">
                    <option value="generate"${params.audio !== 'none' ? ' selected' : ''}>${esc(t('img.prompt.audioGenerate'))}</option>
                    <option value="none"${params.audio === 'none' ? ' selected' : ''}>${esc(t('img.prompt.audioNone'))}</option>
                  </select>
                </label>` : ''}
                ${isTela ? '' : `
                <label class="img-field">
                  <span>${esc(t('img.prompt.sampler'))}</span>
                  <input class="input" id="img-sampler" type="text" value="${esc(params.sampler || 'euler')}">
                </label>
                <label class="img-field">
                  <span>${esc(t('img.prompt.scheduler'))}</span>
                  <input class="input" id="img-scheduler" type="text" value="${esc(params.scheduler || 'normal')}">
                </label>`}
                <label class="img-field img-num">
                  <span>${esc(t('img.prompt.width'))}</span>
                  <input class="input" id="img-w" type="number" min="256" max="2048" step="64" value="${esc(params.width || 1024)}">
                </label>
                <label class="img-field img-num">
                  <span>${esc(t('img.prompt.height'))}</span>
                  <input class="input" id="img-h" type="number" min="256" max="2048" step="64" value="${esc(params.height || 1024)}">
                </label>
                <label class="img-field img-num">
                  <span>${esc(t('img.prompt.seed'))}</span>
                  <input class="input" id="img-seed" type="number" min="-1" value="${esc(params.seed != null ? params.seed : -1)}" title="${esc(t('img.prompt.seedHint'))}">
                </label>
                ${isTela ? '' : `
                <label class="img-field img-num">
                  <span>${esc(t('img.prompt.batch'))}</span>
                  <input class="input" id="img-batch" type="number" min="1" max="4" value="${esc(params.batch || 1)}">
                </label>`}
                ${isComfy ? '' : `
          <label class="img-field img-num">
            <span>${esc(t('img.prompt.ramBudget'))}</span>
            <input class="input" id="img-ram" type="number" min="0" step="256" value="${esc(state.params.ramBudget || '')}">
          </label>
          <label class="img-field img-num">
            <span>${esc(t('img.prompt.vramBudget'))}</span>
            <input class="input" id="img-vram" type="number" min="0" step="256" value="${esc(state.params.vramBudget || '')}">
          </label>`}
      </div>
      ${fixedSteps ? `<p class="muted">${esc(t('img.prompt.fixedSteps', { steps: model.steps.def }))}</p>` : ''}
      <div class="img-actions">
        <button class="btn btn-primary" id="img-generate">${esc(t('img.prompt.generate'))}</button>
        <span class="muted" id="img-idle-hint">${esc(t('img.prompt.readyHint'))}</span>
      </div>
      ${isTela ? `<p class="muted">${esc(t('img.prompt.videoHint'))}</p>` : ''}
      ${renderJob()}`;

    restoreFocus();
  }

  function renderJob() {
    const st = state.status || {};
    const job = st.job;
    const engine = st.engine || {};
    if (!job && engine.state !== 'loading') return '';
    const running = job && job.state === 'running';
    if (engine.state === 'loading') {
      const secs = Math.max(0, Math.round((Date.now() - (engine.startedAt || Date.now())) / 1000));
      const phaseKey = engine.phase === 'ready' ? 'img.load.ready' : 'img.load.start';
      const logs = (engine.logs || []).slice(-2);
      const loadModel = engine.modelId ? loadedEntryById(engine.modelId) : null;
      return `<div class="img-load" id="img-load">
        <div class="img-load-head">
          <span class="dot dot-pending"></span>
          <strong>${esc(t('img.load.title'))}${loadModel ? ` · ${esc(loadModel.name)}` : ''}</strong>
          <span class="muted" id="img-load-phase">${esc(t(phaseKey))} · ${secs} s</span>
        </div>
        <div class="progress"><div class="progress-fill" style="width:35%;animation:pulse 1.2s infinite"></div></div>
        <div class="img-load-logs" id="img-load-logs">${logs.map((line) => esc(line)).join('<br>')}</div>
      </div>`;
    }
    if (!job) return '';
    if (running) {
      const label = [job.phase || '', job.step && job.total ? `${job.step}/${job.total}` : '',
        job.count && job.count > 1 ? `${Math.min(job.index + 1, job.count)}/${job.count}` : ''].filter(Boolean).join(' · ');
      return `<div class="img-progress" id="img-job">
        <div class="progress"><div class="progress-fill" style="width:${Number(job.percent) || 0}%"></div></div>
        <div class="progress-label"><span>${esc(label)}</span><span>${Number(job.percent) || 0} %</span></div>
        <div class="img-progress-meta" id="img-job-meta"></div>
        <div class="img-progress-log" id="img-job-log">${esc(job.lastLog || '')}</div>
        <div class="img-progress-actions">
          <button class="btn btn-ghost btn-sm" id="img-job-cancel">${esc(t('img.download.cancel'))}</button>
        </div></div>`;
    }
    if (job.state === 'error') {
      return `<p class="img-error">${esc(t('img.error.generate', { message: job.error || '' }))}</p>`;
    }
    const info = job.files && job.files.length
      ? ` · ${job.files.map((f) => `${f.width}×${f.height}`).join(', ')}` : '';
    return `<p class="muted">${esc(job.state === 'cancelled' ? t('img.error.aborted') : t('img.toast.modelReady'))}${esc(info)}</p>`;
  }

  function restoreFocus() {
    const prompt = $('#img-prompt-text');
    if (prompt && state.prompt) prompt.value = state.prompt;
  }

  function collectParams() {
    const num = (sel, fallback) => {
      const el = $(sel);
      const value = el ? Number(el.value) : NaN;
      return Number.isFinite(value) ? value : fallback;
    };
    const text = (sel, fallback) => ($(sel) ? String($(sel).value).trim() : fallback);
    const model = loadedEntry();
    if (!model || model.isComfy || model.engine === 'tela') {
      const isTela = model && model.engine === 'tela';
      if (isTela) {
        return {
          steps: num('#img-steps', 25),
          cfg: num('#img-cfg', 1),
          width: num('#img-w', 1280),
          height: num('#img-h', 704),
          seed: num('#img-seed', -1),
          frames: num('#img-frames', 73),
          audio: text('#img-audio', 'generate'),
        };
      }
      return {
        steps: num('#img-steps', 20),
        cfg: num('#img-cfg', 7),
        width: num('#img-w', 1024),
        height: num('#img-h', 1024),
        seed: num('#img-seed', -1),
        batch: num('#img-batch', 1),
        sampler: text('#img-sampler', 'euler'),
        scheduler: text('#img-scheduler', 'normal'),
      };
    }
    return {
      steps: num('#img-steps', 20), cfg: num('#img-cfg', 2),
      width: num('#img-w', 1024), height: num('#img-h', 1024),
      seed: num('#img-seed', -1), batch: num('#img-batch', 1),
      sampler: text('#img-sampler', 'euler'), scheduler: text('#img-scheduler', 'normal'),
      ramBudget: num('#img-ram', 0), vramBudget: num('#img-vram', 0),
    };
  }

  async function saveParams() {
    try {
      await api().saveSettings({ params: collectParams() });
    } catch { /* Parameter sind nicht kritisch */ }
  }

  async function ensureEngineReady() {
    const st = state.status || {};
    const engine = st.engine || {};
    if (engine.state === 'running' && engine.modelId) return engine.modelId;
    const candidate = (state.loaded && !state.loaded.isComfy) ? state.loaded : firstInstalledModel();
    if (!candidate) throw new Error(t('img.error.notReady'));
    const started = await api().load(candidate.id);
    state.loaded = candidate;
    if (started && started.engineId) {
      const prev = state.status || {};
      state.status = {
        ...prev,
        engine: {
          ...(prev.engine || {}),
          state: 'loading',
          engineId: started.engineId,
          modelId: started.modelId || candidate.id,
          startedAt: Date.now(),
          logs: [],
        },
      };
      renderPrompt();
    }
    const deadline = Date.now() + 900000;
    while (Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 1000));
      const next = await api().status();
      state.status = next;
      const eng = next.engine || {};
      if (eng.state === 'running' && eng.modelId === candidate.id) return eng.modelId;
      if (eng.state === 'error') throw new Error(t('img.error.load', { message: eng.error || '' }));
    }
    throw new Error(t('img.error.notReady'));
  }

  async function generate() {
    if (!state.prompt.trim()) { toast(t('img.error.promptEmpty'), 'error'); $('#img-prompt-text')?.focus(); return; }
    const btn = $('#img-generate');
    if (btn) btn.disabled = true;
    const idleLabel = btn ? btn.textContent : '';
    try {
      await api().saveSettings({ params: collectParams() });
      if (!(state.status && state.status.engine && state.status.engine.state === 'running' && state.status.engine.modelId)) {
        if (btn) btn.textContent = t('img.prompt.loading');
        await ensureEngineReady();
      }
      const res = await api().generate({
        prompt: state.prompt,
        negative_prompt: state.negative,
        params: collectParams(),
      });
      state.jobId = res.jobId;
      state.lastJobState = 'running';
      await poll();
    } catch (error) {
      toast(t('img.error.generate', { message: errText(error) }), 'error');
    } finally {
      if (btn) { btn.disabled = false; btn.textContent = idleLabel || t('img.prompt.generate'); }
    }
  }

  /* -------------------------------- Galerie ------------------------------- */

  async function loadGallery() {
    try {
      const res = await api().gallery();
      state.gallery = res.images || [];
      state.galleryVersion = res.version;
      renderGallery();
    } catch { /* Galerie bleibt, wie sie ist */ }
  }

  function renderGallery() {
    const wrap = $('#img-gallery');
    if (!wrap) return;
    const sub = $('#img-gallery-sub');
    if (sub) sub.textContent = state.gallery.length ? t('img.models.count', { count: state.gallery.length }) : '';
    if (!state.gallery.length) {
      wrap.innerHTML = `<p class="muted">${esc(t('img.gallery.empty'))}</p>`;
      return;
    }
    wrap.innerHTML = state.gallery.map((image) => {
      const isVideo = image.ext === '.mp4' || image.kind === 'video';
      const caption = isVideo
        ? t('img.gallery.videoMeta', { width: image.width, height: image.height, frames: image.frames || '—', seed: image.seed })
        : esc(image.width && image.height
          ? t('img.gallery.meta', { seed: image.seed, width: image.width, height: image.height })
          : image.file);
      const tile = isVideo
        ? `<button class="img-tile-btn img-video-btn" data-open-image="${esc(image.id)}" aria-label="${esc(image.prompt || image.file)}">
            <span class="img-video-icon" aria-hidden="true">▶</span>
            <span class="img-video-label">${esc(t('img.gallery.video'))}</span>
          </button>`
        : `<button class="img-tile-btn" data-open-image="${esc(image.id)}" aria-label="${esc(image.prompt || image.file)}">
            <img alt="" data-thumb="${esc(image.id)}" loading="lazy">
          </button>`;
      return `
      <figure class="img-tile" data-gallery-item="${esc(image.id)}">
        ${tile}
        <figcaption>
          <span>${caption}</span>
          <span class="img-tile-actions">
            <button class="btn btn-ghost btn-sm" data-reveal-image="${esc(image.id)}">${esc(t('img.gallery.reveal'))}</button>
            <button class="btn btn-danger-ghost btn-sm" data-delete-image="${esc(image.id)}">${esc(t('img.gallery.delete'))}</button>
          </span>
        </figcaption>
      </figure>`;
    }).join('');
    hydrateThumbs(wrap);
  }

  function hydrateThumbs(root) {
    if (!('IntersectionObserver' in window)) {
      $$('img[data-thumb]', root).forEach((img) => loadThumb(img));
      return;
    }
    if (!state.observer) {
      state.observer = new IntersectionObserver((entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          state.observer.unobserve(entry.target);
          loadThumb(entry.target);
        }
      }, { root: $('#view-images'), rootMargin: '200px' });
    }
    $$('img[data-thumb]', root).forEach((img) => {
      const id = img.dataset.thumb;
      if (state.thumbs.has(id)) { img.src = state.thumbs.get(id); return; }
      state.observer.observe(img);
    });
  }

  async function loadThumb(img) {
    const id = img.dataset.thumb;
    if (!id) return;
    try {
      const src = await api().thumb(id);
      state.thumbs.set(id, src);
      img.src = src;
    } catch { /* defektes Bild einfach leer lassen */ }
  }

  async function openImage(id) {
    const dlg = $('#img-viewer-dialog');
    const img = $('#img-viewer-img');
    const video = $('#img-viewer-video');
    if (!dlg || !img) return;
    const meta = state.gallery.find((item) => item.id === id) || {};
    const isVideo = meta.ext === '.mp4' || meta.kind === 'video';
    img.removeAttribute('src');
    if (video) video.removeAttribute('src');
    dlg.dataset.imageId = id;
    $('#img-viewer-caption').textContent = meta.prompt || meta.file || id;
    $('#img-viewer-meta').textContent = meta.width && meta.height
      ? (isVideo
        ? t('img.gallery.videoMeta', { width: meta.width, height: meta.height, frames: meta.frames || '—', seed: meta.seed })
        : t('img.gallery.meta', { seed: meta.seed || '—', width: meta.width, height: meta.height }))
      : '';
    if (video) video.hidden = !isVideo;
    img.hidden = isVideo;
    dlg.showModal();
    try {
      const res = await api().full(id);
      if (video) video.src = res.data;
      else img.src = res.data;
    } catch (error) {
      toast(errText(error), 'error');
    }
  }

  /* -------------------------------- Ordner -------------------------------- */

  function renderPaths() {
    const wrap = $('#img-paths');
    if (!wrap) return;
    const paths = (state.catalog && state.catalog.paths) || {};
    const rows = [
      ['modelsDir', t('img.paths.models')],
      ['backendsDir', t('img.paths.backends')],
      ['imagesDir', t('img.paths.images')],
    ];
    wrap.innerHTML = rows.map(([key, label]) => `
      <div class="row">
        <div class="row-main">
          <div class="row-title">${esc(label)}</div>
          <div class="row-sub">${esc(paths[key] || '')}</div>
        </div>
        <div class="row-actions">
          <span class="badge badge-neutral">${esc(t('img.paths.free', { gb: fmtGB(paths.freeDiskGB) }))}</span>
          <button class="btn btn-ghost btn-sm" data-open-dir="${esc(key)}">${esc(t('img.gallery.reveal'))}</button>
          <button class="btn btn-ghost btn-sm" data-change-dir="${esc(key)}">${esc(t('img.paths.change'))}</button>
        </div>
      </div>`).join('');
  }

  /* -------------------------------- Refresh ------------------------------- */

  async function refreshAll() {
    if (!api()) return;
    try {
      const catalog = await api().catalog();
      state.catalog = catalog;
      state.status = await api().status();
      const loaded = loadedEntry();
      if (loaded && loaded.id !== state.loaded?.id) {
        state.loaded = loaded;
        const wf = (loaded.workflows || [])[0];
        state.params = wf ? { steps: wf.steps, width: wf.width, height: wf.height, cfg: wf.cfg,
          sampler: wf.sampler, scheduler: wf.scheduler } : {};
        if (!state.negative && wf && wf.negative) state.negative = wf.negative;
      }
      if (!loaded) state.loaded = null;
      renderHardware();
      renderEngines();
      renderDownload();
      renderFilters();
      renderModels();
      renderComfyModels();
      renderPrompt();
      renderTelaStatus();
      await loadGallery();
      renderPaths();
    } catch (error) {
      toast(errText(error), 'error');
    }
  }

  async function poll() {
    if (!api() || state.polling) return;
    if (!$('#view-images') || !$('#view-images').classList.contains('is-active')) return;
    state.polling = true;
    try {
      const prev = state.status;
      const st = await api().status();
      state.status = st;
      renderDownload();
      renderEnginesState(st);
      const job = st.job;
      const jobEl = $('#img-job');
      const updateLoadStatus = (engine) => {
        const card = $('#img-load');
        if (!card) return false;
        const secs = Math.max(0, Math.round((Date.now() - (engine.startedAt || Date.now())) / 1000));
        const phase = card.querySelector('#img-load-phase');
        if (phase) phase.textContent = `${esc(t(engine.phase === 'ready' ? 'img.load.ready' : 'img.load.start'))} · ${secs} s`;
        const logs = card.querySelector('#img-load-logs');
        if (logs) logs.innerHTML = (engine.logs || []).slice(-2).map((line) => esc(line)).join('<br>');
        const title = card.querySelector('.img-load-head strong');
        if (title) {
          const loadModel = engine.modelId ? loadedEntryById(engine.modelId) : null;
          title.textContent = t('img.load.title') + (loadModel ? ` · ${loadModel.name}` : '');
        }
        return true;
      };
      if (st.engine && st.engine.state === 'loading') {
        if (!$('#img-load')) renderPrompt();
        else updateLoadStatus(st.engine);
      }
      if (job && job.state === 'running' && jobEl) {
        const fill = jobEl.querySelector('.progress-fill');
        if (fill) fill.style.width = `${Number(job.percent) || 0}%`;
        const spans = jobEl.querySelectorAll('.progress-label span');
        if (spans[0]) spans[0].textContent = job.phase || '';
        if (spans[1]) spans[1].textContent = `${Number(job.percent) || 0} %`;
        const meta = jobEl.querySelector('#img-job-meta');
        if (meta) meta.textContent = job.speed ? t('img.job.speed', { n: Number(job.speed).toFixed(1) }) : '';
        const log = jobEl.querySelector('#img-job-log');
        if (log) log.textContent = job.lastLog || '';
      }
      const loadedRow = $('#img-prompt .img-loaded');
      if (loadedRow) {
        const { model, isLoaded } = promptModelState(st);
        if (model) {
          const key = `${isLoaded ? 1 : 0}:${model.id}`;
          if (loadedRow.dataset.key !== key) {
            const clone = document.createElement('div');
            clone.innerHTML = loadedRowHtml(isLoaded, model, !isLoaded);
            clone.dataset.key = key;
            if (loadedRow.parentNode) loadedRow.parentNode.replaceChild(clone, loadedRow);
            else loadedRow.remove();
          }
        }
      }
      if (job && job.state !== 'running' && state.lastJobState === 'running') {
        state.lastJobState = job.state;
        if (job.state === 'done') {
          toast(t('img.toast.modelReady'));
          await loadGallery();
        } else if (job.state === 'error') {
          toast(t('img.error.generate', { message: job.error || '' }), 'error');
        } else if (job.state === 'cancelled') {
          toast(t('img.error.aborted'));
        }
        await refreshAll();
      } else if (job) {
        state.lastJobState = job.state;
      }
      const engineChanged = prev && prev.engine && st.engine
        && (prev.engine.state !== st.engine.state || prev.engine.modelId !== st.engine.modelId);
      if (engineChanged) await refreshAll();
      if (!jobEl && job && job.state === 'running') renderPrompt();
      if (st.galleryVersion !== state.galleryVersion && !(job && job.state === 'running')) await loadGallery();
    } catch { /* Poll-Fehler ignorieren */ }
    finally { state.polling = false; }
  }

  function renderEnginesState(st) {
    const badge = $('#img-comfy-state');
    if (badge) {
      const comfy = st.comfy || {};
      badge.textContent = comfy.online
        ? t('img.engine.comfy.online') + (comfy.version ? ' · ' + comfy.version : '')
        : t('img.engine.comfy.offline');
      badge.className = `badge ${comfy.online ? 'badge-gpu' : 'badge-neutral'}`;
    }
  }

  /* -------------------------------- Events -------------------------------- */

  async function onClick(event) {
    const target = event.target.closest('button, [data-gallery-item]');
    if (!target) return;

    if (target.dataset.imageMode) {
      state.mode = target.dataset.imageMode;
      applyMode();
      return;
    }
    if (target.dataset.telaLoad) {
      try {
        await api().load(target.dataset.telaLoad);
        state.loaded = null;
        await refreshAll();
        toast(t('img.prompt.loading'));
      } catch (error) { toast(t('img.error.load', { message: errText(error) }), 'error'); }
      return;
    }

    if (target.dataset.engineInstall) {
      try { await api().installEngine(target.dataset.engineInstall); }
      catch (error) { toast(errText(error), 'error'); }
      return;
    }
    if (target.dataset.engineRemove) {
      const engine = (state.catalog.engines || []).find((e) => e.id === target.dataset.engineRemove);
      const ok = await confirmDialog({
        title: t('img.engine.title'),
        message: t('img.confirm.engineRemove', { name: engine ? engine.name : target.dataset.engineRemove }),
        okLabel: t('img.engine.remove'), danger: true,
      });
      if (!ok) return;
      try { await api().removeEngine(target.dataset.engineRemove); toast(t('img.toast.engineRemoved')); }
      catch (error) { toast(errText(error), 'error'); }
      await refreshAll();
      return;
    }
    if (target.dataset.engineConnect) {
      const url = $('#img-comfy-url') ? $('#img-comfy-url').value.trim() : '';
      try {
        await api().saveSettings({ comfy: { url } });
        const res = await api().checkComfy(url);
        toast(res && res.online ? t('img.engine.comfy.online') : t('img.engine.comfy.offline'), res && res.online ? 'info' : 'error');
      } catch (error) { toast(errText(error), 'error'); }
      await refreshAll();
      return;
    }
    if (target.dataset.modelDownload) {
      try { await api().downloadModel(target.dataset.modelDownload); toast(t('img.toast.downloadStarted')); }
      catch (error) { toast(errText(error), 'error'); }
      return;
    }
    if (target.dataset.modelLoad) {
      try {
        await api().load(target.dataset.modelLoad);
        state.loaded = null;
        await refreshAll();
        toast(t('img.prompt.loading'));
      } catch (error) { toast(t('img.error.load', { message: errText(error) }), 'error'); }
      return;
    }
    if (target.dataset.modelDelete) {
      const model = (state.catalog.models || []).find((m) => m.id === target.dataset.modelDelete);
      const ok = await confirmDialog({
        title: t('img.models.title'),
        message: t('img.confirm.modelDelete', { name: model ? model.name : target.dataset.modelDelete }),
        okLabel: t('img.gallery.delete'), danger: true,
      });
      if (!ok) return;
      try { await api().deleteModel(target.dataset.modelDelete); toast(t('img.toast.modelDeleted')); }
      catch (error) { toast(errText(error), 'error'); }
      await refreshAll();
      return;
    }
    if (target.id === 'img-unload') {
      try { await api().unload(); toast(t('img.toast.unloaded')); }
      catch (error) { toast(errText(error), 'error'); }
      await refreshAll();
      return;
    }
    if (target.id === 'img-dl-cancel') {
      try { await api().cancelDownload(); } catch { /* egal */ }
      return;
    }
    if (target.id === 'img-job-cancel') {
      try { if (state.jobId) await api().cancelJob(state.jobId); } catch { /* egal */ }
      return;
    }
    if (target.id === 'img-generate') { await generate(); return; }
    if (target.dataset.filter) {
      const next = target.dataset.filter;
      const adult = !!(state.catalog.settings && state.catalog.settings.adultConfirmed);
      if (next === 'uncensored' && !adult) {
        const ok = await confirmDialog({
          title: t('img.adult.badge'), message: t('img.adult.gate'),
          okLabel: t('common.confirm'),
        });
        if (!ok) return;
        try {
          await api().saveSettings({ adultConfirmed: true });
          if (!state.catalog.settings) state.catalog.settings = {};
          state.catalog.settings.adultConfirmed = true;
        } catch (error) { toast(errText(error), 'error'); return; }
      }
      state.filter = next;
      renderFilters();
      renderModels();
      return;
    }
    if (target.id === 'img-adult-confirm') {
      const ok = await confirmDialog({ title: t('img.adult.badge'), message: t('img.adult.gate'), okLabel: t('common.confirm') });
      if (!ok) return;
      try {
        await api().saveSettings({ adultConfirmed: true });
        if (!state.catalog.settings) state.catalog.settings = {};
        state.catalog.settings.adultConfirmed = true;
      } catch (error) { toast(errText(error), 'error'); return; }
      renderFilters();
      renderModels();
      return;
    }
    if (target.id === 'img-comfy-pick') {
      try {
        const dir = await window.api.dialog.pickFolder();
        if (dir && $('#img-comfy-dir')) $('#img-comfy-dir').value = dir;
      } catch { /* Auswahl abgebrochen */ }
      return;
    }
    if (target.id === 'img-comfy-start') {
      const dir = $('#img-comfy-dir') ? $('#img-comfy-dir').value.trim() : '';
      try {
        await api().saveSettings({ comfy: { dir } });
        toast(t('img.engine.comfy.starting'));
        await api().startComfy(dir);
      } catch (error) { toast(errText(error), 'error'); }
      return;
    }
    if (target.dataset.openDir) {
      const which = { modelsDir: 'models', backendsDir: 'backends', imagesDir: 'images' }[target.dataset.openDir];
      try { await api().openDir(which); } catch { /* egal */ }
      return;
    }
    if (target.dataset.changeDir) {
      const key = target.dataset.changeDir;
      try {
        const dir = await window.api.dialog.pickFolder();
        if (!dir) return;
        await api().saveSettings({ paths: { [key]: dir } });
        toast(t('img.toast.saved'));
        await refreshAll();
      } catch (error) { toast(errText(error), 'error'); }
      return;
    }
    if (target.dataset.galleryItem) { await openImage(target.dataset.galleryItem); return; }
    if (target.dataset.openImage) { await openImage(target.dataset.openImage); return; }
    if (target.dataset.revealImage) {
      try { await api().revealImage(target.dataset.revealImage); } catch (error) { toast(errText(error), 'error'); }
      return;
    }
    if (target.dataset.deleteImage) {
      const ok = await confirmDialog({
        title: t('img.gallery.delete'), message: t('img.confirm.imageDelete'),
        okLabel: t('img.gallery.delete'), danger: true,
      });
      if (!ok) return;
      try {
        await api().deleteImage(target.dataset.deleteImage);
        state.thumbs.delete(target.dataset.deleteImage);
        toast(t('img.toast.deleted'));
      } catch (error) { toast(errText(error), 'error'); }
      await loadGallery();
      return;
    }
  }

  function onInput(event) {
    const el = event.target;
    if (el.id === 'img-prompt-text') state.prompt = el.value;
    else if (el.id === 'img-negative') state.negative = el.value;
    else if (el.id === 'img-search') { state.search = el.value; renderModels(); }
  }

  function onChange(event) {
    const el = event.target;
    if (el.id === 'img-engine-filter') { state.engineFilter = el.value; renderModels(); return; }
    if (el.id === 'img-workflow') {
      const model = loadedEntry();
      const wf = (model && model.workflows || []).find((w) => w.id === el.value);
      if (wf) {
        state.params = { steps: wf.steps, width: wf.width, height: wf.height, cfg: wf.cfg,
          sampler: wf.sampler, scheduler: wf.scheduler };
        if (wf.negative) state.negative = wf.negative;
        renderPrompt();
      }
      return;
    }
    if (el.closest('#img-prompt')) saveParams();
  }

  function bind() {
    const view = $('#view-images');
    if (!view) return;
    view.addEventListener('click', onClick);
    view.addEventListener('input', onInput);
    view.addEventListener('change', onChange);

    const dlg = $('#img-viewer-dialog');
    if (dlg) {
      $('#img-viewer-close')?.addEventListener('click', () => {
        dlg.close();
        const video = $('#img-viewer-video');
        if (video) video.hidden = true;
        const img = $('#img-viewer-img');
        if (img) img.hidden = false;
      });
      $('#img-viewer-reveal')?.addEventListener('click', async () => {
        const id = dlg.dataset.imageId;
        if (id) { try { await api().revealImage(id); } catch { /* egal */ } }
      });
      $('#img-viewer-reuse')?.addEventListener('click', () => {
        const id = dlg.dataset.imageId;
        const meta = state.gallery.find((item) => item.id === id);
        if (meta) {
          state.prompt = meta.prompt || '';
          state.negative = meta.negative || '';
          dlg.close();
          renderPrompt();
          $('#img-prompt-text')?.focus();
        }
      });
      $('#img-viewer-delete')?.addEventListener('click', async () => {
        const id = dlg.dataset.imageId;
        if (!id) return;
        dlg.close();
        const ok = await confirmDialog({ title: t('img.gallery.delete'), message: t('img.confirm.imageDelete'), okLabel: t('img.gallery.delete'), danger: true });
        if (!ok) return;
        try {
          await api().deleteImage(id);
          state.thumbs.delete(id);
          toast(t('img.toast.deleted'));
        } catch (error) { toast(errText(error), 'error'); }
        await loadGallery();
      });
      dlg.addEventListener('click', (event) => { if (event.target === dlg) dlg.close(); });
    }

    if (!state.timer) state.timer = setInterval(poll, 1500);
    $('#img-refresh')?.addEventListener('click', () => refreshAll());
  }

  function render() {
    const view = $('#view-images');
    if (!view) return;
    if (!api()) {
      view.innerHTML = `
        <header class="page-head">
          <div>
            <h1>${esc(t('img.title'))}</h1>
            <p class="page-sub">${esc(t('img.subtitle'))}</p>
          </div>
        </header>
        <div class="img-locked">
          <p>${esc(t('img.webOnly'))}</p>
          <p class="muted">${esc(t('img.webOnlyHint'))}</p>
        </div>`;
      return;
    }
    const body = $('#img-body');
    if (!body) {
      view.innerHTML = `
        <header class="page-head">
          <div>
            <h1>${esc(t('img.title'))}</h1>
            <p class="page-sub">${esc(t('img.subtitle'))}</p>
          </div>
          <div class="head-actions">
            <button class="btn btn-ghost" id="img-refresh">${esc(t('img.refresh'))}</button>
          </div>
        </header>
        <div id="img-body">${shell()}</div>`;
    } else if (!state.catalog) {
      $('#img-body').innerHTML = shell();
    }
    // #img-body steht bereits im index.html — der frühere `if (!body)`-Zweig lief
    // deshalb nie und bind() wurde nie aufgerufen (keine Listener: nichts klickbar).
    if (!state.bound) { bind(); state.bound = true; }
    applyMode();
    refreshAll();
  }

  window.IMAGES = { render, refresh: refreshAll };
})();
