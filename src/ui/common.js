// Shared helpers for jumpbox:// pages.
(function () {
  const P = {
    back: '<path d="M15 18l-6-6 6-6"/>',
    forward: '<path d="M9 18l6-6-6-6"/>',
    up: '<path d="M6 15l6-6 6 6"/>',
    down: '<path d="M6 9l6 6 6-6"/>',
    reload: '<path d="M20 12a8 8 0 1 1-2.4-5.7L20 8.5"/><path d="M20 3.5v5h-5"/>',
    x: '<path d="M18 6L6 18M6 6l12 12"/>',
    home: '<path d="M3 11l9-7.5 9 7.5"/><path d="M5.5 9.5V20h13V9.5"/>',
    plus: '<path d="M12 5v14M5 12h14"/>',
    star: '<path d="M12 2.8l2.9 5.9 6.5.9-4.7 4.6 1.1 6.4L12 17.6l-5.8 3 1.1-6.4-4.7-4.6 6.5-.9z"/>',
    shield: '<path d="M12 21.5s7.5-3.6 7.5-9.6V5.3L12 2.5 4.5 5.3v6.6c0 6 7.5 9.6 7.5 9.6z"/>',
    shieldOff: '<path d="M12 21.5s7.5-3.6 7.5-9.6V5.3L12 2.5 4.5 5.3v6.6c0 6 7.5 9.6 7.5 9.6z"/><path d="M4 4l16 16"/>',
    download: '<path d="M12 3.5v11.5"/><path d="M7 10.5l5 5 5-5"/><path d="M5 20.5h14"/>',
    sidebar: '<rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="M9.5 4v16"/>',
    dots: '<circle cx="12" cy="5" r="1.6" class="f"/><circle cx="12" cy="12" r="1.6" class="f"/><circle cx="12" cy="19" r="1.6" class="f"/>',
    key: '<circle cx="8" cy="15.5" r="4.5"/><path d="M11.2 12.3L20 3.5M16.5 7l3 3M14 9.5l2 2"/>',
    lock: '<rect x="5" y="11" width="14" height="9.5" rx="2"/><path d="M8.5 11V7.5a3.5 3.5 0 0 1 7 0V11"/>',
    globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18"/><path d="M12 3c2.5 2.6 3.6 5.6 3.6 9s-1.1 6.4-3.6 9c-2.5-2.6-3.6-5.6-3.6-9S9.5 5.6 12 3z"/>',
    info: '<circle cx="12" cy="12" r="9"/><path d="M12 11v5.5"/><path d="M12 7.6v.1"/>',
    bookmark: '<path d="M6.5 3.5h11v17l-5.5-3.8-5.5 3.8z"/>',
    history: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>',
    notes: '<rect x="4.5" y="3.5" width="15" height="17" rx="2"/><path d="M8.5 8.5h7M8.5 12h7M8.5 15.5h4"/>',
    tabs: '<rect x="3" y="5" width="18" height="15" rx="2.5"/><path d="M3 9.5h18"/><path d="M9 5v4.5"/>',
    volume: '<path d="M11 5L6.5 9H3v6h3.5L11 19z"/><path d="M15.5 8.8a4.5 4.5 0 0 1 0 6.4"/><path d="M18.3 6a8.5 8.5 0 0 1 0 12"/>',
    muted: '<path d="M11 5L6.5 9H3v6h3.5L11 19z"/><path d="M22 9.5l-5 5M17 9.5l5 5"/>',
    trash: '<path d="M4 6.5h16"/><path d="M9 6.5V4h6v2.5"/><path d="M6.5 6.5l1 13.5h9l1-13.5"/>',
    edit: '<path d="M12.5 20h8"/><path d="M16.5 3.8a2.1 2.1 0 0 1 3 3L7.5 18.8l-4 1 1-4z"/>',
    folder: '<path d="M3 6.5a2 2 0 0 1 2-2h4l2 2.5h8a2 2 0 0 1 2 2V18a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
    scan: '<path d="M4 8V5a1 1 0 0 1 1-1h3M16 4h3a1 1 0 0 1 1 1v3M20 16v3a1 1 0 0 1-1 1h-3M8 20H5a1 1 0 0 1-1-1v-3"/><path d="M4 12h16"/>',
    traffic: '<path d="M4 8h14M14 4l4 4-4 4M20 16H6M10 12l-4 4 4 4"/>',
    copy: '<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15H4V5a1 1 0 0 1 1-1h10v1"/>',
    search: '<circle cx="11" cy="11" r="7"/><path d="M20.5 20.5l-4.3-4.3"/>',
    settings: '<path d="M4 20.5v-6.5M4 10V3.5M12 20.5V12M12 8V3.5M20 20.5V16M20 12V3.5M1.5 14h5M9.5 8h5M17.5 16h5"/>',
    private: '<path d="M3 3l18 18"/><path d="M10.6 5.6A9.6 9.6 0 0 1 12 5.5c5.5 0 9.5 6.5 9.5 6.5a17 17 0 0 1-3.1 3.8"/><path d="M6.5 6.6C3.9 8.4 2.5 12 2.5 12s4 6.5 9.5 6.5a9 9 0 0 0 4.4-1.2"/><path d="M9.9 10a3 3 0 0 0 4.1 4.1"/>',
    eye: '<path d="M2.5 12S6.5 5.5 12 5.5 21.5 12 21.5 12 17.5 18.5 12 18.5 2.5 12 2.5 12z"/><circle cx="12" cy="12" r="2.8"/>',
    open: '<path d="M14 3.5h6.5V10"/><path d="M10 14L20.5 3.5"/><path d="M20.5 14v4.5a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2v-13a2 2 0 0 1 2-2H10"/>',
    check: '<path d="M5 12.5l4.5 4.5L19.5 7"/>',
    pin: '<path d="M12 16.5v5"/><path d="M8.5 3h7l-1 6.5 3.5 3.5v1.5H6V13l3.5-3.5z"/>',
    collapse: '<path d="M11.5 17l-5-5 5-5"/><path d="M18 17l-5-5 5-5"/>',
    expand: '<path d="M12.5 7l5 5-5 5"/><path d="M6 7l5 5-5 5"/>',
    bolt: '<path d="M13 2.5L4.5 13.5h6.5l-1 8 8.5-11h-6.5z"/>',
  };
  window.icon = (name, cls) => {
    const body = (P[name] || '').replace(/class="f"/g, 'fill="currentColor" stroke="none"');
    return `<svg class="i ${cls || ''}" viewBox="0 0 24 24" aria-hidden="true">${body}</svg>`;
  };
  window.esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  // wry exposes window.ipc.postMessage(string) in every page it creates.
  // The token shows it was one of our pages that asked.
  const token = document.querySelector('meta[name=jumpbox]')?.content;
  window.send = msg => {
    try { window.ipc.postMessage(JSON.stringify({ ...msg, token })); } catch (e) { console.warn('ipc failed', e); }
  };
  window.applyLook = d => {
    const r = document.documentElement;
    if (d.theme) r.dataset.theme = d.theme;
    if (d.accent) r.dataset.accent = d.accent;
  };
  // Promise-based replacement for confirm(), drawn inside the page so it always fits.
  window.ask = (msg, okLabel) => new Promise(resolve => {
    const o = document.createElement('div');
    o.className = 'jb-ask';
    o.innerHTML = `<div class="jb-ask-box" role="dialog"><p>${esc(msg)}</p><div class="jb-ask-btns">` +
      `<button class="btn" data-a="0">Cancel</button><button class="btn danger-fill" data-a="1">${esc(okLabel || 'OK')}</button></div></div>`;
    const done = ok => { document.removeEventListener('keydown', onKey, true); o.remove(); resolve(ok); };
    const onKey = e => {
      if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); done(false); }
      else if (e.key === 'Enter') { e.preventDefault(); e.stopPropagation(); done(true); }
    };
    o.addEventListener('click', e => {
      const b = e.target.closest('[data-a]');
      if (b) done(b.dataset.a === '1');
      else if (e.target === o) done(false);
    });
    document.addEventListener('keydown', onKey, true);
    document.body.appendChild(o);
    o.querySelector('[data-a="1"]').focus();
  });
  window.$ = (sel, root) => (root || document).querySelector(sel);
  window.$$ = (sel, root) => Array.from((root || document).querySelectorAll(sel));
  window.hostOf = u => { try { return new URL(u).hostname.replace(/^www\./, ''); } catch (e) { return ''; } };
  window.favUrl = u => { try { const x = new URL(u); return /^https?:$/.test(x.protocol) ? x.origin + '/favicon.ico' : ''; } catch (e) { return ''; } };
  window.favImg = (src, fallback) => src
    ? `<img class="fav" src="${esc(src)}" onerror="this.outerHTML=icon('${fallback || 'globe'}','fav')">`
    : icon(fallback || 'globe', 'fav');
  window.fmtNum = n => Number(n || 0).toLocaleString();

  // Browser shortcuts work even while one of our own pages has focus.
  const KEYS = new Set(['C-t','C-n','C-S-n','C-w','C-S-t','C-Tab','C-S-Tab','C-l','A-d','C-d','C-h','C-b','C-j','C-S-b',
    'C-=','C-+','C-S-+','C-S-=','C--','C-0','F11','C-1','C-2','C-3','C-4','C-5','C-6','C-7','C-8','C-9','A-Home','C-,',
    'C-PageDown','C-PageUp','C-e','C-k','F5','C-r','A-ArrowLeft','A-ArrowRight','F12','C-S-i','C-p','C-S-p']);
  // On Windows, Ctrl+F belongs to WebView2's own find bar.
  if (location.protocol === 'jumpbox:') ['C-f','C-g','C-S-g','F3','S-F3'].forEach(k => KEYS.add(k));
  window.comboOf = e => {
    let k = e.key;
    if (e.code === 'Tab') k = 'Tab';               // GTK reports Shift+Tab under another name
    if (k === ' ') k = 'Space';
    if (k.length === 1) k = k.toLowerCase();
    return (e.ctrlKey || e.metaKey ? 'C-' : '') + (e.altKey ? 'A-' : '') + (e.shiftKey ? 'S-' : '') + k;
  };
  window.addEventListener('keydown', e => {
    const c = comboOf(e);
    if (KEYS.has(c) && !window.__jumpboxNoKeys) {
      // Let editable fields keep their own Ctrl+A/C/V etc.; only browser combos are captured.
      e.preventDefault();
      e.stopPropagation();
      send({ cmd: 'key', k: c });
    }
  }, true);
})();
