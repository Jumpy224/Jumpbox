// Notices sign-in forms, and what was typed in one when it's sent, so Jumpbox can offer to save
// it. Main frame only. On Linux it runs in a script world of its own that the page can't see or
// change; Windows has no such thing for this, so there a page can fool it, but only about itself:
// Jumpbox takes the site from the engine.
(() => {
  if (window.top !== window || !/^https?:$/.test(location.protocol)) return;
  const post = __POST__;
  if (!post) return;
  // self.origin and not the address: it's "null" for a page the site itself has sandboxed.
  const tell = m => { try { post(JSON.stringify({ ...m, site: self.origin })); } catch {} };

  // Fields in open shadow roots count too: some big sites build their sign-in out of those.
  const deep = (root, out = []) => {
    for (const e of root.querySelectorAll('*')) {
      if (e instanceof HTMLInputElement) out.push(e);
      else if (e.shadowRoot) deep(e.shadowRoot, out);
    }
    return out;
  };
  const auto = e => (Element.prototype.getAttribute.call(e, 'autocomplete') || '').toLowerCase();
  const once = e => /one-time-code|cc-/.test(auto(e)) || /otp|cvv|cvc/i.test(e.name + ' ' + e.id);
  const known = new WeakSet();   // password boxes, even while "show password" makes them plain text
  const isPass = e => (e.type === 'password' || known.has(e)) && !once(e);
  const isName = e => ['text', 'email', 'tel', ''].includes(e.type) && !known.has(e) && !once(e);

  // ---- is there a sign-in form? (for the button in the toolbar)
  let had = null, timer = 0;
  const look = () => {
    timer = 0;
    const has = deep(document).some(e => isPass(e) || /\b(username|webauthn)\b/.test(auto(e)));
    if (has !== had) { had = has; tell({ cmd: 'login_form', has }); }
    if (waiting && !waiting.isConnected) flush();   // signed in without leaving the page
  };
  const soon = () => { if (!timer) timer = setTimeout(look, 400); };

  // ---- what was typed
  let latest = null, sent = '', waiting = null, name = '';
  const read = field => {
    const all = deep(document).filter(e => e.form === field.form && e.getRootNode() === field.getRootNode());
    const pass = all.filter(e => isPass(e) && e.value);
    if (!pass.length) return null;
    // Changing a password: what matters is the new one, not the old one or the repeat.
    const fresh = pass.filter(e => auto(e).includes('new-password'));
    const p = fresh[0] || (pass.length > 1 ? pass[1] : pass[0]);
    const before = all.slice(0, all.indexOf(pass[0])).filter(isName);
    const u = all.find(e => isName(e) && /\b(username|email)\b/.test(auto(e))) || before.filter(e => e.value).pop();
    return { user: u ? u.value : '', pass: p.value };
  };
  const flush = () => {
    waiting = null;
    if (!latest) return;
    const key = JSON.stringify(latest);
    if (key !== sent) { sent = key; tell({ cmd: 'login', user: latest.user, pass: latest.pass }); }
  };
  addEventListener('input', e => {
    const f = e.composedPath()[0];
    if (!(f instanceof HTMLInputElement) || !e.isTrusted) return;
    if (f.type === 'password') known.add(f);
    if (isPass(f)) latest = read(f);
    else if (latest || isName(f)) {
      const p = latest && deep(document).find(x => isPass(x) && x.value);
      if (p) latest = read(p);
      // The first page of a sign-in that asks for the password on the next one.
      else if (/\b(username|email)\b/.test(auto(f)) || f.type === 'email' || /user|login|email/i.test(f.name + ' ' + f.id)) name = f.value;
    }
  }, true);
  const tellName = () => { if (name) tell({ cmd: 'login_name', user: name }); };
  addEventListener('submit', () => { latest ? flush() : tellName(); }, true);
  addEventListener('keydown', e => {
    const f = e.composedPath()[0];
    if (e.key === 'Enter' && e.isTrusted && f instanceof HTMLInputElement && isPass(f)) { latest = read(f) || latest; flush(); }
  }, true);
  // A button that isn't a real submit might be "Sign in" or "Show password": wait and see
  // whether the password box goes away.
  addEventListener('click', e => {
    if (!latest || !e.isTrusted) return;
    const b = e.composedPath().find(x => x instanceof Element && x.matches('button, input[type=button], [role=button], a'));
    if (b) { waiting = deep(document).find(x => isPass(x) && x.value) || null; soon(); setTimeout(soon, 1500); setTimeout(soon, 4000); }
  }, true);
  addEventListener('pagehide', () => { if (waiting) flush(); tellName(); });

  const start = () => {
    look();
    new MutationObserver(soon).observe(document.documentElement, { childList: true, subtree: true, attributes: true, attributeFilter: ['type', 'autocomplete'] });
  };
  if (document.readyState === 'loading') addEventListener('DOMContentLoaded', start, { once: true });
  else start();
})();
