// Linux only, and only while the request log is open: WebKit reports every request but not what
// was sent with it, so the page passes that on. Nothing is changed or held up. A page could lie
// here, but only about itself.
(() => {
  const port = window.webkit?.messageHandlers?.ipc;
  if (!port || window.__jumpboxWatch) return;
  Object.defineProperty(window, '__jumpboxWatch', { value: true });
  const post = port.postMessage.bind(port), json = JSON.stringify;
  const tell = (method, url, b) => {
    try {
      if (typeof b !== 'string' && !(b instanceof URLSearchParams)) return;
      post(json({ cmd: 'sent', method: String(method || 'GET').toUpperCase(), url: new URL(url, document.baseURI).href, body: String(b).slice(0, 65536) }));
    } catch {}
  };

  const realFetch = window.fetch;
  window.fetch = function fetch(input, init) {
    if (init?.body != null) tell(init.method || input?.method, input instanceof Request ? input.url : input, init.body);
    return realFetch.apply(this, arguments);
  };
  const X = XMLHttpRequest.prototype, open = X.open, send = X.send, to = new WeakMap();
  X.open = function (method, url) { to.set(this, [method, url]); return open.apply(this, arguments); };
  X.send = function (b) { if (b != null && to.has(this)) tell(...to.get(this), b); return send.apply(this, arguments); };
  const beacon = navigator.sendBeacon;
  if (beacon) navigator.sendBeacon = function (url, b) { tell('POST', url, b); return beacon.apply(this, arguments); };

  const form = (f, by) => {
    try {
      const at = n => by?.getAttribute('form' + n) || f.getAttribute(n) || '';
      if (at('method').toLowerCase() !== 'post' || !/^$|urlencoded/i.test(at('enctype'))) return;
      const d = by ? new FormData(f, by) : new FormData(f);
      tell('POST', at('action'), new URLSearchParams([...d].map(([k, v]) => [k, typeof v === 'string' ? v : v.name])));
    } catch {}
  };
  addEventListener('submit', e => { if (!e.defaultPrevented) form(e.target, e.submitter); });
  const submit = HTMLFormElement.prototype.submit;
  HTMLFormElement.prototype.submit = function () { form(this); return submit.apply(this, arguments); };
})();
