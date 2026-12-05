/* downloads.js — globaler Download-Indikator.
 *
 * Ein Ring, der sich füllt, und die Prozentanzeige daneben — für alle
 * Downloads im Programm (Modelle, Bild-Modelle/-Engines, Backends, App-Update),
 * unabhängig davon, in welchem Tab man gerade ist. Klick auf den Indikator
 * öffnet die Liste der laufenden Downloads.
 *
 * Ladenreihenfolge: i18n.js, dann downloads.js, dann app.js/images.js.
 * Die reine Logik (Store/Aggregation) ist ohne DOM testbar und wird als
 * CommonJS exportiert.
 */
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) module.exports = api;
  if (root) root.Downloads = api;
})(typeof globalThis !== 'undefined' ? globalThis : undefined, function (root) {
  'use strict';

  const TERMINAL = { done: true, error: true, cancelled: true };
  const KEEP_MS = { done: 2600, cancelled: 2600, error: 12000 };
  const RING_R = 15;
  const RING_C = 2 * Math.PI * RING_R;

  const items = new Map();
  const timers = new Map();
  const listeners = new Set();
  let mounted = false;
  let raf = 0;
  let open = false;
  let host = null;
  const rowEls = new Map();

  function num(value, fallback) {
    const n = Number(value);
    return Number.isFinite(n) ? n : (fallback || 0);
  }

  function clamp01(n) {
    return n < 0 ? 0 : n > 1 ? 1 : n;
  }

  function isTerminal(entry) {
    return TERMINAL[entry.state] === true;
  }

  function normalize(entry) {
    const totalBytes = num(entry.totalBytes, num(entry.total, 0));
    const doneBytes = num(entry.doneBytes, num(entry.received, 0));
    let percent = num(entry.percent, totalBytes > 0 ? (doneBytes / totalBytes) * 100 : 0);
    // Wenn beide Größen vorliegen, entscheidet die Byte-Summe (auch bei
    // Aufteilen mehrerer Teile/Dateien), nicht der gerundete Prozentwert.
    if (totalBytes > 0) percent = (doneBytes / totalBytes) * 100;
    return {
      id: entry.id,
      label: entry.label || entry.file || entry.id,
      kind: entry.kind || 'model',
      state: entry.state || 'running',
      percent: Math.max(0, Math.min(100, percent)),
      doneBytes: Math.max(0, doneBytes),
      totalBytes: Math.max(0, totalBytes),
      error: entry.error || null,
      createdAt: entry.createdAt || Date.now(),
    };
  }

  function aggregate(list) {
    if (!list.length) return { percent: 0, count: 0, total: 0, error: 0 };
    const active = list.filter((e) => !isTerminal(e));
    const pool = active.length ? active : list;
    const withBytes = pool.filter((e) => e.totalBytes > 0);
    let ratio;
    if (withBytes.length === pool.length) {
      // Gewichtung nach Bytes: Summe der gelieferten Bytes / Summe der Gesamtgrößen.
      const total = withBytes.reduce((sum, e) => sum + e.totalBytes, 0);
      const done = withBytes.reduce((sum, e) => sum + e.doneBytes, 0);
      ratio = total ? done / total : 0;
    } else {
      ratio = pool.reduce((sum, e) => sum + e.percent / 100, 0) / pool.length;
    }
    return {
      percent: Math.round(clamp01(ratio) * 100),
      count: active.length,
      total: list.length,
      error: list.filter((e) => e.state === 'error').length,
    };
  }

  function list() {
    return [...items.values()].sort((a, b) => a.createdAt - b.createdAt);
  }

  function emit() {
    const snapshot = list();
    for (const fn of listeners) {
      try { fn(snapshot); } catch { /* ein Hörer darf den Store nicht kippen */ }
    }
  }

  function setItem(id, entry, keepFor) {
    const prev = items.get(id);
    const next = normalize({ ...(prev || {}), ...entry, id });
    items.set(id, next);
    clearTimeout(timers.get(id));
    timers.delete(id);
    // Laufende Downloads bleiben, bis sie ein Terminal-Zustand erreichen.
    // Fertige/Fehlerhafte verschwinden nach einer kurzen Pause (Fehler länger,
    // damit die Meldung nicht untergeht) — bis der Nutzer sie per × schließt.
    const delay = keepFor != null ? keepFor
      : (TERMINAL[next.state] ? (KEEP_MS[next.state] || 4000) : 0);
    if (delay > 0) timers.set(id, setTimeout(() => remove(id), delay));
    emit();
  }

  function add(id, entry, opts) {
    setItem(id, entry, opts ? opts.keepFor : undefined);
  }

  function update(id, patch, opts) {
    if (!items.has(id)) return;
    setItem(id, patch, opts && opts.keepFor != null ? opts.keepFor : undefined);
  }

  function remove(id) {
    clearTimeout(timers.get(id));
    timers.delete(id);
    if (!items.delete(id)) return;
    emit();
  }

  function subscribe(fn) {
    listeners.add(fn);
    return () => listeners.delete(fn);
  }

  function tf(key, fallback) {
    if (root && root.I18N && typeof root.I18N.t === 'function') return root.I18N.t(key);
    return fallback;
  }

  function fmtBytes(bytes) {
    const value = num(bytes, 0);
    if (value >= 1073741824) return (value / 1073741824).toFixed(1).replace('.', ',') + ' GB';
    if (value >= 1048576) return (value / 1048576).toFixed(1).replace('.', ',') + ' MB';
    if (value >= 1024) return Math.round(value / 1024) + ' KB';
    return Math.round(value) + ' B';
  }

  function renderRows(current) {
    const ul = host.querySelector('[data-dlg-list]');
    for (const [id, el] of [...rowEls]) {
      if (!current.some((e) => e.id === id)) {
        el.remove();
        rowEls.delete(id);
      }
    }
    for (const item of current) {
      let el = rowEls.get(item.id);
      if (!el) {
        el = document.createElement('li');
        el.className = 'dlg-row';
        el.innerHTML =
          '<span class="dlg-row-label"></span>' +
          '<span class="dlg-row-pct"></span>' +
          '<span class="dlg-row-bytes"></span>' +
          '<button type="button" class="dlg-row-x" data-dlg-id aria-label="">×</button>';
        el.querySelector('.dlg-row-x').setAttribute('aria-label', tf('download.hub.dismiss', 'Download schließen'));
        el.querySelector('.dlg-row-x').dataset.dlgId = item.id;
        ul.appendChild(el);
        rowEls.set(item.id, el);
      }
      el.classList.toggle('is-error', item.state === 'error');
      el.querySelector('.dlg-row-label').textContent = item.label || item.id;
      el.querySelector('.dlg-row-pct').textContent = Math.round(item.percent) + ' %';
      el.querySelector('.dlg-row-bytes').textContent = item.state === 'error'
        ? (item.error || '')
        : fmtBytes(item.doneBytes) + (item.totalBytes > 0 ? ' / ' + fmtBytes(item.totalBytes) : '');
    }
  }

  function render() {
    if (!mounted || !host) return;
    const current = list();
    if (open && !current.length) open = false;

    const agg = aggregate(current);
    host.classList.toggle('is-hidden', current.length === 0);
    host.classList.toggle('is-error', agg.error > 0);

    host.querySelector('.dlg-pct').textContent = agg.percent + ' %';
    const arc = host.querySelector('.dlg-arc');
    arc.style.strokeDasharray = String(RING_C);
    arc.style.strokeDashoffset = String(RING_C * (1 - clamp01(agg.percent / 100)));

    const active = current.filter((e) => !isTerminal(e));
    let label = '';
    if (active.length === 1) label = active[0].label;
    else if (current.length > 1) label = tf('download.hub.count', '{count} Downloads').replace('{count}', String(current.length));
    const labelEl = host.querySelector('.dlg-label');
    labelEl.textContent = label;
    labelEl.title = label;

    const toggle = host.querySelector('.dlg-btn');
    toggle.setAttribute('aria-expanded', open ? 'true' : 'false');
    toggle.setAttribute('aria-label', tf('download.hub.aria', 'Downloads anzeigen'));
    host.querySelector('.dlg-pop').hidden = !open;
    host.querySelector('.dlg-pop-title').textContent = tf('download.hub.title', 'Downloads');

    if (open) renderRows(current);
  }

  function scheduleRender() {
    if (!mounted || raf) return;
    raf = requestAnimationFrame(() => {
      raf = 0;
      render();
    });
  }

  function mount() {
    if (mounted || typeof document === 'undefined' || !document.body) return;
    mounted = true;

    host = document.createElement('div');
    host.id = 'download-hub';
    host.className = 'dlg is-hidden';
    host.innerHTML =
      '<div class="dlg-pop" role="dialog" aria-label="" hidden>' +
        '<div class="dlg-pop-head"><span class="dlg-pop-title"></span>' +
        '<button type="button" class="dlg-close" aria-label="">×</button></div>' +
        '<ul class="dlg-list" data-dlg-list></ul>' +
      '</div>' +
      '<button type="button" class="dlg-btn" aria-expanded="false" aria-controls="dlg-pop">' +
        '<span class="dlg-ring" aria-hidden="true">' +
          '<svg viewBox="0 0 36 36"><circle class="dlg-track" cx="18" cy="18" r="15"></circle><circle class="dlg-arc" cx="18" cy="18" r="15"></circle>' +
          '</svg></span>' +
        '<span class="dlg-pct">0 %</span>' +
        '<span class="dlg-label"></span>' +
      '</button>';
    document.body.appendChild(host);

    const closeBtn = host.querySelector('.dlg-close');
    closeBtn.setAttribute('aria-label', tf('download.hub.close', 'Schließen'));
    closeBtn.addEventListener('click', (e) => { e.stopPropagation(); open = false; render(); });

    host.querySelector('.dlg-btn').addEventListener('click', (e) => {
      e.stopPropagation();
      open = !open;
      render();
    });
    host.querySelector('[data-dlg-list]').addEventListener('click', (e) => {
      const btn = e.target.closest('[data-dlg-id]');
      if (btn) remove(btn.dataset.dlgId);
    });
    document.addEventListener('pointerdown', (e) => {
      if (!open || host.contains(e.target)) return;
      open = false;
      render();
    });
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape' && open) { open = false; render(); }
    });

    subscribe(scheduleRender);
    render();
  }

  return {
    add,
    update,
    remove,
    dismiss: remove,
    list,
    subscribe,
    aggregate,
    normalize,
    mount,
    isMounted: () => mounted,
  };
});