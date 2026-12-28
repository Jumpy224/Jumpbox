// Injected at document start into every page shown in a tab.
(() => {
  if (window.top !== window) return;               // main frame only
  if (window.__jumpboxInit) return;
  try { Object.defineProperty(window, '__jumpboxInit', { value: true }); } catch (e) { return; }

  const CFG = __JUMPBOX_KEYS__;
  const RESERVED = new Set(CFG.reserved);           // browser always wins
  const SOFT = new Set(CFG.soft);                    // page may override with preventDefault()

  const send = m => {
    const go = () => { try { window.ipc.postMessage(JSON.stringify(m)); } catch (e) { /* bridge not ready */ } };
    if (window.ipc) go(); else setTimeout(go, 0);
  };
  const combo = e => {
    let k = e.key;
    if (e.code === 'Tab') k = 'Tab';               // GTK reports Shift+Tab under another name
    if (!k) return '';
    if (k.length === 1) k = k.toLowerCase();
    return (e.ctrlKey || e.metaKey ? 'C-' : '') + (e.altKey ? 'A-' : '') + (e.shiftKey ? 'S-' : '') + k;
  };
  window.addEventListener('keydown', e => {
    const c = combo(e);
    if (RESERVED.has(c)) {
      e.preventDefault();
      e.stopImmediatePropagation();
      send({ cmd: 'key', k: c });
    }
  }, true);
  window.addEventListener('keydown', e => {
    if (e.defaultPrevented) return;
    const c = combo(e);
    if (SOFT.has(c)) {
      e.preventDefault();
      send({ cmd: 'key', k: c });
    }
  }, false);

  const web = /^https?:$/.test(location.protocol) && !/^jumpbox\./.test(location.hostname);
  if (!web) return;

  // ---- favicon for the tab strip
  const reportIcon = () => {
    const l = document.querySelector('link[rel~="icon"][href], link[rel="shortcut icon"][href], link[rel="apple-touch-icon"][href]');
    send({ cmd: 'favicon', href: l ? l.href : location.origin + '/favicon.ico' });
  };
  if (document.readyState === 'complete') reportIcon();
  else window.addEventListener('load', reportIcon, { once: true });

  // ---- cosmetic filtering (element hiding)
  let style = null;
  const attach = () => {
    if (!style) return;
    const parent = document.head || document.documentElement;
    if (parent && style.parentNode !== parent) parent.appendChild(style);
  };
  Object.defineProperty(window, '__jumpboxCss', {
    value: css => {
      if (!style) { style = document.createElement('style'); style.setAttribute('data-jumpbox', ''); }
      style.textContent += css;
      if (document.documentElement) attach();
      else document.addEventListener('readystatechange', attach, { once: true });
    },
  });
  send({ cmd: 'cosmetic_init' });

  // ---- blocked counter (Linux): report loads that failed; the browser works out which
  // of them the ad blocker stopped. Frames don't fire an error, so they're always listed.
  const failedSeen = new Set();
  let failed = [], failedTimer = 0;
  const noteLoad = (u, t) => {
    if (!CFG.reportFailed || !u || !/^https?:/.test(u) || failedSeen.has(u) || failedSeen.size > 3000) return;
    failedSeen.add(u);
    failed.push({ u, t });
    if (!failedTimer) failedTimer = setTimeout(() => {
      failedTimer = 0;
      while (failed.length) send({ cmd: 'failed_loads', items: failed.splice(0, 200) });
    }, 250);
  };
  const KINDS = { SCRIPT: 'script', IMG: 'image', LINK: 'stylesheet', VIDEO: 'media', AUDIO: 'media', SOURCE: 'media' };
  if (CFG.reportFailed) window.addEventListener('error', e => {
    const el = e.target;
    if (el && KINDS[el.tagName]) noteLoad(el.currentSrc || el.src || el.href, KINDS[el.tagName]);
  }, true);

  const seenClass = new Set();
  const seenId = new Set();
  let queue = [];
  let timer = 0;
  const flush = () => {
    timer = 0;
    const classes = [], ids = [];
    const visit = el => {
      if (el.id && !seenId.has(el.id)) { seenId.add(el.id); ids.push(el.id); }
      const cl = el.classList;
      if (cl) for (let i = 0; i < cl.length; i++) { const c = cl[i]; if (!seenClass.has(c)) { seenClass.add(c); classes.push(c); } }
    };
    for (const root of queue) {
      if (root.nodeType !== 1) continue;
      visit(root);
      if (CFG.reportFailed) {
        if (root.tagName === 'IFRAME') noteLoad(root.src, 'sub_frame');
        root.querySelectorAll('iframe[src]').forEach(f => noteLoad(f.src, 'sub_frame'));
      }
      const all = root.querySelectorAll('[class],[id]');
      for (let i = 0; i < all.length; i++) visit(all[i]);
    }
    queue = [];
    if (classes.length || ids.length) send({ cmd: 'cosmetic_ids', classes: classes.slice(0, 5000), ids: ids.slice(0, 5000) });
    attach();
  };
  const schedule = (delay) => { if (!timer) timer = setTimeout(flush, delay); };
  const start = () => {
    queue.push(document.documentElement);
    flush();
    new MutationObserver(muts => {
      for (const m of muts) for (const n of m.addedNodes) if (n.nodeType === 1) queue.push(n);
      if (queue.length) schedule(600);
    }).observe(document.documentElement, { childList: true, subtree: true });
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start, { once: true });
  else start();
})();
