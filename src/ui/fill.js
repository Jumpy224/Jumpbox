// Puts a saved login in the form on screen. Runs outside the page's own script world, once, right
// after the user picks a login in Jumpbox. Answers with one word.
((site, user, pass) => {
  // First and most important: is this still the page the user was looking at? window.origin is
  // "null" for a page the site itself has sandboxed because it doesn't trust it.
  if (window.top !== window || location.origin !== site || window.origin !== site) return 'moved';
  const attr = (e, n) => Element.prototype.getAttribute.call(e, n) || '';
  const deep = (root, out = []) => {
    for (const e of root.querySelectorAll('*')) {
      if (e instanceof HTMLInputElement) out.push(e);
      else if (e.shadowRoot) deep(e.shadowRoot, out);
    }
    return out;
  };
  // Only boxes a person can see: a hidden one is there to collect, not to sign in.
  const seen = e => {
    const r = e.getBoundingClientRect();
    if (r.width < 10 || r.height < 8 || r.right < 0 || r.bottom + scrollY < 0 || r.left > innerWidth) return false;
    for (let n = e; n; n = n.parentElement || (n.getRootNode() instanceof ShadowRoot ? n.getRootNode().host : null)) {
      const s = getComputedStyle(n);
      if (s.display === 'none' || s.visibility !== 'visible' && n === e || +s.opacity < 0.1) return false;
    }
    return true;
  };
  const auto = e => attr(e, 'autocomplete').toLowerCase();
  const usable = e => !e.disabled && !e.readOnly && seen(e) && !/one-time-code|cc-/.test(auto(e)) && !/otp|cvv|cvc/i.test(e.name + ' ' + e.id);
  const boxes = deep(document).filter(usable);
  const has = e => e === e.getRootNode().activeElement;
  const passes = boxes.filter(e => e.type === 'password' && !auto(e).includes('new-password'));
  const names = boxes.filter(e => ['text', 'email', 'tel'].includes(e.type));
  const isName = e => /\b(username|email)\b/.test(auto(e)) || e.type === 'email' || /user|login|email/i.test(e.name + ' ' + e.id);

  const near = boxes.find(has);
  const box = passes.find(has) || (near && near.form && passes.find(e => e.form === near.form)) || passes[0];
  if (!box) {
    // The first page of a sign-in that asks for the password on the next one.
    const n = names.filter(isName);
    const u = n.find(has) || n[0];
    if (boxes.some(e => e.type === 'password')) return 'new';
    if (!u || !user) return 'none';
    put(u, user);
    return 'name';
  }
  // An https page can still send its form over http.
  if (box.form) {
    const to = [attr(box.form, 'action')];
    for (const b of HTMLFormElement.prototype.querySelectorAll.call(box.form, '[formaction]')) to.push(attr(b, 'formaction'));
    for (const t of to) {
      let u;
      try { u = new URL(t || location.href, box.baseURI); } catch { return 'insecure'; }
      if (u.protocol === 'http:' && !/^(localhost|127(\.\d+){3}|\[::1\])$/.test(u.hostname)) return 'insecure';
    }
  }
  const mine = names.filter(e => e.form === box.form && e.getRootNode() === box.getRootNode());
  const before = mine.filter(e => e.compareDocumentPosition(box) & Node.DOCUMENT_POSITION_FOLLOWING);
  const u = mine.find(isName) || before.pop();
  if (u && user && u.value !== user) put(u, user);
  put(box, pass);
  return 'ok';

  function put(e, v) {
    e.focus();
    e.value = v;
    for (const t of ['input', 'change']) e.dispatchEvent(new Event(t, { bubbles: true, composed: true }));
  }
})
